// SPDX-License-Identifier: MPL-2.0
//! Diffuse ambient probe for the built-in cubemap and six-sided skies.
//! Integrate the source intensity, not the tonemapped main camera pixels.
use super::*;
use crate::native::{
    bind::{auto, runtime, sh},
    render::static_world::{project_color, volumes},
};
use crysirror_dotnet::clr::Runtime;
use crysirror_image::block_compressed::{self, Block};

const SIDE: usize = 16;
const ORDER: [usize; 6] = [2, 3, 4, 5, 0, 1];

fn rgb(pixel: &[u8], linear: bool) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| {
        project_color(pixel[i] as f32 / 255., linear)
    }))
}

fn project(
    mut radiance: impl FnMut(usize, usize, usize) -> Vec3,
    rotation: f32,
    gain: Vec3,
) -> Result<[f32; 27]> {
    let mut coeff = [0.; 27];
    let mut total = 0.;
    // Unity rotates the geometry in the XZ plane: +90 sends +Z to -X.
    // A camera ray below uses the inverse to recover the source direction.
    let rotate = glam::Mat3::from_rotation_y(-rotation.to_radians());
    for (face, &index) in ORDER.iter().enumerate() {
        let (_, normal, up) = FACES[index];
        let right = up.cross(normal);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let uv = |i: usize| (2 * i + 1) as f32 / SIDE as f32 - 1.;
                let v = normal + right * uv(x) + up * uv(y);
                let inv = v.length_recip();
                let omega = inv * inv * inv;
                let color = radiance(face, x, y) * gain;
                ensure!(color.is_finite(), "non-finite sky sample");
                sh::add_directional(&mut coeff, rotate * (v * inv), (color * omega).to_array());
                total += omega;
            }
        }
    }
    // Undo AddDirectionalLight's unit-peak normalization (16 pi / 17)
    // and normalize the sampled solid angles to 4 pi.
    for c in &mut coeff {
        *c *= 4.25 / total;
    }
    ensure!(coeff.iter().all(|v| v.is_finite()), "sky SH overflow");
    Ok(coeff)
}

fn index(i: usize, n: usize, side: usize) -> usize {
    ((2 * i + 1) * n) / (2 * side)
}

fn cube_pixels(e: &Engine, id: i32, linear: bool, side: usize) -> Result<Vec<Vec3>> {
    let (cube, source) = cube_source(e, id)?;
    let mip = cube
        .edge
        .ilog2()
        .saturating_sub(side.ilog2())
        .min(cube.levels - 1);
    let n = (cube.edge >> mip) as usize;
    let mut out = Vec::with_capacity(6 * side * side);
    if let Source::Runtime(levels) = &source {
        let pixels = &levels[mip as usize];
        ensure!(pixels.len() == 6 * n * n, "incorrect cube slices");
        for face in 0..6 {
            for y in 0..side {
                for x in 0..side {
                    out.push(rgb(
                        &pixels[(face * n + index(y, n, side)) * n + index(x, n, side)],
                        linear,
                    ));
                }
            }
        }
        return Ok(out);
    }
    let face_size = cube.byte_len()? / 6;
    let skip = if mip == 0 {
        0
    } else {
        Cube {
            levels: mip,
            ..cube
        }
        .byte_len()?
            / 6
    };
    let block = match cube.format {
        Compression::Bc1 => Some(Block::Bc1),
        Compression::Bc3 => Some(Block::Bc3),
        Compression::Bc7 => Some(Block::Bc7),
        Compression::Bc6hUnsigned => Some(Block::Bc6hUnsigned),
        _ => None,
    };
    if cube.format == Compression::Bc6hUnsigned {
        e.warn("DynamicGI: BC6H ambient integration uses the LDR block decoder");
    }
    // Fetch one row (or BC block row) at a time, including when there are
    // no small mips. Avoid a second copy of an HDR sky on the managed heap.
    let stride = block.map_or_else(
        || {
            n * if cube.format == Compression::Rgba16Float {
                8
            } else {
                4
            }
        },
        |b| n.div_ceil(4) * b.block_bytes(),
    );
    for face in 0..6 {
        let mut last = None;
        let mut data = Vec::new();
        for y in 0..side {
            let row = n - 1 - index(y, n, side);
            let r = if block.is_some() { row / 4 } else { row };
            if last != Some(r) {
                data = source.bytes(e, id, face * face_size + skip + r * stride, stride)?;
                if let Some(b) = block {
                    data = block_compressed::decode(b, n as u32, 4, &data)?.rgba;
                }
                last = Some(r);
            }
            for x in 0..side {
                let ix = index(x, n, side);
                out.push(if cube.format == Compression::Rgba16Float {
                    Vec3::from_array(std::array::from_fn(|c| {
                        let off = ix * 8 + c * 2;
                        runtime::half_to_f32(u16::from_le_bytes([data[off], data[off + 1]]))
                    }))
                } else {
                    let off = 4 * (ix + if block.is_some() { (row % 4) * n } else { 0 });
                    rgb(
                        &data[off..],
                        linear && cube.format != Compression::Bc6hUnsigned,
                    )
                });
            }
        }
    }
    Ok(out)
}

fn srgb(e: &Engine, id: i32, linear: bool) -> Result<bool> {
    Ok(linear && props::get_num(e, id, "m_ColorSpace", 1.)? == 1.)
}

/// Project the unexposed HDRI once per source revision and rotation.
/// The camera and sky exposures are applied separately by the caller.
#[derive(Default)]
pub(crate) struct CubeProbe {
    last: Option<((i32, u64, u32, u32, bool), [f32; 27])>,
}

impl CubeProbe {
    pub(crate) fn read(&mut self, e: &Engine, id: i32, rotation: f32) -> Result<[f32; 27]> {
        let linear = e.settings()?.quality.color_space == 1;
        let key = {
            let g = e.gfx()?;
            (id, g.textures.get(&id).map_or(0, |p| p.revision),
             g.texture_updates.get(&id).copied().unwrap_or_default(), rotation.to_bits(), linear)
        };
        if let Some((old, coeff)) = self.last && old == key {
            return Ok(coeff);
        }
        let pixels = cube_pixels(e, id, srgb(e, id, linear)?, SIDE)?;
        let coeff = project(|face, x, y| pixels[(face * SIDE + y) * SIDE + x],
                            rotation, Vec3::ONE)?;
        self.last = Some((key, coeff));
        Ok(coeff)
    }
}

pub(crate) fn update(e: &Engine, vm: &mut Runtime) -> Result<[f32; 27]> {
    let (f, file) = auto::static_fields(e, "UnityEngine.RenderSettings")?;
    let linear = e.settings()?.quality.color_space == 1;
    let mode = f.int("m_AmbientMode").unwrap_or(0);
    if matches!(mode, 1 | 4) {
        return volumes::ambient_coefficients(&f, linear)
            .context("missing gradient or custom ambient data");
    }
    let intensity = f.float("m_AmbientIntensity").unwrap_or(1.).max(0.) as f32;
    let mat = if mode == 0 {
        let v = props::resolve_pointer(e, vm, file, f.pptr("m_SkyboxMaterial"))?;
        e.world()?.try_id(&v)
    } else {
        ensure!(mode == 3, "unsupported ambient mode {mode}");
        None
    };
    let Some(id) = mat else {
        let values = f
            .components("m_AmbientSkyColor")
            .filter(|v| v.len() >= 3)
            .unwrap_or_else(|| vec![0.212, 0.227, 0.259]);
        let mut c = [0.; 27];
        for i in 0..3 {
            c[9 * i] = project_color(values[i], linear) * intensity;
        }
        return Ok(c);
    };
    let (pixels, _, rotation, gain) = samples(e, vm, id, linear, SIDE)?;
    project(
        |face, x, y| pixels[(face * SIDE + y) * SIDE + x],
        rotation,
        gain * intensity,
    )
}

// Keep only the last decoded source grid for synchronous secondary cameras.
// Exposure, tint, orientation and projection change independently every frame.
pub(crate) struct SkySamples {
    ids: [Option<i32>; 6],
    revisions: [(u64, u32); 6],
    linear: bool,
    side: usize,
    pixels: Arc<Vec<Vec3>>,
}

impl SkySamples {
    pub(crate) fn references(&self, id: i32) -> bool {
        self.ids.contains(&Some(id))
    }
}

fn samples(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    linear: bool,
    side: usize,
) -> Result<(Arc<Vec<Vec3>>, usize, f32, Vec3)> {
    let m = material::material(e, vm, id)?;
    let rotation = m.floats.get("_Rotation").copied().unwrap_or_default();
    let tint = m
        .colors
        .get("_Tint")
        .copied()
        .unwrap_or(Vec4::splat(0.5))
        .truncate();
    let gain = Vec3::from_array(
        tint.to_array()
            .map(|v| project_color(v, linear) / project_color(0.5, linear)),
    ) * m.floats.get("_Exposure").copied().unwrap_or(1.);
    let texture = |key: &str| m.textures.get(key).and_then(|t| t.texture);
    let mut ids = [None; 6];
    let mut extent = 0;
    let cube = if let Some(id) = texture("_Tex")
        && e.world()?.obj(id)?.class == 89
    {
        ids[0] = Some(id);
        extent = cube_source(e, id)?.0.edge as usize;
        Some(id)
    } else {
        for (slot, i) in ids.iter_mut().zip(ORDER) {
            let id = texture(FACES[i].0)
                .context("sky shader has no cubemap or six directional textures")?;
            let (w, h) = material::texture_size(e, id)?;
            ensure!(w > 0 && h > 0, "empty sky face");
            extent = extent.max(w.max(h) as usize);
            *slot = Some(id);
        }
        None
    };
    // SH uses a fixed quadrature grid. Background reconstruction needs at
    // most one sample per source texel, with bilinear lookup at render time.
    let cache = side > SIDE;
    let side = if cache { side.min(extent) } else { side };
    let revisions = {
        let mut g = e.gfx()?;
        let rev = ids.map(|id| {
            id.map_or((0, 0), |id| {
                (
                    g.textures.get(&id).map_or(0, |p| p.revision),
                    g.texture_updates.get(&id).copied().unwrap_or_default(),
                )
            })
        });
        if cache {
            if let Some(last) = &g.sky_samples
                && last.ids == ids
                && last.revisions == rev
                && last.linear == linear
                && last.side == side
            {
                return Ok((last.pixels.clone(), side, rotation, gain));
            }
            g.sky_samples = None;
        }
        rev
    };
    let pixels = if let Some(id) = cube {
        cube_pixels(e, id, srgb(e, id, linear)?, side)?
    } else {
        let mut pixels = Vec::with_capacity(side * side * 6);
        for id in ids.into_iter().flatten() {
            let (w, h) = material::texture_size(e, id)?;
            let mip = w.min(h).ilog2().saturating_sub(side.ilog2()) as i32;
            let mip = mip.min(material::mips::count(e, id)?.max(1) - 1);
            let face = material::mips::published(e, id, mip)?;
            let (w, h) = (face.width as usize, face.height as usize);
            ensure!(
                w > 0 && h > 0 && face.rgba.len() == w * h * 4,
                "bad sky face dimensions"
            );
            let linear = srgb(e, id, linear)?;
            for y in 0..side {
                for x in 0..side {
                    let off = 4 * ((h - 1 - index(y, h, side)) * w + index(x, w, side));
                    pixels.push(rgb(&face.rgba[off..], linear));
                }
            }
        }
        pixels
    };
    let pixels = Arc::new(pixels);
    if cache {
        e.gfx()?.sky_samples = Some(SkySamples {
            ids,
            revisions,
            linear,
            side,
            pixels: pixels.clone(),
        });
    }
    Ok((pixels, side, rotation, gain))
}

fn lookup(pixels: &[Vec3], side: usize, d: Vec3) -> Vec3 {
    let a = d.abs();
    let axis = if a.x >= a.y && a.x >= a.z {
        0
    } else if a.y >= a.z {
        1
    } else {
        2
    };
    let face = 2 * axis + usize::from(d[axis] < 0.);
    let (_, normal, up) = FACES[ORDER[face]];
    let v = d / a[axis].max(1e-12);
    let coord = |t: f32| ((t + 1.) * 0.5 * side as f32 - 0.5).clamp(0., (side - 1) as f32);
    let x = coord(v.dot(up.cross(normal)));
    let y = coord(v.dot(up));
    let row = |iy: usize| {
        let base = (face * side + iy) * side;
        pixels[base + x as usize].lerp(pixels[base + x.ceil() as usize], x.fract())
    };
    row(y as usize).lerp(row(y.ceil() as usize), y.fract())
}

/// Draw the sky from the camera orientation, even for a reflected view with
/// an oblique near plane. Translation and depth clipping do not affect rays.
pub(crate) fn background(e: &Engine, vm: &mut Runtime, cam: i32, target: i32) -> Result<()> {
    background_view(e, vm, cam, target, &camera::view(e, cam)?)
}

pub(crate) fn background_view(e: &Engine, vm: &mut Runtime, cam: i32, target: i32, view: &camera::View) -> Result<()> {
    let Some(id) = crate::native::render::skybox::camera_material(e, vm, cam)? else {
        return Ok(());
    };
    let linear = e.settings()?.quality.color_space == 1;
    let srgb = linear && props::get_num(e, target, "m_Flags", 0.)? as i64 & 4 != 0;
    let (width, height) = {
        let g = e.gfx()?;
        let p = &g.textures[&target];
        (p.width as usize, p.height as usize)
    };
    // Bound transient decoded radiance to 6 * 512^2 * 12 bytes.
    let side = width.max(height).clamp(SIDE, 512);
    let (pixels, side, rotation, gain) = samples(e, vm, id, linear, side)?;
    let inv = glam::Mat3::from_rotation_y(rotation.to_radians())
        * glam::Mat3::from_mat4(view.world_to_camera.inverse());
    let p = view.projection;
    ensure!(
        inv.is_finite() && p.x_axis.x.abs() > 1e-8 && p.y_axis.y.abs() > 1e-8,
        "invalid camera sky projection"
    );
    let mut gfx = e.gfx()?;
    let rev = gfx.revision();
    let dst = gfx.textures.get_mut(&target).context("sky render target")?;
    let rgba = Arc::make_mut(&mut dst.rgba);
    for y in 0..height {
        for x in 0..width {
            let d = Vec3::new(
                ((2 * x + 1) as f32 / width as f32 - 1. + p.z_axis.x) / p.x_axis.x,
                (1. - (2 * y + 1) as f32 / height as f32 + p.z_axis.y) / p.y_axis.y,
                -1.,
            );
            let rgb = lookup(&pixels, side, inv * d) * gain;
            let i = 4 * (y * width + x);
            for c in 0..3 {
                rgba[i + c] = if srgb {
                    crysirror_image::color::linear_to_srgb8(rgb[c])
                } else {
                    (255. * rgb[c].clamp(0., 1.)).round() as u8
                };
            }
            rgba[i + 3] = 255;
        }
    }
    dst.revision = rev;
    Ok(())
}

#[test]
fn sky_lookup_distinguishes_faces_and_reflected_orientation() {
    let faces = (0..24).map(|i| Vec3::splat(i as f32)).collect::<Vec<_>>();
    for (f, i) in ORDER.into_iter().enumerate() {
        let (_, normal, up) = FACES[i];
        assert_eq!(lookup(&faces, 2, normal).x, 4. * f as f32 + 1.5);
        assert_eq!(lookup(&faces, 2, normal + up * 0.5).x, 4. * f as f32 + 2.5);
    }
    assert_eq!(lookup(&faces, 2, Vec3::new(-0.5, -0.5, 1.)).x, 16.);
    assert_eq!(lookup(&faces, 2, Vec3::new(-0.5, 0.5, 1.)).x, 18.);
}

#[test]
fn sky_projection_preserves_hdr_and_follows_rotation() -> Result<()> {
    let c = project(|_, _, _| Vec3::new(4., 1., 0.5), 0., Vec3::splat(0.5))?;
    for dir in [Vec3::X, Vec3::NEG_Y, Vec3::Z] {
        assert!(
            Vec3::from_array(sh::evaluate(&c, dir)).abs_diff_eq(Vec3::new(2., 0.5, 0.25), 1e-4)
        );
    }
    let source = |face, _, _| if face == 4 { Vec3::X } else { Vec3::ZERO };
    let a = project(source, 0., Vec3::ONE)?;
    let b = project(source, 90., Vec3::ONE)?;
    assert!(sh::evaluate(&a, Vec3::Z)[0] > sh::evaluate(&a, Vec3::NEG_Z)[0] + 0.4);
    assert!((sh::evaluate(&b, Vec3::NEG_X)[0] - sh::evaluate(&a, Vec3::Z)[0]).abs() < 1e-4);
    Ok(())
}

#[test]
#[ignore = "compile tests/fixtures/CameraPass.cs as CAMERA_PASS_HARNESS first"]
fn reflection_sky_frames() -> Result<()> {
    use crate::managed::{Fields, Value as F};
    use crate::native::{
        bind::{core, rendertexture},
        gfx::{Pixels, TexEnv},
        session,
        world::{Component, Kind},
    };
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(std::env::var("CAMERA_PASS_HARNESS")?)?)?;
    let e = session::empty_engine("2018.2.21f1", [640, 360]);
    camera::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Sky", "Sky.unity", 0);
    e.world()?.active_scene = scene;
    let go = core::create_game_object(&e, &mut vm, None, "Sky", false)?;
    let ty = vm.find_type(asm, "UnityEngine.Camera")?;
    let obj = vm.new_object(&ty)?;
    let cam = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(
            &mut vm,
            id,
            obj,
            20,
            ty,
            "Camera".into(),
            Kind::Component(Component {
                go,
                enabled: true,
                fields: Fields::default(),
                file: None,
            }),
        )?;
        w.go_mut(go)?.components.push(id);
        id
    };
    let mut asset = |name: &str, class, fields| -> Result<i32> {
        let ty = vm.find_type(asm, name)?;
        let obj = vm.new_object(&ty)?;
        Ok(material::new_asset(&e, &mut vm, obj, class, name, fields)?)
    };
    let target = asset(
        "UnityEngine.RenderTexture",
        84,
        rendertexture::defaults(640, 360),
    )?;
    let mid = asset("UnityEngine.Material", 21, Fields::default())?;
    let n = 128usize;
    let raw = (0..6 * n * n)
        .flat_map(|i| {
            [
                32 * (i / (n * n)) as u8,
                (i / n % n) as u8,
                (i % n) as u8,
                255,
            ]
        })
        .collect();
    let cube = asset(
        "UnityEngine.Cubemap",
        89,
        Fields(vec![
            ("m_Width".into(), F::Int(n as i64)),
            ("m_Height".into(), F::Int(n as i64)),
            ("m_ImageCount".into(), F::Int(6)),
            ("m_MipCount".into(), F::Int(1)),
            ("m_TextureFormat".into(), F::Int(4)),
            ("image data".into(), F::Bytes(raw)),
        ]),
    )?;
    let mut m = MaterialData::default();
    m.textures.insert(
        "_Tex".into(),
        TexEnv {
            texture: Some(cube),
            scale: glam::Vec2::ONE,
            offset: glam::Vec2::ZERO,
        },
    );
    e.gfx()?.materials.insert(mid, Arc::new(m));
    e.gfx()?.textures.insert(
        target,
        Pixels {
            width: 640,
            height: 360,
            rgba: vec![0; 640 * 360 * 4].into(),
            revision: 0,
        },
    );
    let rs = "UnityEngine.RenderSettings";
    auto::static_fields(&e, rs)?;
    auto::store(
        &e,
        rs,
        None,
        "m_SkyboxMaterial",
        F::PPtr(crate::PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: mid.into(),
        }),
    )?;
    let mut timings = Vec::new();
    let mut colors = Vec::new();
    for i in 0..61 {
        material::update_material(&e, &mut vm, mid, |m| {
            m.floats.insert("_Rotation".into(), i as f32 * 1.5);
        })?;
        let start = std::time::Instant::now();
        background(&e, &mut vm, cam, target)?;
        timings.push(start.elapsed().as_secs_f64() * 1000.);
        colors.push(e.gfx()?.textures[&target].rgba[(180 * 640 + 320) * 4]);
    }
    assert!(
        colors[0] > colors[60],
        "expected +Z followed by +X, got {colors:?}"
    );
    assert_eq!(colors[60], 0);
    let first = e.gfx()?.sky_samples.as_ref().unwrap().pixels.clone();
    assert_eq!(first.len(), 6 * n * n);
    let linear = e.settings()?.quality.color_space == 1;
    let (same, _, _, _) = samples(&e, &mut vm, mid, linear, 512)?;
    assert!(Arc::ptr_eq(&first, &same));
    e.gfx()?.texture_updated(cube);
    let (new, _, _, _) = samples(&e, &mut vm, mid, linear, 512)?;
    assert!(!Arc::ptr_eq(&first, &new));
    e.gfx()?.forget_texture(cube);
    assert!(e.gfx()?.sky_samples.is_none());
    let cold = timings.remove(0);
    timings.sort_by(f64::total_cmp);
    eprintln!(
        "sky_ms cold={cold:.3} median={:.3} p95={:.3} max={:.3} center={:?}",
        timings[29],
        timings[56],
        timings[59],
        [colors[0], colors[60]]
    );
    Ok(())
}
