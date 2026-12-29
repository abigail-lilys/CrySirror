// SPDX-License-Identifier: MPL-2.0
//! Synchronous Camera.Render and command-buffer passes. Use shared clipping, depth and sampling
//! for unlit meshes, built-in UI, soft masks and the two recognized moon programs.
pub(super) mod composite;
mod ui_default;
use crate::native::{
    Engine, R, anyhow_err,
    bind::{camera, material, mesh, props, renderer, rendertexture},
    gfx::{MaterialData, MeshData, Pixels},
    host,
    world::Kind,
};
use crysirror_dotnet::clr::Runtime;
use crysirror_image::{
    ImageSurface,
    block_compressed::{self, Block},
    clip_triangle::{self, Cull, Vertex},
    mip_sampler::{Filter, Sampler, Wrap},
};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Program {
    SunDirection,
    Phase,
    SoftMask,
}

fn program(e: &Engine, m: &MaterialData) -> R<Option<Program>> {
    let Some(s) = m.shader else { return Ok(None) };
    if let Some(&known) = e.gfx()?.moon_programs.get(&s) {
        return Ok(known);
    }
    let w = e.world()?;
    let obj = w.obj(s)?;
    let signature = match obj.name.as_str() {
        "Hidden/SoftMask" => Some((Program::SoftMask, (420, 0x2e2427f5), (216, 0x7022587a))),
        "Enviro/MoonShader" => Some((Program::SunDirection, (648, 0x62d68927), (632, 0x0c2aa8d8))),
        "Enviro/MoonShaderPhased" => Some((Program::Phase, (1048, 0x9954364f), (1180, 0x3c24b1de))),
        _ => None,
    };
    let matched=signature.and_then(|(p,vs,ps)| {
        matches!(&obj.kind,Kind::Asset(a) if a.fields.as_ref().is_some_and(|f| crate::native::shader_program::matches_pair(f,vs,ps))).then_some(p)
    });
    drop(w);
    e.gfx()?.moon_programs.insert(s, matched);
    Ok(matched)
}

fn wrap(n: i64) -> R<Wrap> {
    match n {
        0 => Ok(Wrap::Repeat),
        1 => Ok(Wrap::Clamp),
        2 => Ok(Wrap::Mirror),
        3 => Ok(Wrap::MirrorOnce),
        _ => Err(host("unknown offscreen texture wrap mode")),
    }
}

struct Texture {
    levels: Arc<Vec<ImageSurface>>,
    wrap: [Wrap; 2],
    filter: Filter,
    bias: f32,
    srgb: bool,
    bottom_up: bool,
    border: Option<[f32; 4]>,
}

fn sampling(e: &Engine, id: i32) -> R<([Wrap; 2], Filter, f32, bool)> {
    let linear = e.settings()?.quality.color_space == 1;
    let target = rendertexture::is_render_texture(e.world()?.obj(id)?.class);
    props::with_fields(e, id, |f, _| {
        let settings = f.fields("m_TextureSettings");
        let wrap_axis = |k| {
            wrap(
                settings
                    .and_then(|s| s.int(k).or_else(|| s.int("m_WrapMode")))
                    .unwrap_or(0),
            )
        };
        let wrap = [wrap_axis("m_WrapU")?, wrap_axis("m_WrapV")?];
        let filter = match settings.and_then(|s| s.int("m_FilterMode")).unwrap_or(1) {
            0 => Filter::Point,
            1 => Filter::Bilinear,
            2 => Filter::Trilinear,
            _ => return Err(host("unknown offscreen texture filter")),
        };
        let bias = settings.and_then(|s| s.float("m_MipBias")).unwrap_or(0.) as f32;
        let srgb = linear
            && if target {
                f.int("m_Flags").unwrap_or(0) & 4 != 0
            } else {
                f.int("m_ColorSpace").unwrap_or(1) == 1
            };
        Ok((wrap, filter, bias, srgb))
    })?
}

// The decoded-image limit applies to each surface. Validate the base and
// stop at 1x1 so additional levels form a bounded geometric series, even
// when a 4096² base occupies the entire single-image budget.
fn validate_mips(w: u32, h: u32, count: i64) -> R<()> {
    crysirror_image::rgba_len(w, h).map_err(anyhow_err)?;
    if !(1..=i64::from(32 - w.max(h).leading_zeros())).contains(&count) {
        return Err(host("invalid offscreen mip count"));
    }
    Ok(())
}

#[test]
fn full_4k_mip_chain_keeps_per_surface_limits() {
    assert!(validate_mips(4096, 4096, 13).is_ok());
    assert!(validate_mips(4096, 4096, 14).is_err());
    assert!(validate_mips(4096, 4097, 1).is_err());
    assert!(validate_mips(0, 4096, 1).is_err());
    assert!(validate_mips(1, 8192, 14).is_ok());
}

fn texture(e: &Engine, id: Option<i32>) -> R<Texture> {
    let Some(id) = id else {
        return Ok(Texture {
            levels: Arc::new(vec![ImageSurface {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            }]),
            wrap: [Wrap::Repeat; 2],
            filter: Filter::Point,
            bias: 0.,
            srgb: false,
            bottom_up: false,
            border: None,
        });
    };
    let (f, file) = props::component_fields(e, id)?;
    let (wrap, filter, bias, srgb) = sampling(e, id)?;
    // The published single-level texture stores its rows top down. The BC
    // decoder works in authoring order, where the first row is at V=0.
    let count = i64::from(material::mips::count(e, id)?);
    let bc = match f.int("m_TextureFormat") {
        Some(10) => Some(Block::Bc1),
        Some(12) => Some(Block::Bc3),
        _ => None,
    };
    let bottom_up = bc.is_some() && count > 1 && file.is_some();
    let changed = e.gfx()?.mip_chains.contains_key(&id);
    let bottom_up = bottom_up && !changed;
    let levels = if count > 1 && !bottom_up {
        let (w, h) = material::texture_size(e, id)?;
        validate_mips(w as u32, h as u32, count)?;
        let mut levels = Vec::with_capacity(count as usize);
        for level in 0..count as i32 {
            let p = material::mips::published(e, id, level)?;
            levels.push(ImageSurface {
                width: p.width,
                height: p.height,
                rgba: p.rgba.to_vec(),
            });
        }
        Arc::new(levels)
    } else if let (Some(block), Some(file), true) = (bc, file, bottom_up) {
        let cached = e
            .gfx()?
            .offscreen_mips
            .as_ref()
            .filter(|(k, _)| *k == id)
            .map(|(_, v)| v.clone());
        if let Some(levels) = cached {
            levels
        } else {
            let mut width = u32::try_from(f.int("m_Width").unwrap_or(0)).unwrap_or(0);
            let mut height = u32::try_from(f.int("m_Height").unwrap_or(0)).unwrap_or(0);
            validate_mips(width, height, count)?;
            let mut sizes = Vec::with_capacity(count as usize);
            for _ in 0..count {
                sizes.push((width, height, block.level_bytes(width, height)));
                width = (width / 2).max(1);
                height = (height / 2).max(1);
            }
            let bytes = if let Some(s) = f
                .fields("m_StreamData")
                .filter(|s| s.int("size").unwrap_or(0) > 0)
            {
                let size = sizes.iter().map(|t| t.2).sum::<usize>();
                if u64::try_from(s.int("size").unwrap_or(0)).unwrap_or(0) < size as u64 {
                    return Err(host("truncated offscreen mip chain"));
                }
                e.files()?
                    .stream(
                        file,
                        s.string("path").unwrap_or(""),
                        u64::try_from(s.int("offset").unwrap_or(0))
                            .map_err(|_| host("offscreen texture offset"))?,
                        size as u64,
                    )
                    .map_err(anyhow_err)?
            } else if let Some(crate::managed::Value::Bytes(b)) = f.get("image data") {
                b.clone()
            } else {
                return Err(host("offscreen texture bytes missing"));
            };
            let mut source = bytes.as_slice();
            let mut levels = Vec::with_capacity(sizes.len());
            for (w, h, len) in sizes {
                let (prefix, rest) = source
                    .split_at_checked(len)
                    .ok_or_else(|| host("truncated BC mip level"))?;
                levels.push(block_compressed::decode(block, w, h, prefix).map_err(anyhow_err)?);
                source = rest;
            }
            let levels = Arc::new(levels);
            e.gfx()?.offscreen_mips = Some((id, levels.clone()));
            levels
        }
    } else {
        let p =
            material::pixels(e, id)?.ok_or_else(|| host("offscreen mesh has no texture pixels"))?;
        Arc::new(vec![ImageSurface {
            width: p.width,
            height: p.height,
            rgba: p.rgba.to_vec(),
        }])
    };
    Ok(Texture {
        levels,
        wrap,
        filter,
        bias,
        srgb,
        bottom_up,
        border: e.gfx()?.texture_borders.get(&id).copied(),
    })
}

/// Use the same authored sampling state and mip chain as offscreen meshes.
// An unscaled pass whose selected mip lands exactly on texel centers
// requires no filtering. Restrict this shortcut to power-of-two dimensions
// where the normalized half-texel coordinates are exactly representable.
fn centered_mip(p: &Pixels, decode: bool, encode: bool) -> Arc<[u8]> {
    if decode == encode {
        return p.rgba.clone();
    }
    let lut: [u8; 256] = std::array::from_fn(|i| {
        if decode {
            (crysirror_image::color::srgb8_to_linear(i as u8) * 255.).round() as u8
        } else {
            crysirror_image::color::linear_to_srgb8(i as f32 / 255.)
        }
    });
    let mut out = p.rgba.clone();
    for pixel in Arc::make_mut(&mut out).chunks_exact_mut(4) {
        for c in &mut pixel[..3] {
            *c = lut[*c as usize];
        }
    }
    out
}

pub(super) fn resample(
    e: &Engine,
    src: i32,
    dst: i32,
    w: u32,
    h: u32,
    scale: Vec2,
    offset: Vec2,
) -> R<Arc<[u8]>> {
    // A full-screen quad has constant derivatives. Decode only the one
    // or two selected levels, even for a many-level source.
    let (wrap, filter, bias, srgb) = sampling(e, src)?;
    let (sw, sh) = material::texture_size(e, src)?;
    let count = material::mips::count(e, src)?.max(1);
    let footprint = (scale.x * sw as f32 / w as f32)
        .abs()
        .max((scale.y * sh as f32 / h as f32).abs());
    let lod = (footprint.log2() + bias).clamp(0., (count - 1) as f32);
    let (lo, hi) = if filter == Filter::Trilinear {
        (lod.floor() as i32, lod.ceil() as i32)
    } else {
        (lod.round() as i32, lod.round() as i32)
    };
    let encode = e.settings()?.quality.color_space == 1
        && props::get_num(e, dst, "m_Flags", 0.)? as i64 & 4 != 0;
    let size = crysirror_image::rgba_len(w, h).map_err(anyhow_err)?;
    let mut levels = Vec::with_capacity(2);
    let mut bytes = 0usize;
    for level in lo..=hi {
        let p = material::mips::published(e, src, level)?;
        bytes = bytes
            .checked_add(p.rgba.len())
            .ok_or_else(|| host("Blit source size"))?;
        if bytes > crysirror_image::MAX_DECODED_BYTES {
            return Err(host("Blit mip pair exceeds image budget"));
        }
        if lo == hi
            && scale == Vec2::ONE
            && offset == Vec2::ZERO
            && (p.width, p.height, p.rgba.len()) == (w, h, size)
            && w.is_power_of_two()
            && h.is_power_of_two()
            && w.max(h) <= 1 << 22
        {
            return Ok(centered_mip(&p, srgb, encode));
        }
        levels.push(ImageSurface {
            width: p.width,
            height: p.height,
            rgba: p.rgba.to_vec(),
        });
    }
    let mut sampler = Sampler::new(&levels).map_err(anyhow_err)?;
    sampler.wrap = wrap;
    sampler.border = e.gfx()?.texture_borders.get(&src).copied();
    sampler.filter = filter;
    sampler.bias = lod.fract();
    sampler.srgb = srgb;
    let mut out = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| host("Blit destination allocation"))?;
    // The integer part of LOD is baked into the level selection above.
    let dx = [1. / levels[0].width as f32, 0.];
    let dy = [0., 1. / levels[0].height as f32];
    for y in 0..h {
        let v = (1. - (y as f32 + 0.5) / h as f32) * scale.y + offset.y;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32 * scale.x + offset.x;
            let color = sampler.sample([u, v], dx, dy);
            for (channel, c) in color.into_iter().enumerate() {
                out.push(if encode && channel < 3 {
                    crysirror_image::color::linear_to_srgb8(c)
                } else {
                    (c.clamp(0., 1.) * 255.).round() as u8
                });
            }
        }
    }
    Ok(out.into())
}

enum Shading {
    Ui(ui_default::Ui),
    SoftMask(SoftMask),
    Surface { tint: Vec4, cutoff: f32 },
    SunDirection { light: Vec3, tint: Vec3 },
    Phase(f32),
}

// Hidden/SoftMask: the vertex stage passes UV0 through unchanged. The
// pixel stage reads _Softness and _Alpha at $Globals offsets 32 and 36.
#[derive(Clone, Copy)]
struct SoftMask {
    softness: f32,
    alpha: f32,
    channels: u8,
}

impl SoftMask {
    fn shade(self, texture_alpha: f32, pixel: &mut [u8], srgb: bool) {
        use crysirror_image::color::{linear_to_srgb8, srgb8_to_linear};
        let src = (texture_alpha / self.softness.max(0.0001)).clamp(0., 1.) * self.alpha;
        // Blend SrcAlpha One, including the destination alpha channel.
        for (i, channel) in pixel.iter_mut().enumerate() {
            if self.channels & (8 >> i) == 0 {
                continue;
            }
            let nonlinear = srgb && i < 3;
            let dst = if nonlinear { srgb8_to_linear(*channel) } else { *channel as f32 / 255. };
            let out = dst + src * src.clamp(0., 1.);
            *channel = if nonlinear {
                linear_to_srgb8(out)
            } else {
                (out.clamp(0., 1.) * 255.).round() as u8
            };
        }
    }
}

fn phase_mask(uv: Vec2, phase: f32) -> f32 {
    let x = uv.x - 0.5;
    let y = uv.y - 0.5;
    let r = (0.25 - y * y).sqrt();
    let width = r * phase.abs();
    let start = width - r;
    let end = width + start;
    if x < start {
        0.0
    } else if x < end && start != end {
        (x - start) / (end - start)
    } else {
        1.0
    }
}

struct Draw {
    viewport: Option<[f32; 4]>,
    scissor: Option<[f32; 4]>,
    mesh: std::sync::Arc<MeshData>,
    group: usize,
    model: Mat4,
    shading: Shading,
    brightness: f32,
    scale: Vec2,
    offset: Vec2,
    texture: Option<i32>,
    cull: Cull,
}

impl Draw {
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        vp: Mat4,
        projection: Mat4,
        camera_world: Vec3,
        dst: &mut Pixels,
        depth: &mut [f32],
        stencil: &mut [u8],
        tex: &Texture,
        srgb: bool,
    ) -> R<()> {
        let mut sampler = Sampler::new(&tex.levels).map_err(anyhow_err)?;
        sampler.wrap = tex.wrap;
        sampler.border = tex.border;
        sampler.filter = tex.filter;
        sampler.bias = tex.bias;
        sampler.srgb = tex.srgb;
        sampler.bottom_up = tex.bottom_up;
        let mesh = &self.mesh;
        let group = &mesh.submeshes[self.group];
        if group.topology != 0 || group.indices.len() % 3 != 0 {
            return Err(host("offscreen pass requires triangle topology"));
        }
        // Unity viewport coordinates start at the bottom left. Clip projected
        // triangles to the viewport as well as the target and optional scissor.
        let width = dst.width as f32;
        let height = dst.height as f32;
        let [x, y, w, h] = self.viewport.unwrap_or([0., 0., width, height]);
        let [sx, sy, sw, sh] = self.scissor.unwrap_or([0., 0., width, height]);
        if w <= 0. || h <= 0. || sw <= 0. || sh <= 0. {
            return Ok(());
        }
        let region = Mat4::from_cols(
            Vec4::X * (w / width),
            Vec4::Y * (h / height),
            Vec4::Z,
            Vec4::new(
                (2. * x + w) / width - 1.,
                (2. * y + h) / height - 1.,
                0.,
                1.,
            ),
        );
        let mvp = region * vp * self.model;
        let screen_scale = (projection * Vec4::new(width, height, 0., 0.))
            .truncate()
            .truncate()
            .abs();
        let camera_object = self.model.inverse().transform_point3(camera_world);
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(mesh.positions.len())
            .map_err(|_| host("offscreen vertex budget"))?;
        vertices.extend(mesh.positions.iter().enumerate().map(|(i, &pos)| {
            let uv = mesh.uv[0].get(i).copied().unwrap_or_default();
            let uv = Vec2::new(uv.x, uv.y) * self.scale + self.offset;
            let clip = mvp * pos.extend(1.);
            if let Shading::Ui(ui) = self.shading {
                let color = mesh.colors.get(i).copied().unwrap_or([1.; 4]);
                return Vertex {
                    clip: clip.to_array(),
                    attributes: ui.attributes(color, uv, pos, clip.w, screen_scale),
                };
            }
            let normal = mesh.normals.get(i).copied().unwrap_or_default();
            let (normal, light) = match self.shading {
                Shading::Ui(_) | Shading::SoftMask(_) | Shading::Surface { .. } => (Vec3::ZERO, Vec3::ZERO),
                Shading::SunDirection { light, .. } => {
                    (self.model.transform_vector3(normal), light)
                }
                Shading::Phase(phase) => {
                    let eye = (camera_object - pos).normalize_or_zero();
                    (
                        normal,
                        (eye + 10.0 * Vec3::new(phase, -phase.abs(), -phase.abs()))
                            .normalize_or_zero(),
                    )
                }
            };
            Vertex {
                clip: clip.to_array(),
                attributes: [
                    normal.x, normal.y, normal.z, uv.x, uv.y, light.x, light.y, light.z, 0., 0.,
                ],
            }
        }));
        let cull = self.cull;
        let pixels = Arc::make_mut(&mut dst.rgba);
        for t in group.indices.chunks_exact(3) {
            let vertex = |i: u32| {
                i.checked_add(group.base_vertex)
                    .and_then(|j| vertices.get(j as usize))
                    .copied()
                    .ok_or_else(|| host("offscreen mesh index out of range"))
            };
            clip_triangle::rasterize(
                [vertex(t[0])?, vertex(t[1])?, vertex(t[2])?],
                dst.width as usize,
                dst.height as usize,
                cull,
                |i, z, a, dx, dy| {
                    if self.viewport.is_some() || self.scissor.is_some() {
                        let px = (i % dst.width as usize) as f32 + 0.5;
                        let py = height - (i / dst.width as usize) as f32 - 0.5;
                        if px < x.max(sx)
                            || px >= (x + w).min(sx + sw)
                            || py < y.max(sy)
                            || py >= (y + h).min(sy + sh)
                        {
                            return;
                        }
                    }
                    if let Some(d) = depth.get_mut(i) {
                        if match self.shading {
                            Shading::Ui(ui) => !ui.passes(z, *d),
                            _ => z > *d,
                        } {
                            return;
                        }
                    }
                    let normal = Vec3::new(a[0], a[1], a[2]);
                    let light = Vec3::new(a[5], a[6], a[7]);
                    let uv = Vec2::new(a[3], a[4]);
                    let texel = sampler.sample(uv.to_array(), [dx[3], dx[4]], [dy[3], dy[4]]);
                    let rgb = Vec3::from_slice(&texel);
                    let pixel = &mut pixels[i * 4..i * 4 + 4];
                    if let Shading::Ui(ui) = self.shading {
                        ui.shade(a, texel, pixel, srgb, stencil.get_mut(i));
                        return;
                    }
                    if let Shading::SoftMask(mask) = self.shading {
                        mask.shade(texel[3], pixel, srgb);
                        return;
                    }
                    if let Shading::Surface { tint, cutoff } = self.shading {
                        let color = Vec4::from_array(texel) * tint;
                        if color.w < cutoff {
                            return;
                        }
                        if let Some(d) = depth.get_mut(i) {
                            *d = z;
                        }
                        for k in 0..4 {
                            pixel[k] = if srgb && k < 3 {
                                crysirror_image::color::linear_to_srgb8(color[k])
                            } else {
                                (color[k].clamp(0., 1.) * 255.).round() as u8
                            };
                        }
                        return;
                    }
                    if let Some(d) = depth.get_mut(i) {
                        *d = z;
                    }
                    let before = Vec4::new(
                        pixel[0] as f32,
                        pixel[1] as f32,
                        pixel[2] as f32,
                        pixel[3] as f32,
                    ) / 255.;
                    let blended = match self.shading {
                        Shading::Ui(_) | Shading::SoftMask(_) | Shading::Surface { .. } => unreachable!(),
                        Shading::SunDirection { tint, .. } => {
                            let intensity =
                                (2. * normal.normalize_or_zero().dot(light)).clamp(0., 1.);
                            before
                                + ((rgb * tint).powf(0.3) * intensity * self.brightness).extend(1.)
                        }
                        Shading::Phase(p) => {
                            let diffuse =
                                normal.dot(light).max(0.).sqrt() * (1. - p.abs()) * 2.5 * rgb;
                            let alpha = (phase_mask(uv, p) * diffuse.dot(Vec3::splat(0.8))).min(1.);
                            let color =
                                (Vec3::ONE - (-diffuse * self.brightness).exp()).max(Vec3::ZERO);
                            color.extend(alpha) * alpha + before * (1. - alpha)
                        }
                    };
                    pixel.copy_from_slice(
                        &blended
                            .to_array()
                            .map(|v| (255. * v.clamp(0., 1.)).round() as u8),
                    );
                },
            );
        }
        Ok(())
    }
}

fn culling(model: Mat4, invert: bool, mode: i32) -> Cull {
    if mode == 0 {
        Cull::None
    } else if (model.determinant() < 0.) ^ invert ^ (mode == 1) {
        Cull::Clockwise
    } else {
        Cull::CounterClockwise
    }
}

pub(crate) fn render_meshes_to_target(
    e: &Engine,
    vm: &mut Runtime,
    cam: i32,
    target: i32,
    flags: i32,
) -> R<()> {
    render_from_view(e, vm, cam, target, flags, None)
}

pub(crate) fn render_from_view(
    e: &Engine, vm: &mut Runtime, cam: i32, target: i32, flags: i32,
    face: Option<(&camera::View, u32)>,
) -> R<()> {
    let (cam_fields, _) = props::component_fields(e, cam)?;
    rendertexture::ensure_pixels(e, target)?;
    let (w, h, invert) = {
        let g = e.gfx()?;
        let p = &g.textures[&target];
        (p.width, p.height, g.gl.invert_culling)
    };
    let camera_view;
    let (view, clip) = match face {
        Some((view, _)) => (view, view.projection * view.world_to_camera),
        None => {
            camera_view = camera::view_on_render_texture(e, cam, [w, h])?;
            (&camera_view, camera::culling(&cam_fields, &camera_view))
        }
    };
    let linear = e.settings()?.quality.color_space == 1;
    let srgb = linear && props::get_num(e, target, "m_Flags", 0.)? as i64 & 4 != 0;
    let mask = face.map(|(_, mask)| mask).unwrap_or_else(|| cam_fields
        .fields("m_CullingMask")
        .and_then(|s| s.int("m_Bits"))
        .or_else(|| cam_fields.int("m_CullingMask"))
        .unwrap_or(-1) as u32);
    let renderers = {
        let w = e.world()?;
        let mut out = Vec::new();
        for &id in &w.order {
            let Ok(o) = w.obj(id) else { continue };
            let Kind::Component(c) = &o.kind else {
                continue;
            };
            if o.class != 23
                || !c.fields.bool("m_Enabled").unwrap_or(c.enabled)
                || c.fields.bool("m_ForceRenderingOff") == Some(true)
            {
                continue;
            }
            let go = w.go(c.go)?;
            if go.scene == crate::native::loader::ASSET_SCENE
                || !(0..32).contains(&go.layer)
                || mask & (1 << go.layer) == 0
                || !w.active_in_hierarchy(c.go)
            {
                continue;
            }
            out.push((id, w.world_matrix(w.transform_of(c.go)?)?));
        }
        out
    };
    let mut draws = Vec::new();
    for (id, model) in renderers {
        let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
            continue;
        };
        let mesh = mesh::draw_mesh(e, mid)?;
        if crate::native::render::static_world::lod::outside(clip * model, mesh.bounds) {
            continue;
        }
        let instances = e.gfx()?.renderer_instances.get(&id).cloned();
        let mats = match instances {
            Some(v) => v,
            None => renderer::shared_materials(e, vm, id)?,
        };
        for (group, mat) in mats.into_iter().enumerate() {
            let Some(mat) = mat else { continue };

            if let Some(draw) = prepare(
                e,
                vm,
                target,
                &mesh,
                group,
                model,
                mat,
                Some(id),
                None,
                linear,
                invert,
                RasterRegion::default(),
            )? {
                draws.push(draw);
            }
        }
    }
    submit(
        e,
        target,
        flags,
        draws,
        view.projection * view.world_to_camera,
        view.projection,
        view.world_to_camera.inverse().transform_point3(Vec3::ZERO),
        srgb,
        w,
        h,
    )
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RasterRegion {
    pub viewport: Option<[f32; 4]>,
    pub scissor: Option<[f32; 4]>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn command(
    e: &Engine,
    vm: &mut Runtime,
    target: i32,
    mid: i32,
    group: i32,
    models: &[Mat4],
    mat: i32,
    pass: i32,
    renderer: Option<i32>,
    block: Option<&MaterialData>,
    state: RasterRegion,
) -> R<()> {
    if !matches!(pass, -1 | 0) {
        e.warn(format!(
            "offscreen draw: shader pass {pass} is not converted"
        ));
        return Ok(());
    }
    let mesh = mesh::draw_mesh(e, mid)?;
    let Ok(group) = usize::try_from(group) else {
        return Err(host("negative offscreen submesh"));
    };
    if group >= mesh.submeshes.len() {
        e.warn(format!(
            "offscreen draw: submesh {group} outside {} submeshes",
            mesh.submeshes.len()
        ));
        return Ok(());
    }
    rendertexture::ensure_pixels(e, target)?;
    let (w, h, view, proj, invert) = {
        let g = e.gfx()?;
        let p = &g.textures[&target];
        (
            p.width,
            p.height,
            g.gl.model_view,
            g.gl.projection,
            g.gl.invert_culling,
        )
    };
    let linear = e.settings()?.quality.color_space == 1;
    let srgb = linear && props::get_num(e, target, "m_Flags", 0.)? as i64 & 4 != 0;
    let mut draws = Vec::new();
    for &model in models {
        if let Some(draw) = prepare(
            e, vm, target, &mesh, group, model, mat, renderer, block, linear, invert, state,
        )? {
            draws.push(draw);
        }
    }
    submit(
        e,
        target,
        4,
        draws,
        proj * view,
        proj,
        view.inverse().transform_point3(Vec3::ZERO),
        srgb,
        w,
        h,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    e: &Engine,
    vm: &mut Runtime,
    target: i32,
    mesh: &Arc<MeshData>,
    group: usize,
    model: Mat4,
    mat: i32,
    renderer: Option<i32>,
    block: Option<&MaterialData>,
    linear: bool,
    invert: bool,
    state: RasterRegion,
) -> R<Option<Draw>> {
    let m = material::material(e, vm, mat)?;
    let program = program(e, &m)?;
    let Some(sub) = mesh.submeshes.get(group) else {
        return Ok(None);
    };
    if sub.topology != 0 {
        e.warn("offscreen draw: non-triangle surface not drawn");
        return Ok(None);
    }
    let shader = m
        .shader
        .map(|id| material::shader_name(e, id))
        .transpose()?
        .unwrap_or_default();
    if program.is_none()
        && shader != "UI/Default"
        && (m.render_queue > 2500
            || m.floats.get("_Mode").is_some_and(|v| *v >= 2.)
            || shader.contains("Transparent") && !shader.contains("Cutout"))
    {
        e.warn(format!(
            "offscreen draw: transparent pass {shader} not drawn"
        ));
        return Ok(None);
    }
    let g = e.gfx()?;
    let block = match renderer {
        Some(id) => g
            .property_blocks
            .get(&(id, group as i32))
            .or_else(|| g.property_blocks.get(&(id, -1)))
            .map(Arc::as_ref),
        None => block,
    };
    let float = |k: &str| {
        block
            .and_then(|b| b.floats.get(k))
            .or_else(|| m.floats.get(k))
            .copied()
    };
    let cull = culling(model, invert, float("_Cull").unwrap_or(2.) as i32);
    let v = |k: &str, d: Vec4| {
        block
            .and_then(|b| b.colors.get(k))
            .or_else(|| m.colors.get(k))
            .or_else(|| g.global_vectors.get(k))
            .copied()
            .unwrap_or(d)
    };
    let light = (v("_SunPosition", Vec4::ZERO) - v("_MoonPosition", Vec4::ZERO))
        .truncate()
        .normalize_or_zero();
    let tint = v("_Color", Vec4::splat(0.8)).truncate();
    let brightness = m
        .floats
        .get("_Brightness")
        .or_else(|| g.global_floats.get("_Brightness"))
        .copied()
        .unwrap_or(if program == Some(Program::Phase) {
            0.5
        } else {
            5.
        });
    let shading = match program {
        None if shader == "UI/Default" => {
            let prop = |k: &str| float(k).or_else(|| g.global_floats.get(k).copied());
            Shading::Ui(ui_default::Ui::new(&e.unity_version, linear, &m, prop, v))
        }
        None => {
            if !matches!(
                shader.as_str(),
                "Unlit/Texture" | "Unlit/Color" | "Unlit/Transparent Cutout"
            ) {
                e.warn(format!(
                    "offscreen draw: {shader} sampled as base color only, no shader execution"
                ));
            }
            let cut = shader.contains("Cutout")
                || m.keywords.iter().any(|k| k == "_ALPHATEST_ON")
                || float("_Mode") == Some(1.);
            let color = match shader.as_str() {
                "Unlit/Texture" | "Unlit/Transparent Cutout" => Vec4::ONE,
                "Unlit/Color" => v("_Color", Vec4::ONE),
                _ => v("_BaseColor", v("_Color", Vec4::ONE)),
            };
            let tint = Vec3::from_array(
                color
                    .truncate()
                    .to_array()
                    .map(|c| crate::native::render::static_world::project_color(c, linear)),
            )
            .extend(color.w);
            Shading::Surface {
                tint,
                cutoff: if cut {
                    float("_Cutoff").unwrap_or(0.5)
                } else {
                    0.
                },
            }
        }
        Some(Program::SoftMask) => {
            let prop = |k: &str| float(k).or_else(|| g.global_floats.get(k).copied());
            Shading::SoftMask(SoftMask {
                softness: prop("_Softness").unwrap_or(0.),
                alpha: prop("_Alpha").unwrap_or(0.),
                channels: prop("_ColorMask").unwrap_or(0.) as u8,
            })
        }
        Some(Program::SunDirection) => Shading::SunDirection { light, tint },
        Some(Program::Phase) => Shading::Phase(
            m.floats
                .get("_Phase")
                .or_else(|| g.global_floats.get("_Phase"))
                .copied()
                .unwrap_or(0.),
        ),
    };
    let soft_mask = program == Some(Program::SoftMask);
    let name = if !soft_mask && shader != "UI/Default" && m.textures.contains_key("_BaseMap") {
        "_BaseMap"
    } else {
        "_MainTex"
    };
    let tex = block
        .and_then(|b| b.textures.get(name))
        .or_else(|| m.textures.get(name));
    let tid = if shader == "Unlit/Color" {
        None
    } else {
        tex.and_then(|t| t.texture)
            .or_else(|| g.global_textures.get(name).copied())
    };
    if tid == Some(target) {
        e.warn("offscreen draw: cannot sample own color attachment");
        return Ok(None);
    }
    // This mask vertex program uses UV0 directly, without _MainTex_ST.
    let transform = tex.filter(|_| !soft_mask);
    Ok(Some(Draw {
        viewport: state.viewport,
        scissor: state.scissor,
        mesh: mesh.clone(),
        cull: if matches!(shading, Shading::Ui(_) | Shading::SoftMask(_)) {
            Cull::None
        } else {
            cull
        },
        group,
        model,
        shading,
        brightness,
        texture: tid,
        scale: transform.map_or(Vec2::ONE, |t| t.scale),
        offset: transform.map_or(Vec2::ZERO, |t| t.offset),
    }))
}

#[allow(clippy::too_many_arguments)]
fn submit(
    e: &Engine,
    target: i32,
    flags: i32,
    draws: Vec<Draw>,
    vp: Mat4,
    projection: Mat4,
    eye: Vec3,
    srgb: bool,
    w: u32,
    h: u32,
) -> R<()> {
    if draws.is_empty() {
        if flags != 4 {
            let mut g = e.gfx()?;
            g.offscreen_depth.remove(&target);
            g.offscreen_stencil.remove(&target);
        }
        return Ok(());
    }
    let has_depth = props::get_num(e, target, "m_Depth", 0.)? > 0.;
    let has_stencil = rendertexture::has_stencil(e, target)?;
    let mut g = e.gfx()?;
    let mut depth = g.offscreen_depth.remove(&target).unwrap_or_default();
    let mut stencil = g.offscreen_stencil.remove(&target).unwrap_or_default();
    if has_stencil
        && (draws
            .iter()
            .any(|d| matches!(d.shading,Shading::Ui(ui) if ui.needs_stencil()))
            || !stencil.is_empty())
    {
        let length = w as usize * h as usize;
        if flags != 4 || stencil.len() != length {
            stencil.clear();
            stencil
                .try_reserve(length)
                .map_err(|_| host("offscreen stencil allocation failed"))?;
            stencil.resize(length, 0);
        }
    } else {
        stencil.clear();
    }
    if has_depth {
        let len = w as usize * h as usize;
        if depth.len() != len {
            depth
                .try_reserve(len.saturating_sub(depth.len()))
                .map_err(|_| host("offscreen depth allocation failed"))?;
            depth.resize(len, 1.);
        }
        if flags != 4 {
            depth.fill(1.);
        }
    } else {
        depth.clear();
    }
    drop(g);
    // Stream one texture chain at a time, without holding the graphics lock
    // during texture loading. Do not retain the whole level's decoded mips.
    let mut last = None;
    for draw in draws {
        if !last.as_ref().is_some_and(|(id, _)| *id == draw.texture) {
            match texture(e, draw.texture) {
                Ok(source) => last = Some((draw.texture, source)),
                Err(err) => {
                    e.warn(format!("offscreen draw: texture {:?}: {err}", draw.texture));
                    continue;
                }
            }
        }
        let Some((_, source)) = &last else { continue };
        let mut g = e.gfx()?;
        let revision = g.revision();
        let dst = g
            .textures
            .get_mut(&target)
            .ok_or_else(|| host("missing render target"))?;
        draw.draw(
            vp,
            projection,
            eye,
            dst,
            &mut depth,
            &mut stencil,
            source,
            srgb,
        )?;
        dst.revision = revision;
    }
    if has_depth {
        e.gfx()?.offscreen_depth.insert(target, depth);
    }
    if !stencil.is_empty() {
        e.gfx()?.offscreen_stencil.insert(target, stencil);
    }
    Ok(())
}

#[test]
fn mirrored_target_tracks_motion_culling_cutout_and_depth() -> R<()> {
    use crate::native::gfx::SubMesh;
    let mut dst = Pixels {
        width: 32,
        height: 32,
        revision: 0,
        rgba: vec![0; 4096].into(),
    };
    let mut depth = vec![1.; 1024];
    let source = Texture {
        levels: Arc::new(vec![ImageSurface {
            width: 1,
            height: 1,
            rgba: vec![255, 128, 64, 255],
        }]),
        wrap: [Wrap::Clamp; 2],
        filter: Filter::Point,
        bias: 0.,
        srgb: false,
        bottom_up: false,
        border: None,
    };
    let mesh = MeshData {
        positions: vec![
            Vec3::new(-0.9, -0.5, 0.),
            Vec3::new(-0.5, 0.5, 0.),
            Vec3::new(-0.1, -0.5, 0.),
        ],
        submeshes: vec![SubMesh {
            indices: vec![0, 1, 2],
            topology: 0,
            base_vertex: 0,
        }],
        ..Default::default()
    };
    let mut draw = Draw {
        viewport: None,
        scissor: None,
        mesh: Arc::new(mesh),
        group: 0,
        model: Mat4::IDENTITY,
        shading: Shading::Surface {
            tint: Vec4::ONE,
            cutoff: 0.5,
        },
        brightness: 1.,
        scale: Vec2::ONE,
        offset: Vec2::ZERO,
        texture: None,
        cull: culling(Mat4::IDENTITY, false, 2),
    };
    let mirror = Mat4::from_scale(Vec3::new(-1., 1., 1.));
    let pixel = |x: usize| 4 * (16 * 32 + x);
    draw.draw(
        mirror,
        Mat4::IDENTITY,
        Vec3::ZERO,
        &mut dst,
        &mut depth,
        &mut [],
        &source,
        false,
    )?;
    assert!(dst.rgba.iter().all(|b| *b == 0));
    draw.cull = culling(draw.model, true, 2);
    draw.draw(
        mirror,
        Mat4::IDENTITY,
        Vec3::ZERO,
        &mut dst,
        &mut depth,
        &mut [],
        &source,
        false,
    )?;
    assert_eq!(&dst.rgba[pixel(24)..pixel(24) + 4], &[255, 128, 64, 255]);
    assert_eq!(dst.rgba[pixel(8)], 0);
    draw.model = Mat4::from_translation(Vec3::Z * 0.25);
    draw.shading = Shading::Surface {
        tint: Vec4::Y,
        cutoff: 0.,
    };
    draw.draw(
        mirror,
        Mat4::IDENTITY,
        Vec3::ZERO,
        &mut dst,
        &mut depth,
        &mut [],
        &source,
        false,
    )?;
    assert_eq!(dst.rgba[pixel(24)], 255);
    draw.model = Mat4::from_translation(Vec3::X);
    draw.shading = Shading::Surface {
        tint: Vec4::ZERO,
        cutoff: 0.5,
    };
    draw.draw(
        mirror,
        Mat4::IDENTITY,
        Vec3::ZERO,
        &mut dst,
        &mut depth,
        &mut [],
        &source,
        false,
    )?;
    assert_eq!(depth[pixel(8) / 4], 1.);
    draw.shading = Shading::Surface {
        tint: Vec4::ONE,
        cutoff: 0.5,
    };
    draw.draw(
        mirror,
        Mat4::IDENTITY,
        Vec3::ZERO,
        &mut dst,
        &mut depth,
        &mut [],
        &source,
        false,
    )?;
    assert_eq!(dst.rgba[pixel(8)], 255);
    Ok(())
}

#[test]
fn centered_mip_matches_filtered_blit_for_every_channel_value() {
    let image = ImageSurface {
        width: 16,
        height: 16,
        rgba: (0..=255u8).flat_map(|i| [i, 255 - i, i ^ 127, i]).collect(),
    };
    let p = Pixels {
        width: 16,
        height: 16,
        rgba: image.rgba.clone().into(),
        revision: 1,
    };
    for decode in [false, true] {
        let mut sampler = Sampler::new(std::slice::from_ref(&image)).unwrap();
        sampler.srgb = decode;
        sampler.filter = Filter::Bilinear;
        for encode in [false, true] {
            let got = centered_mip(&p, decode, encode);
            assert_eq!(Arc::ptr_eq(&p.rgba, &got), decode == encode);
            for i in 0..256 {
                let uv = [
                    ((i % 16) as f32 + 0.5) / 16.,
                    1. - ((i / 16) as f32 + 0.5) / 16.,
                ];
                let sampled = sampler.sample(uv, [1. / 16., 0.], [0., 1. / 16.]);
                for (k, v) in sampled.into_iter().enumerate() {
                    let expected = if k < 3 && encode {
                        crysirror_image::color::linear_to_srgb8(v)
                    } else {
                        (v * 255.).round() as u8
                    };
                    assert_eq!(got[4 * i + k], expected);
                }
            }
        }
    }
}

#[test]
fn soft_mask_blends_coverage_only_into_selected_channels() {
    let mut pixel = [8, 10, 15, 34];
    let mask = SoftMask { softness: 0.5, alpha: 0.5, channels: 0b1010 };
    mask.shade(0.25, &mut pixel, false);
    // src = .5 * .5, Blend SrcAlpha One adds .0625.
    assert_eq!(pixel, [24, 10, 31, 34]);
    mask.shade(1., &mut pixel, false);
    assert_eq!(pixel, [88, 10, 95, 34]);
    let mask = SoftMask { softness: 0., alpha: 1., channels: 0b0001 };
    mask.shade(0., &mut pixel, true);
    assert_eq!(pixel, [88, 10, 95, 34]);
    mask.shade(0.00005, &mut pixel, true);
    assert_eq!(pixel, [88, 10, 95, 98]);
    let mut pixel = [0; 4];
    SoftMask { channels: 15, ..mask }.shade(0.00005, &mut pixel, true);
    assert_eq!(pixel, [137, 137, 137, 64]);
}
