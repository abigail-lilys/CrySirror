// SPDX-License-Identifier: MPL-2.0
//! `Graphics` and `GL`: texture copies and blits on the engine's pixel
//! storage, the active render target, GL matrix state, and draw submissions
//! (DrawMesh*, GL immediate primitives) queued for the frame's presentation.
//! Recognized cooked material passes evaluate their original pixel semantics.
//! Other material blits currently copy the source and report the shader once.
mod weather;
mod instances5;
mod render_params;
pub(super) mod vertex_lights_56;
mod copy;
pub(super) use copy::copy as copy_texture;
pub(crate) mod offscreen;
pub(super) use offscreen::render_meshes_to_target;
use super::{on, on_defaulted};
use crate::native::{
    Engine, R, Shared,
    gfx::Pixels,
    math::{bool_arg, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

/// Dispatch a sealed batch at the render boundary. Reentrant submissions
/// wait for the next pass. No foreign address is invoked on the host.
pub(crate) fn render_events(e: &Engine, vm: &mut Runtime) -> R<()> {
    let events = std::mem::take(&mut e.gfx()?.plugin_events);
    for (callback, event) in events {
        vm.call_delegate(callback.object(), &[Value::I32(event)])?;
    }
    crate::native::render::static_world::skinned_buffers::collect(e, vm)?;
    super::mesh::release_stale_views(e, vm)
}

/// A queued mesh draw.
#[derive(Clone, Debug)]
pub(crate) struct DrawCall {
    /// A whole prototype renderer scheduled for a shadow-only draw.
    pub shadow_prototype: Option<i32>,
    pub instance: Option<instances5::Instance>,
    pub mesh: i32,
    pub submesh: i32,
    pub matrix: Mat4,
    pub material: Option<i32>,
    pub layer: i32,
    pub camera: Option<i32>,
}

/// GL immediate-mode state.
#[derive(Clone, Debug)]
pub(crate) struct Gl {
    pub stack: Vec<(Mat4, Mat4)>,
    pub model_view: Mat4,
    pub projection: Mat4,
    pub viewport: [f32; 4],
    pub mode: Option<i32>,
    pub color: Vec4,
    pub uv: Vec3,
    pub vertices: Vec<(Vec3, Vec4, Vec3)>,
    /// Completed primitives: mode, model-view-projection, vertices, the
    /// main texture of the material pass set when they were issued.
    pub primitives: Vec<(i32, Mat4, Vec<(Vec3, Vec4, Vec3)>, Option<i32>, Option<crysirror_scene::layer::Blend>)>,
    // The immediate renderer supplies one independent UV/texture stage.
    pub texture_env: [Vec4; 1],
    pub app_blend: Option<crysirror_scene::layer::Blend>,
    pub explicit_clears: Vec<i32>,
    /// `_MainTex` of the material whose pass was last set (`Material.SetPass`).
    pub pass_texture: Option<i32>,
    /// The material whose pass was last set.
    pub pass_material: Option<i32>,
    pub wireframe: bool,
    pub srgb_write: bool,
    pub invert_culling: bool,
}

// UnityEngine.TexGenMode (2.6.1 through Unity 5). The immediate GL
// path has one texture stage. GL vertices carry no explicit normals, so
// reflection modes derive a face normal from the submitted primitive.
fn apply_texture_stage(
    gfx: &crate::native::gfx::Gfx,
    primitive: i32,
    vertices: &mut [(Vec3, Vec4, Vec3)],
) {
    let stage = "_MainTex";
    let mode = gfx.global_texgen.get(stage).copied().unwrap_or(0);
    let matrix = gfx.global_texture_matrices.get(stage).and_then(|name| {
        gfx.gl.pass_material.and_then(|id| gfx.materials.get(&id))
            .and_then(|m| m.matrices.get(name)).or_else(|| gfx.global_matrices.get(name))
    });
    if mode == 0 && matrix.is_none() { return; }
    let view = gfx.gl.model_view;
    let mut normal = Vec3::Z;
    for i in 0..vertices.len() {
        if matches!(mode, 1 | 4 | 5) {
            let face = match primitive {
                4 => i / 3 * 3,
                7 => i / 4 * 4,
                5 => i.saturating_sub(2),
                _ => i,
            };
            if let Some(tri) = vertices.get(face..face + 3) {
                let a = view.transform_vector3(tri[1].0 - tri[0].0);
                let b = view.transform_vector3(tri[2].0 - tri[0].0);
                if let Some(n) = a.cross(b).try_normalize() {
                    normal = if primitive == 5 && face % 2 != 0 { -n } else { n };
                }
            }
        }
        let (pos, _, uv) = &mut vertices[i];
        let generated = match mode {
            2 => *pos,
            3 => view.transform_point3(*pos),
            5 => normal,
            1 | 4 => {
                let incident = view.transform_point3(*pos).normalize_or_zero();
                let r = incident - 2. * incident.dot(normal) * normal;
                if mode == 4 { r } else {
                    let denom = 2. * (r + Vec3::Z).length();
                    let coord = if denom > 0. { r.truncate() / denom } else { Vec2::ZERO };
                    (coord + Vec2::splat(0.5)).extend(0.)
                }
            }
            _ => *uv,
        };
        *uv = match matrix {
            Some(matrix) => {
                let q = *matrix * generated.extend(1.);
                if q.w.abs() > f32::EPSILON { q.truncate() / q.w } else { q.truncate() }
            }
            None => generated,
        };
    }
}

#[test]
fn immediate_texture_stage_uses_live_model_view_and_matrix() {
    let mut gfx = crate::native::gfx::Gfx::default();
    let mut v = [(Vec3::X, Vec4::ONE, Vec3::ZERO), (Vec3::Y, Vec4::ONE, Vec3::ZERO),
                 (Vec3::ZERO, Vec4::ONE, Vec3::ZERO)];
    gfx.gl.model_view = Mat4::from_translation(Vec3::new(2., 3., -1.));
    gfx.global_texgen.insert("_MainTex".into(), 2);
    apply_texture_stage(&gfx, 4, &mut v);
    assert_eq!(v[0].2, Vec3::X);
    gfx.global_texgen.insert("_MainTex".into(), 3);
    gfx.global_texture_matrices.insert("_MainTex".into(), "uv".into());
    gfx.global_matrices.insert("uv".into(), Mat4::from_scale(Vec3::splat(2.)));
    apply_texture_stage(&gfx, 4, &mut v);
    assert_eq!(v[0].2, Vec3::new(6., 6., -2.));
    gfx.global_texture_matrices.clear();
    gfx.global_texgen.insert("_MainTex".into(), 5);
    apply_texture_stage(&gfx, 4, &mut v);
    assert_eq!(v[1].2, Vec3::Z);
    gfx.global_texgen.insert("_MainTex".into(), 4);
    apply_texture_stage(&gfx, 4, &mut v);
    assert!(v[1].2.abs_diff_eq(Vec3::new(2., 4., 1.).normalize(), 1e-6));
    gfx.global_texgen.insert("_MainTex".into(), 1);
    apply_texture_stage(&gfx, 4, &mut v);
    assert!(v[1].2.x > 0.5 && v[1].2.y < 1.);
}

impl Default for Gl {
    fn default() -> Self {
        Self {
            stack: Vec::new(),
            model_view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
            viewport: [0.0; 4],
            mode: None,
            color: Vec4::ONE,
            uv: Vec3::ZERO,
            vertices: Vec::new(),
            primitives: Vec::new(),
            texture_env: [Vec4::ZERO; 1],
            app_blend: None,
            explicit_clears: Vec::new(),
            pass_texture: None,
            pass_material: None,
            wireframe: false,
            srgb_write: false,
            invert_culling: false,
        }
    }
}

#[cfg(test)]
fn sample(p: &Pixels, u: f32, v: f32) -> [u8; 4] {
    let x = ((u * p.width as f32).floor() as i64).clamp(0, i64::from(p.width) - 1) as u32;
    // Pixels are top-down; v runs bottom-up.
    let y = (((1.0 - v) * p.height as f32).floor() as i64).clamp(0, i64::from(p.height) - 1) as u32;
    let at = ((y * p.width + x) * 4) as usize;
    [p.rgba[at], p.rgba[at + 1], p.rgba[at + 2], p.rgba[at + 3]]
}

/// Copy `src` into `dst` sampling `uv * scale + offset` per destination texel.
pub(crate) fn blit(e: &Engine, src: Option<i32>, dst: Option<i32>, scale: Vec2, offset: Vec2) -> R<()> {
    let dst = match dst.or(e.gfx()?.active_render_texture) {
        Some(d) => d,
        None => return Ok(()),
    };
    let Some(src_id) = src else { return Ok(()) };
    if src_id == dst && scale == Vec2::ONE && offset == Vec2::ZERO {
        return Ok(());
    }
    // Pin the source before editing the destination, including self-blits
    // and two render targets which still share an identity copy.
    let Some(src) = super::material::pixels(e, src_id)? else { return Ok(()) };
    if !e.gfx()?.textures.contains_key(&dst) {
        if super::rendertexture::is_render_texture(e.world()?.obj(dst)?.class) {
            super::rendertexture::ensure_pixels(e, dst)?;
        } else {
            super::material::pixels(e, dst)?;
        }
    }
    let Some((w,h)) = e.gfx()?.textures.get(&dst).map(|p| (p.width,p.height)) else {
        return Err(crate::native::host("Blit destination unavailable"));
    };
    let identity = (src.width,src.height) == (w,h) && scale == Vec2::ONE && offset == Vec2::ZERO;
    let point = super::props::get_num(e, src_id, "m_TextureSettings.m_FilterMode", 1.)? == 0.;
    let base_only = super::material::mips::count(e, src_id)? == 1;
    let gamma = e.settings()?.quality.color_space != 1;
    let unbiased = super::props::get_num(e, src_id, "m_TextureSettings.m_MipBias", 0.)? <= 0.;
    let rgba = if gamma && ((identity && unbiased)
        || (point && base_only && src.height == h && scale == Vec2::ONE && offset == Vec2::ZERO))
    {
        let mut dest = Pixels { width: w, height: h, rgba: Default::default(), revision: 0 };
        copy_pixels(&src, &mut dest, scale, offset)?;
        dest.rgba
    } else {
        offscreen::resample(e, src_id, dst, w, h, scale, offset)?
    };
    let auto = super::rendertexture::auto_mips(e, dst)?;
    let mut g = e.gfx()?;
    let revision = g.revision();
    let mut result = Pixels {width:w,height:h,rgba,revision};
    // The first draw can be an identity conversion even across distinct
    // format declarations. Never rescan a dynamic target on every draw.
    if !std::sync::Arc::ptr_eq(&src.rgba, &result.rgba)
        && g.textures.get(&dst).is_some_and(|p| p.rgba.len() >= 1 << 20)
        && !g.texture_updates.contains_key(&dst)
    {
        g.share_image(&mut result);
    }
    g.textures.insert(dst, result);
    if auto { g.mip_chains.remove(&dst); }
    g.texture_updated(dst);
    Ok(())
}

fn copy_pixels(src: &Pixels, dest: &mut Pixels, scale: Vec2, offset: Vec2) -> R<()> {
    use std::sync::Arc;
    let (w, h) = (dest.width as usize, dest.height as usize);
    if src.width == dest.width && src.height == dest.height && scale == Vec2::ONE && offset == Vec2::ZERO {
        dest.rgba = src.rgba.clone();
        return Ok(());
    }
    if w == 0 || h == 0 { return Ok(()) }
    let sw = src.width as usize;
    let sh = src.height as usize;
    let (source, _) = src.rgba.as_chunks::<4>();
    if sw == 0 || sh == 0 || sw.checked_mul(sh).is_none_or(|n| n > source.len()) {
        return Err(crate::native::host("invalid blit source extent"));
    }
    let len = w.checked_mul(h).and_then(|n| n.checked_mul(4))
        .ok_or_else(|| crate::native::host("blit size overflow"))?;
    // Preserve the original f32 centre sampling (including flips), but
    // evaluate each axis independently instead of once per texel.
    let mut columns = Vec::new();
    columns.try_reserve_exact(w).map_err(|_| crate::native::host("blit column allocation"))?;
    for x in 0..w {
        let u = (x as f32 + 0.5) / w as f32 * scale.x + offset.x;
        columns.push(((u * sw as f32).floor() as usize).min(sw - 1));
    }
    let direct = sw == w && columns.iter().copied().eq(0..w);
    if dest.rgba.len() != len || Arc::get_mut(&mut dest.rgba).is_none() {
        // The entire target is overwritten. No copy of the old image is needed.
        let mut buf = Vec::new();
        buf.try_reserve_exact(len).map_err(|_| crate::native::host("blit target allocation"))?;
        buf.resize(len, 0);
        dest.rgba = buf.into();
    }
    let (out, _) = Arc::get_mut(&mut dest.rgba).unwrap().as_chunks_mut::<4>();
    let mut last = None;
    for y in 0..h {
        let v = (1.0 - (y as f32 + 0.5) / h as f32) * scale.y + offset.y;
        let sy = (((1.0 - v) * sh as f32).floor() as usize).min(sh - 1);
        if last == Some(sy) {
            out.copy_within((y - 1) * w..y * w, y * w);
            continue;
        }
        last = Some(sy);
        let from = &source[sy * sw..(sy + 1) * sw];
        let row = &mut out[y * w..(y + 1) * w];
        if direct {
            row.copy_from_slice(from);
        } else {
            for (pixel, &x) in row.iter_mut().zip(&columns) {
                *pixel = from[x];
            }
        }
    }
    Ok(())
}

#[test]
fn blit_matches_pixel_centres_and_preserves_shared_sources() {
    let src = Pixels { width: 7, height: 5, rgba: (0..140).collect(), revision: 1 };
    let mut dst = src.clone();
    for (w, h, scale, offset) in [
        (7, 5, Vec2::ONE, Vec2::ZERO),
        (7, 5, -Vec2::ONE, Vec2::ONE),
        (31, 23, Vec2::ONE, Vec2::ZERO),
        (31, 23, Vec2::new(-2., 0.75), Vec2::new(1.2, -0.2)),
        (7, 2, Vec2::ONE, Vec2::ZERO),
        (3, 1, Vec2::ONE, Vec2::ZERO),
    ] {
        dst.width = w;
        dst.height = h;
        copy_pixels(&src, &mut dst, scale, offset).unwrap();
        for y in 0..h {
            for x in 0..w {
                let u = (x as f32 + 0.5) / w as f32 * scale.x + offset.x;
                let v = (1.0 - (y as f32 + 0.5) / h as f32) * scale.y + offset.y;
                let at = ((y * w + x) * 4) as usize;
                assert_eq!(dst.rgba[at..at + 4], sample(&src, u, v));
            }
        }
    }
    assert_eq!(src.rgba.as_ref(), (0..140).collect::<Vec<u8>>());
}

/// Plain Graphics.Blit leaves an explicit destination selected. CopyTexture
/// and material overloads with a separate setRT flag have other contracts.
fn blit_target(e: &Engine, src: Option<i32>, dest: Option<i32>, scale: Vec2, offset: Vec2) -> R<()> {
    if let Some(id) = dest {
        super::rendertexture::bind_target(e, Some(id))?;
    }
    blit(e, src, dest, scale, offset)
}

pub(crate) fn note_shader(e: &Engine, material: Option<i32>) {
    let Some(m) = material else { return };
    let name = e.gfx().ok().and_then(|g| g.materials.get(&m).and_then(|md| md.shader)).and_then(|s| super::material::shader_name(e, s).ok()).unwrap_or_default();
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if let Ok(mut seen) = SEEN.lock()
        && !seen.contains(&name)
    {
        seen.push(name.clone());
        e.warn(format!("Graphics.Blit with shader \"{name}\" copies its source (shader programs are not executed)"));
    }
}

fn id_of(e: &Engine, v: &Value) -> R<Option<i32>> {
    Ok(e.world()?.try_id(v))
}

fn render_buffer_target(vm: &mut Runtime, v: &Value) -> R<Option<i32>> {
    let v = crate::native::math::deref(vm, v)?;
    let Value::Struct(s) = v else { return Ok(None) };
    for (f, value) in s.fields.into_iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == "m_RenderTextureInstanceID" {
            return Ok(Some(super::entity_ids::decode(vm, &value)?).filter(|&id| id != 0));
        }
    }
    Ok(None)
}

fn queue(e: &Engine, vm: &mut Runtime, mesh: &Value, submesh: i32, matrix: Mat4, material: &Value, layer: i32, camera: &Value) -> R<()> {
    let Some(mesh) = id_of(e, mesh)? else { return Ok(()) };
    let _ = vm;
    let (material, camera) = (id_of(e, material)?, id_of(e, camera)?);
    // An index of -1 is the whole mesh.
    let submeshes = if submesh < 0 { 0..super::mesh::mesh(e, mesh)?.submeshes.len().max(1) as i32 } else { submesh..submesh + 1 };
    let queued = &mut e.gfx()?.draw_queue;
    queued.extend(submeshes.map(|submesh| DrawCall { shadow_prototype: None, instance: None, mesh, submesh, matrix, material, layer, camera }));
    Ok(())
}

/// Draw a mesh for every camera of this frame.
pub(super) fn queue_mesh(e: &Engine, vm: &mut Runtime, mesh: &Value, submesh: i32, matrix: Mat4, material: &Value) -> R<()> {
    queue(e, vm, mesh, submesh, matrix, material, 0, &Value::Null)
}

/// Draw with the material whose pass was last set.
pub(super) fn queue_now(e: &Engine, mesh: &Value, submesh: i32, matrix: Mat4) -> R<()> {
    let Some(mesh) = id_of(e, mesh)? else { return Ok(()) };
    let submeshes = if submesh < 0 { 0..super::mesh::mesh(e, mesh)?.submeshes.len().max(1) as i32 } else { submesh..submesh + 1 };
    let mut g = e.gfx()?;
    let material = g.gl.pass_material;
    g.draw_queue.extend(submeshes.map(|submesh| DrawCall { shadow_prototype: None, instance: None, mesh, submesh, matrix, material, layer: 0, camera: None }));
    Ok(())
}

pub(super) fn gpu_projection(p: Mat4, into_texture: bool) -> Mat4 {
    let projection = crate::native::render::static_world::programs::d3d_projection(p);
    if into_texture {
        Mat4::from_scale(Vec3::new(1., -1., 1.)) * projection
    } else {
        projection
    }
}

#[test]
fn gpu_projection_tracks_reversed_z_and_target_y() {
    let p = Mat4::perspective_rh_gl(1.0, 1.5, 0.1, 100.);
    let a = gpu_projection(p, false);
    let b = gpu_projection(p, true);
    let n = Vec3::new(0., 0.03, -0.1);
    assert!((a.project_point3(n).z - 1.).abs() < 1e-5);
    assert!(b.project_point3(Vec3::NEG_Z * 100.).z.abs() < 1e-5);
    assert_eq!(a.project_point3(n).y, -b.project_point3(n).y);
}

fn historical_draws(vm: &mut Runtime, e: &Shared) {
    use super::extras::get_field;
    const G: &str = "UnityEngine.Graphics";
    let pose = |e: &Engine, vm: &mut Runtime, p: &Value, q: &Value| -> R<Mat4> {
        Ok(Mat4::from_rotation_translation(e.layouts.quat(vm, q)?, e.layouts.vec3(vm, p)?))
    };
    if super::generated_wrappers::release(&e.unity_version) > 5 {
        return;
    }
    for (name, matrix) in [("Internal_DrawMeshTR", false), ("Internal_DrawMeshMatrix", true)] {
        for arity in [3, 5] {
            on(vm, e, G, &[name], arity, true, move |e, vm, a| {
                let args = crate::native::math::deref(vm, &a[0])?;
                let transform = if matrix {
                    let m = get_field(vm, &args, "matrix")?;
                    e.layouts.mat4(vm, &m)?
                } else {
                    let (p, q) = (get_field(vm, &args, "position")?, get_field(vm, &args, "rotation")?);
                    pose(e, vm, &p, &q)?
                };
                let (mesh, material, camera) = if arity == 5 {
                    (a[3].clone(), a[2].clone(), a[4].clone())
                } else {
                    (get_field(vm, &args, "mesh")?, get_field(vm, &args, "material")?, get_field(vm, &args, "camera")?)
                };
                let submesh = get_field(vm, &args, "submeshIndex")?.as_i32()?;
                let layer = get_field(vm, &args, "layer")?.as_i32()?;
                queue(e, vm, &mesh, submesh, transform, &material, layer, &camera)?;
                Ok(None)
            });
        }
    }
    // 2.1–2.6 pass every operand by value.
    on(vm, e, G, &["Internal_DrawMeshTR"], 10, true, move |e, vm, a| {
        let m = pose(e, vm, &a[1], &a[2])?;
        queue(e, vm, &a[0], a[6].as_i32()?, m, &a[3], a[4].as_i32()?, &a[5])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMeshMatrix"], 9, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[1])?;
        queue(e, vm, &a[0], a[5].as_i32()?, m, &a[2], a[3].as_i32()?, &a[4])?;
        Ok(None)
    });
    // 2.0 names the same calls by overload, with the material index last;
    // 1.x draws every submesh with the current pass or a given material.
    on(vm, e, G, &["Internal_DrawMesh1"], 4, true, move |e, vm, a| {
        let m = pose(e, vm, &a[1], &a[2])?;
        queue_now(e, &a[0], a[3].as_i32()?, m)?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMesh2"], 3, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[1])?;
        queue_now(e, &a[0], a[2].as_i32()?, m)?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMesh2Custom"], 3, true, move |e, vm, a| {
        let m = pose(e, vm, &a[1], &a[2])?;
        queue_now(e, &a[0], -1, m)?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMeshCustom"], 4, true, move |e, vm, a| {
        let m = pose(e, vm, &a[2], &a[3])?;
        queue(e, vm, &a[0], -1, m, &a[1], 0, &Value::Null)?;
        Ok(None)
    });
    // Whole-target selection by texture, then by render buffer.
    for arity in [1, 3] {
        on(vm, e, G, &["Internal_SetRT"], arity, true, |e, _, a| {
            super::rendertexture::bind_target(e, id_of(e, &a[0])?)?;
            Ok(None)
        });
    }
    for (name, arity) in [("Internal_SetRTBuffer", 2), ("Internal_SetRTSimple", 4), ("Internal_SetRTFullSetup", 8)] {
        on(vm, e, G, &[name], arity, true, |e, vm, a| {
            let target = render_buffer_target(vm, &a[0])?;
            super::rendertexture::bind_target(e, target)?;
            Ok(None)
        });
    }
    for (name, arity) in [("Internal_SetRTBuffers", 2), ("Internal_SetMRTSimple", 4), ("Internal_SetMRTFullSetup", 8)] {
        on(vm, e, G, &[name], arity, true, |e, vm, a| {
            let first = vm.array_values(&a[0])?.first().cloned();
            let target = first.map(|b| render_buffer_target(vm, &b)).transpose()?.flatten();
            super::rendertexture::bind_target(e, target)?;
            Ok(None)
        });
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    vertex_lights_56::install(vm, e);
    const G: &str = "UnityEngine.Graphics";
    on(vm, e, G, &["Blit", "Blit2"], 2, true, |e, _, a| {
        blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, G, &["Blit3"], 4, true, |e, _, a| {
        blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    for (names, arity) in [(&["Blit4_Injected", "INTERNAL_CALL_Blit"][..], 4usize), (&["Blit5_Injected"], 6)] {
        on(vm, e, G, names, arity, true, |e, vm, a| {
            let (s, o) = (e.layouts.vec2(vm, &a[2])?, e.layouts.vec2(vm, &a[3])?);
            blit_target(e, id_of(e, &a[0])?, id_of(e, &a[1])?, s, o)?;
            Ok(None)
        });
    }
    // 2017 passes an explicit UV scale and offset by reference, even
    // for the ordinary Blit(Texture, RenderTexture, Material) overload.
    for (names, arity) in [
        (&["Internal_BlitMaterial", "Internal_BlitMaterial5"][..], 5usize),
        (&["Internal_BlitMaterial6"][..], 6),
        (&["INTERNAL_CALL_Internal_BlitMaterial"][..], 7),
    ] {
        on(vm, e, G, names, arity, true, move |e, vm, a| {
            let m = id_of(e, &a[2])?;
            let dst = id_of(e, &a[1])?;
            let src = id_of(e, &a[0])?;
            let pass = a[3].as_i32()?;
            let (scale, offset) = if arity == 7 {
                (e.layouts.vec2(vm, &a[5])?, e.layouts.vec2(vm, &a[6])?)
            } else {
                (Vec2::ONE, Vec2::ZERO)
            };
            if scale != Vec2::ONE || offset != Vec2::ZERO
                || (!weather::try_blit(e, vm, src, m, dst, pass)?
                    && !offscreen::composite::try_blit(e, vm, src, m, dst, pass)?)
            {
                note_shader(e, m);
                blit(e, src, dst, scale, offset)?;
            }
            if bool_arg(&a[4])? {
                e.gfx()?.active_render_texture = dst;
            }
            Ok(None)
        });
    }
    on(vm, e, G, &["Internal_BlitMultiTap"], 4, true, |e, _, a| {
        note_shader(e, id_of(e, &a[2])?);
        blit(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(None)
    });
    copy::install(vm, e);
    on(vm, e, G, &["ConvertTexture_Full"], 2, true, |e, _, a| {
        blit(e, id_of(e, &a[0])?, id_of(e, &a[1])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, G, &["ConvertTexture_Slice"], 4, true, |e, _, a| {
        blit(e, id_of(e, &a[0])?, id_of(e, &a[2])?, Vec2::ONE, Vec2::ZERO)?;
        Ok(Some(Value::I32(1)))
    });
    on(vm, e, G, &["Internal_SetNullRT"], 0, true, |e, _, _| {
        e.gfx()?.set_active_render_texture(None);
        Ok(None)
    });
    on(vm, e, G, &["Internal_SetRTSimple", "Internal_SetRTSimple_Injected"], 5, true, |e, vm, a| {
        let rt = render_buffer_target(vm, &a[0])?;
        super::rendertexture::bind_target(e, rt)?;
        Ok(None)
    });
    for (names, arity) in [(&["Internal_SetMRTSimple", "Internal_SetMRTSimple_Injected"][..], 5usize), (&["Internal_SetMRTFullSetup", "Internal_SetMRTFullSetup_Injected"], 9)] {
        on(vm, e, G, names, arity, true, |e, vm, a| {
            let first = vm.array_values(&a[0]).ok().and_then(|v| v.first().cloned());
            let rt = match first {
                Some(b) => render_buffer_target(vm, &b)?,
                None => None,
            };
            super::rendertexture::bind_target(e, rt)?;
            Ok(None)
        });
    }
    for (names, depth) in [(&["GetActiveColorBuffer_Injected", "GetActiveColorBuffer"][..], false), (&["GetActiveDepthBuffer_Injected", "GetActiveDepthBuffer"], true)] {
        on(vm, e, G, names, 1, true, move |e, vm, a| {
            let rt = e.gfx()?.active_render_texture.unwrap_or(0);
            let ty = e.managed_type(vm, "UnityEngine.RenderBuffer")?;
            let mut s = match vm.default_value(&ty)? {
                Value::Struct(s) => *s,
                _ => return Ok(None),
            };
            for f in vm.instance_fields(&ty)? {
                match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                    "m_RenderTextureInstanceID" => {
                        s.fields.insert(f, Value::I32(rt));
                    }
                    "m_BufferPtr" => {
                        s.fields.insert(f, Value::NativeInt((rt as isize) << 1 | isize::from(depth)));
                    }
                    _ => {}
                }
            }
            super::entity_ids::fit(vm, &mut s)?;
            put(vm, &a[0], Value::Struct(Box::new(s)))?;
            Ok(None)
        });
    }
    on(vm, e, G, &["Internal_SetRandomWriteTargetRT"], 2, true, |_, _, _| Ok(None));
    on_defaulted(vm, e, G, &["Internal_SetRandomWriteTargetBuffer"], 3, true, &[0], |_, _, _| Ok(None));
    on(vm, e, G, &["ClearRandomWriteTargets"], 0, true, |_, _, _| Ok(None));
    on(vm, e, G, &["Internal_GetMaxDrawMeshInstanceCount"], 0, true, |_, _, _| Ok(Some(Value::I32(1023))));
    on(vm, e, G, &["GetActiveColorGamut", "get_activeColorGamut"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, G, &["GetPreserveFramebufferAlpha"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    // Mesh draws for the presentation of this frame.
    on(vm, e, G, &["Internal_DrawMesh_Injected"], 12, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[2])?;
        queue(e, vm, &a[0], a[1].as_i32()?, m, &a[3], a[4].as_i32()?, &a[5])?;
        Ok(None)
    });
    // 5.6 moved the subset index in front of the transform.
    let subset_last = super::generated_wrappers::release(&e.unity_version) <= 5 && !e.unity_version.starts_with("5.6.");
    on(vm, e, G, &["Internal_DrawMeshNow1_Injected", "INTERNAL_CALL_Internal_DrawMeshNow1"], 4, true, move |e, vm, a| {
        let [subset, position, rotation] = if subset_last { [3, 1, 2] } else { [1, 2, 3] };
        let p = e.layouts.vec3(vm, &a[position])?;
        let q = e.layouts.quat(vm, &a[rotation])?;
        queue_now(e, &a[0], a[subset].as_i32()?, Mat4::from_rotation_translation(q, p))?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_DrawMeshNow2_Injected", "INTERNAL_CALL_Internal_DrawMeshNow2"], 3, true, move |e, vm, a| {
        let [subset, matrix] = if subset_last { [2, 1] } else { [1, 2] };
        let m = e.layouts.mat4(vm, &a[matrix])?;
        queue_now(e, &a[0], a[subset].as_i32()?, m)?;
        Ok(None)
    });
    // Through 5.5 the mesh index followed the pose, and queued draws passed
    // an argument struct, whose object members moved out of it in 4.1.
    historical_draws(vm, e);
    if e.unity_version.starts_with("5.") {
        instances5::install(vm,e);
    } else {
    for arity in [10usize, 12] {
        on(vm, e, G, &["Internal_DrawMeshInstanced"], arity, true, |e, vm, a| {
            let count = a[4].as_i32()?.max(0) as usize;
            let matrices = vm.array_values(&a[3])?;
            for m in matrices.iter().take(count) {
                let m = e.layouts.mat4(vm, m)?;
                queue(e, vm, &a[0], a[1].as_i32()?, m, &a[2], 0, &Value::Null)?;
            }
            Ok(None)
        });
    }
    }
    for (names, arity) in [
        (&["Internal_DrawMeshInstancedIndirect_Injected"][..], 13usize),
        (&["INTERNAL_CALL_Internal_DrawMeshInstancedIndirect"], 11),
        (&["Internal_DrawMeshInstancedProcedural_Injected"], 12),
        (&["Internal_DrawProcedural", "Internal_DrawProceduralIndirect", "DrawProcedural", "DrawProceduralIndirect", "Internal_DrawProceduralNow", "Internal_DrawProceduralIndirectNow"], 3),
        (&["Internal_DrawProceduralIndexedNow", "Internal_DrawProceduralIndexedIndirectNow"], 4),
        (&["Internal_DrawProcedural_Injected", "Internal_DrawProceduralIndirect_Injected"], 10),
        (&["Internal_DrawProceduralIndexed_Injected", "Internal_DrawProceduralIndexedIndirect_Injected"], 11),
    ] {
        render_params::shader_geometry(vm, e, names, arity);
    }
    render_params::install(vm, e);
    on(vm, e, G, &["Internal_DrawMeshMatrix"], 5, true, |e, vm, a| {
        let args = crate::native::math::deref(vm, &a[0])?;
        let Value::Struct(s) = args else { return Ok(None) };
        let mut matrix = Mat4::IDENTITY;
        let mut submesh = 0;
        let mut layer = 0;
        for (f, v) in s.fields.into_iter() {
            match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "matrix" => matrix = e.layouts.mat4(vm, &v)?,
                "submeshIndex" => submesh = v.as_i32()?,
                "layer" => layer = v.as_i32()?,
                _ => {}
            }
        }
        queue(e, vm, &a[3], submesh, matrix, &a[2], layer, &a[4])?;
        Ok(None)
    });

    const GL: &str = "UnityEngine.GL";
    let gl = |e: &Engine, f: &mut dyn FnMut(&mut Gl)| -> R<()> {
        f(&mut e.gfx()?.gl);
        Ok(())
    };
    on(vm, e, GL, &["PushMatrix"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            let top = (g.model_view, g.projection);
            g.stack.push(top);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["PopMatrix"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            if let Some((mv, p)) = g.stack.pop() {
                g.model_view = mv;
                g.projection = p;
            }
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadIdentity"], 0, true, move |e, _, _| {
        gl(e, &mut |g| g.model_view = Mat4::IDENTITY)?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadOrtho"], 0, true, move |e, _, _| {
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(0.0, 1.0, 0.0, 1.0, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadPixelMatrix"], 0, true, move |e, _, _| {
        let s = super::core::screen_size(e);
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(0.0, s.x, 0.0, s.y, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["GLLoadPixelMatrixScript"], 4, true, move |e, _, a| {
        let (l, r, b, t) = (f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
        gl(e, &mut |g| {
            g.model_view = Mat4::IDENTITY;
            g.projection = Mat4::orthographic_rh_gl(l, r, b, t, -1.0, 100.0);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["MultMatrix_Injected", "INTERNAL_CALL_MultMatrix"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.model_view *= m)?;
        Ok(None)
    });
    on(vm, e, GL, &["SetViewMatrix_Injected", "INTERNAL_CALL_SetViewMatrix", "INTERNAL_set_modelview", "Internal_LoadMatrixCustom"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.model_view = m)?;
        Ok(None)
    });
    on(vm, e, GL, &["LoadProjectionMatrix_Injected", "INTERNAL_CALL_LoadProjectionMatrix"], 1, true, move |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gl(e, &mut |g| g.projection = m)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetWorldViewMatrix_Injected", "INTERNAL_CALL_GetWorldViewMatrix", "INTERNAL_get_modelview"], 1, true, |e, vm, a| {
        let m = e.gfx()?.gl.model_view;
        e.layouts.put_mat4(vm, &a[0], m)?;
        Ok(None)
    });
    on(vm, e, GL, &["GetGPUProjectionMatrix_Injected", "INTERNAL_CALL_GetGPUProjectionMatrix"], 3, true, |e, vm, a| {
        // Match SystemInfo.usesReversedZBuffer and the vertex constant path.
        let p = e.layouts.mat4(vm, &a[0])?;
        let flip = bool_arg(&a[1])?;
        e.layouts.put_mat4(vm,&a[2],gpu_projection(p,flip))?;
        Ok(None)
    });
    on(vm, e, GL, &["Viewport_Injected", "INTERNAL_CALL_Viewport"], 1, true, move |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        gl(e, &mut |g| g.viewport = r)?;
        Ok(None)
    });
    on(vm, e, GL, &["Begin"], 1, true, move |e, _, a| {
        let mode = a[0].as_i32()?;
        gl(e, &mut |g| {
            g.mode = Some(mode);
            g.vertices.clear();
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["End"], 0, true, move |e, _, _| {
        let mut gfx = e.gfx()?;
        if let Some(mode) = gfx.gl.mode.take() {
            let mut verts = std::mem::take(&mut gfx.gl.vertices);
            apply_texture_stage(&gfx, mode, &mut verts);
            let g = &mut gfx.gl;
            let mvp = g.projection * g.model_view;
            g.primitives.push((mode, mvp, verts, g.pass_texture, g.app_blend));
        }
        Ok(None)
    });
    on(vm, e, GL, &["Vertex3"], 3, true, move |e, _, a| {
        let p = Vec3::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?);
        gl(e, &mut |g| {
            let v = (p, g.color, g.uv);
            g.vertices.push(v);
        })?;
        Ok(None)
    });
    on(vm, e, GL, &["TexCoord3"], 3, true, move |e, _, a| {
        let uv = Vec3::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?);
        gl(e, &mut |g| g.uv = uv)?;
        Ok(None)
    });
    on(vm, e, GL, &["MultiTexCoord3"], 4, true, move |e, _, a| {
        if a[0].as_i32()? == 0 {
            let uv = Vec3::new(f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
            gl(e, &mut |g| g.uv = uv)?;
        }
        Ok(None)
    });
    on(vm, e, GL, &["ImmediateColor"], 4, true, move |e, _, a| {
        let c = Vec4::new(f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
        gl(e, &mut |g| g.color = c)?;
        Ok(None)
    });
    on(vm, e, GL, &["GLClear_Injected", "INTERNAL_CALL_GLClear"], 4, true, |e, vm, a| {
        if !bool_arg(&a[1])? {
            return Ok(None);
        }
        let c = e.layouts.color(vm, &a[2])?;
        let Some(rt) = e.gfx()?.active_render_texture else { return Ok(None) };
        super::rendertexture::clear_color(e, rt, c)?;
        Ok(None)
    });
    on(vm, e, GL, &["ClearWithSkybox"], 2, true, |_, _, _| Ok(None));
    for (name, field) in [("get_wireframe", 0u8), ("get_sRGBWrite", 1), ("get_invertCulling", 2)] {
        on(vm, e, GL, &[name], 0, true, move |e, _, _| {
            let g = &e.gfx()?.gl;
            Ok(Some(Value::I32(i32::from(match field {
                0 => g.wireframe,
                1 => g.srgb_write,
                _ => g.invert_culling,
            }))))
        });
    }
    for (name, field) in [("set_wireframe", 0u8), ("set_sRGBWrite", 1), ("set_invertCulling", 2), ("SetRevertBackfacing", 2)] {
        on(vm, e, GL, &[name], 1, true, move |e, _, a| {
            let v = bool_arg(&a[0])?;
            gl(e, &mut |g| match field {
                0 => g.wireframe = v,
                1 => g.srgb_write = v,
                _ => g.invert_culling = v,
            })?;
            Ok(None)
        });
    }
    on(vm, e, GL, &["Flush", "RenderTargetBarrier", "InvalidateState"], 0, true, |_, _, _| Ok(None));
    on(vm, e, GL, &["IssuePluginEvent"], 1, true, |_, _, _| Ok(None));
    on(vm, e, GL, &["IssuePluginEventInternal", "GLIssuePluginEvent"], 2, true, |e, vm, a| {
        use crysirror_dotnet::clr::metadata::TypeSig;
        let handle = a[0].as_native_int()?;
        let event = a[1].as_i32()?;
        let delegate = vm.game_callback_for_signature(handle, &[TypeSig::I4], TypeSig::Void)?;
        let root = vm.root(delegate)?;
        let mut gfx = e.gfx()?;
        gfx.plugin_events.try_reserve(1).map_err(|_| crate::native::host("render event allocation"))?;
        gfx.plugin_events.push((root, event));
        Ok(None)
    });
    let _ = Quat::IDENTITY;
}
