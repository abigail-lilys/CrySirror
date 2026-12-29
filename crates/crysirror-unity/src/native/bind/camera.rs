// SPDX-License-Identifier: MPL-2.0
//! Camera: serialized settings, view/projection matrices and the screen,
//! viewport and world conversions.
use super::{
    on,
    props::{self, P, table},
};
use crate::native::{
    Engine, R, Shared, host,
    bind::core::screen_size,
    math::f32_arg,
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec2, Vec3, Vec4};

pub(crate) mod pass;
pub(crate) mod sorting_2017;
pub(super) mod culling_2017;
mod legacy3_coordinates;
mod legacy_pick_55;
pub(super) use legacy_pick_55::pick as legacy_pick;
pub(crate) const CLASS_CAMERA: i32 = 20;
const C: &str = "UnityEngine.Camera";

mod modern_frustum;
mod modern_lens;
mod modern_matrices;
mod modern_oblique;
mod modern_registry;
mod modern_space;
mod modern_surface;

type Convert = fn(&View, Vec3) -> Vec3;
struct Conversion {
    injected: &'static str,
    legacy: &'static str,
    eye: bool,
    convert: Convert,
}

const CONVERSIONS: [Conversion; 6] = [
    Conversion {
        injected: "WorldToScreenPoint_Injected",
        legacy: "INTERNAL_CALL_WorldToScreenPoint",
        eye: true,
        convert: |v, p| v.world_to_screen(p),
    },
    Conversion {
        injected: "ScreenToWorldPoint_Injected",
        legacy: "INTERNAL_CALL_ScreenToWorldPoint",
        eye: true,
        convert: |v, p| v.screen_to_world(p),
    },
    Conversion {
        injected: "WorldToViewportPoint_Injected",
        legacy: "INTERNAL_CALL_WorldToViewportPoint",
        eye: true,
        convert: |v, p| {
            let s = v.world_to_screen(p);
            Vec3::new((s.x - v.pixel[0]) / v.pixel[2], (s.y - v.pixel[1]) / v.pixel[3], s.z)
        },
    },
    Conversion {
        injected: "ViewportToWorldPoint_Injected",
        legacy: "INTERNAL_CALL_ViewportToWorldPoint",
        eye: true,
        convert: |v, p| v.screen_to_world(Vec3::new(v.pixel[0] + p.x * v.pixel[2], v.pixel[1] + p.y * v.pixel[3], p.z)),
    },
    Conversion {
        injected: "ScreenToViewportPoint_Injected",
        legacy: "INTERNAL_CALL_ScreenToViewportPoint",
        eye: false,
        convert: |v, p| Vec3::new((p.x - v.pixel[0]) / v.pixel[2], (p.y - v.pixel[1]) / v.pixel[3], p.z),
    },
    Conversion {
        injected: "ViewportToScreenPoint_Injected",
        legacy: "INTERNAL_CALL_ViewportToScreenPoint",
        eye: false,
        convert: |v, p| Vec3::new(v.pixel[0] + p.x * v.pixel[2], v.pixel[1] + p.y * v.pixel[3], p.z),
    },
];

fn ray_from_screen(e: &Engine, vm: &mut Runtime, id: i32, v: &View, mut s: Vec2, out: &Value, viewport: bool) -> R<Option<Value>> {
    if viewport {
        s = Vec2::new(v.pixel[0] + s.x * v.pixel[2], v.pixel[1] + s.y * v.pixel[3]);
    }
    let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
    let origin = v.screen_to_world(Vec3::new(s.x, s.y, near));
    let far = v.screen_to_world(Vec3::new(s.x, s.y, near + 1.0));
    let dir = (far - origin).normalize_or_zero();
    let o = e.layouts.new_vec3(vm, origin)?;
    let d = e.layouts.new_vec3(vm, dir)?;
    let layout = e.layouts.get(vm, "UnityEngine.Ray")?;
    let mut r = crysirror_dotnet::clr::value::StructValue::new(layout.ty.clone());
    for (f, val) in layout.fields.iter().zip([o, d]) {
        r.fields.insert(f.clone(), val);
    }
    crate::native::math::put(vm, out, Value::Struct(Box::new(r)))?;
    Ok(None)
}

pub(super) fn main_id(e: &Engine) -> R<Option<i32>> {
    let all = cameras(e)?;
    let w = e.world()?;
    Ok(all.into_iter().find(|&c| {
        w.owner(c).ok().and_then(|g| w.go(g).ok()).is_some_and(|g| g.tag == "MainCamera")
    }))
}

/// Cameras that render: enabled, on an active GameObject, in a scene.
pub(crate) fn cameras(e: &Engine) -> R<Vec<i32>> {
    let w = e.world()?;
    let mut out: Vec<(f32, i32)> = Vec::new();
    for &id in w.component_ids(CLASS_CAMERA) {
        let Some(o) = w.objects.get(&id) else { continue };
        let Kind::Component(c) = &o.kind else { continue };
        if !c.enabled || !w.active_in_hierarchy(c.go) || w.go(c.go).is_ok_and(|g| g.scene == crate::native::loader::ASSET_SCENE) {
            continue;
        }
        let depth = props::floats(props::field(&c.fields, "m_Depth"), 1).map_or_else(
            || match c.fields.get("m_Depth") {
                Some(crate::managed::Value::Float(f)) => *f as f32,
                _ => 0.0,
            },
            |v| v[0],
        );
        out.push((depth, id));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out.into_iter().map(|(_, id)| id).collect())
}

pub(crate) struct View {
    pub world_to_camera: Mat4,
    pub projection: Mat4,
    /// Pixel rect x, y, width, height (origin bottom-left).
    pub pixel: [f32; 4],
}

/// Render to the camera's own target. Preserve the previous color when its
/// clear flags request depth only or no clear.
pub(crate) fn render_target(e: &Engine, vm: &mut Runtime, camera: i32) -> R<()> {
    let Some(target) = props::object_id(e, vm, camera, "m_TargetTexture")? else {
        return Ok(());
    };
    let pass = pass::Pass::begin(e, vm, camera, Some(target))?;
    let flags = clear_target(e, vm, camera, target)?;
    super::graphics::render_meshes_to_target(e, vm, camera, target, flags)?;
    pass.finish(vm)?;
    if super::rendertexture::auto_mips(e, target)? {
        super::rendertexture::generate_mips(e, target)?;
    }
    Ok(())
}

fn clear_target(e: &Engine, vm: &mut Runtime, camera: i32, target: i32) -> R<i32> {
    let flags = props::get_num(e, camera, "m_ClearFlags", 1.)? as i32;
    if matches!(flags, 1 | 2) {
        let c = props::get_floats(e, camera, "m_BackGroundColor", &[0.19, 0.3, 0.47, 0.])?;
        super::rendertexture::clear_color(e, target, [c[0], c[1], c[2], c[3]])?;
    }
    if flags == 1
        && let Err(err) = crate::native::render::static_world::programs::sky::ambient::background(
            e, vm, camera, target,
        )
    {
        e.warn(format!(
            "Camera.Render retained clear color for unsupported sky: {err:#}"
        ));
    }
    if matches!(flags, 1..=3) {
        let mut graphics=e.gfx()?;
        graphics.offscreen_depth.remove(&target);
        graphics.offscreen_stencil.remove(&target);
    }
    Ok(flags)
}

pub(super) fn do_clear(e: &Engine, vm: &mut Runtime, camera: i32) -> R<()> {
    let active = e.gfx()?.active_render_texture;
    if let Some(target) = props::object_id(e, vm, camera, "m_TargetTexture")?.or(active) {
        clear_target(e, vm, camera, target)?;
    } else {
        e.gfx()?.gl.explicit_clears.push(camera);
    }
    Ok(())
}

pub(crate) fn view(e: &Engine, id: i32) -> R<View> {
    let (target, exact_surface) = {
        let gfx = e.gfx()?;
        let active = gfx.active_render_texture
            .filter(|_| gfx.cameras.current == Some(id))
            .and_then(|t| gfx.textures.get(&t))
            .map(|p| (p.width, p.height));
        (active, gfx.cameras.exact_surface_geometry)
    };
    if exact_surface {
        let extent = match target {
            Some((w, h)) => Vec2::new(w as f32, h as f32),
            None => modern_surface::target_extent(e, id)?,
        };
        return modern_surface::view_on_extent(e, id, extent);
    }
    if let Some((w, h)) = target {
        return view_in(e, id, [0., 0., w as f32, h as f32]);
    }
    // A script can query projection/aspect after assigning targetTexture,
    // before the camera has ever rendered into it.
    let reference = props::with_fields(e, id, |f, _| f.pptr("m_TargetTexture"))?;
    if let Some(ptr) = reference.filter(|p| p.file_id == props::INSTANCE_FILE)
        && let Ok(rt) = i32::try_from(ptr.path_id)
        && let Ok((width, height)) =
            props::with_fields(e, rt, |f, _| (f.int("m_Width"), f.int("m_Height")))
        && let (Some(w), Some(h)) = (width, height)
        && w > 0
        && h > 0
    {
        return view_in(e, id, [0., 0., w as f32, h as f32]);
    }
    let screen = screen_size(e);
    let rect = props::get_floats(e, id, "m_NormalizedViewPortRect", &[0.0, 0.0, 1.0, 1.0])?;
    let pixel = [
        rect[0] * screen.x,
        rect[1] * screen.y,
        rect[2] * screen.x,
        rect[3] * screen.y,
    ];
    view_in(e, id, pixel)
}

pub(super) fn view_in(e: &Engine, id: i32, pixel: [f32; 4]) -> R<View> {
    view_with_aspect(e, id, pixel, pixel[2] / pixel[3].max(1.0), false)
}

/// An offscreen pass still owns the entire texture; its projection takes the
/// same calibrated aspect as the managed Camera and culling consumer.
pub(super) fn view_on_render_texture(e: &Engine, id: i32, extent: [u32; 2]) -> R<View> {
    let extent = Vec2::new(extent[0] as f32, extent[1] as f32);
    if e.gfx()?.cameras.exact_surface_geometry {
        modern_surface::view_on_extent(e, id, extent)
    } else {
        view_in(e, id, [0.0, 0.0, extent.x, extent.y])
    }
}

fn view_with_aspect(e: &Engine, id: i32, pixel: [f32; 4], automatic_aspect: f32, exact_lens: bool) -> R<View> {
    let (f, _) = props::component_fields(e, id)?;
    let custom = |name: &str| props::floats(props::field(&f, name), 16).map(|c| Mat4::from_cols_slice(&c[..16]));
    let go = e.world()?.owner(id)?;
    let world_to_camera = match custom("crysirror.worldToCamera") {
        Some(m) => m,
        None => {
            let w = e.world()?;
            let tr = w.transform_of(go)?;
            let pos = w.world_position(tr)?;
            let rot = w.world_rotation(tr)?;
            Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0)) * Mat4::from_rotation_translation(rot, pos).inverse()
        }
    };
    let projection = match custom("crysirror.projection") {
        Some(m) => m,
        None => {
            let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
            let far = props::get_num(e, id, "far clip plane", 1000.0)? as f32;
            let aspect = props::get_num(e, id, "crysirror.aspect", f64::from(automatic_aspect))? as f32;
            if exact_lens && modern_lens::is_physical(&f) {
                modern_lens::projection(&f, aspect, near, far)
            } else if props::get_num(e, id, "orthographic", 0.0)? != 0.0 {
                let size = props::get_num(e, id, "orthographic size", 5.0)? as f32;
                Mat4::orthographic_rh_gl(-size * aspect, size * aspect, -size, size, near, far)
            } else {
                let fov = props::get_num(e, id, "field of view", 60.0)? as f32;
                Mat4::perspective_rh_gl(fov.to_radians(), aspect, near, far)
            }
        }
    };
    Ok(View { world_to_camera, projection, pixel })
}

impl View {
    pub fn world_to_screen(&self, p: Vec3) -> Vec3 {
        let clip = self.projection * self.world_to_camera * p.extend(1.0);
        let w = if clip.w.abs() < 1e-12 { 1e-12 } else { clip.w };
        let ndc = clip.truncate() / w;
        let depth = -(self.world_to_camera * p.extend(1.0)).z;
        Vec3::new(self.pixel[0] + (ndc.x + 1.0) * 0.5 * self.pixel[2], self.pixel[1] + (ndc.y + 1.0) * 0.5 * self.pixel[3], depth)
    }
    pub fn screen_to_world(&self, s: Vec3) -> Vec3 {
        let ndc_x = (s.x - self.pixel[0]) / self.pixel[2] * 2.0 - 1.0;
        let ndc_y = (s.y - self.pixel[1]) / self.pixel[3] * 2.0 - 1.0;
        // A camera-space point at distance z along the view direction.
        let inv = self.projection.inverse();
        let near = inv * Vec4::new(ndc_x, ndc_y, -1.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
        let dir = far - near;
        let t = if dir.z.abs() < 1e-12 { 0.0 } else { (-s.z - near.z) / dir.z };
        let cam = near + dir * t;
        self.world_to_camera.inverse().transform_point3(cam)
    }
}

#[path = "camera/remaining.rs"]
mod remaining;
pub(super) mod cubemap;

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    // Camera::GetHDRWarnings, 5.5.6f1 Win64 58d20: quality sample count
    // first, then actual rendering path. No test of the HDR request bit.
    if matches!(e.unity_version.as_str(), "5.2.5f1"|"5.3.8f2"|"5.4.6f3"|"5.5.6f1") {
        on(vm, e, C, &["GetHDRWarnings"], 0, false, |e,vm,a| {
            let id = e.world()?.id(&a[0])?;
            let path = props::get_num(e, id, "m_RenderingPath", -1.)? as i32;
            let aa = {
                let settings = e.settings()?;
                let active = &settings.quality.active;
                let key = super::auto::path_for(super::quality::OWNER, "antiAliasing", active);
                active.int(&key).unwrap_or_default()
            };
            let mut warnings = Vec::new();
            if aa > 0 && matches!(path, -1 | 1) {
                warnings.push(Value::Object(vm.string(concat!(
                    "HDR and MultisampleAntiAliasing (in Forward Rendering Path) is not supported. ",
                    "This camera will render without HDR buffers. Disable Antialiasing in the Quality settings if you want to use HDR."
                ))?));
            }
            let ty = vm.builtin("System.String");
            Ok(Some(Value::Object(vm.new_array(ty,warnings)?)))
        });
    }
    legacy_pick_55::install(vm, e);
    sorting_2017::install(vm, e);
    culling_2017::install(vm, e);
    legacy3_coordinates::install(vm, e);
    table(vm, e, C, &[
        ("fieldOfView", "field of view", P::Float(60.0)),
        ("nearClipPlane", "near clip plane", P::Float(0.3)),
        ("farClipPlane", "far clip plane", P::Float(1000.0)),
        ("depth", "m_Depth", P::Float(0.0)),
        ("orthographic", "orthographic", P::Bool(false)),
        ("orthographicSize", "orthographic size", P::Float(5.0)),
        ("cullingMask", "m_CullingMask", P::Mask(-1)),
        ("clearFlags", "m_ClearFlags", P::Int(1)),
        ("backgroundColor", "m_BackGroundColor", P::Color([0.19, 0.3, 0.47, 0.0])),
        ("rect", "m_NormalizedViewPortRect", P::Rect([0.0, 0.0, 1.0, 1.0])),
        ("renderingPath", "m_RenderingPath", P::Int(-1)),
        ("actualRenderingPath", "m_RenderingPath", P::Int(1)),
        ("targetTexture", "m_TargetTexture", P::Object),
        ("targetDisplay", "m_TargetDisplay", P::Int(0)),
        ("allowHDR", "m_HDR", P::Bool(false)),
        ("allowMSAA", "m_AllowMSAA", P::Bool(true)),
        ("useOcclusionCulling", "m_OcclusionCulling", P::Bool(true)),
        ("depthTextureMode", "crysirror.depthTextureMode", P::Int(0)),
        ("usePhysicalProperties", "m_projectionMatrixMode", P::Bool(false)),
        ("lensShift", "m_LensShift", P::Vec2([0.0, 0.0])),
        ("sensorSize", "m_SensorSize", P::Vec2([36.0, 24.0])),
        ("stereoTargetEye", "m_StereoTargetEye", P::Int(3)),
        ("eventMask", "crysirror.eventMask", P::Mask(-1)),
        ("layerCullSpherical", "crysirror.layerCullSpherical", P::Bool(false)),
        ("forceIntoRenderTexture", "m_ForceIntoRT", P::Bool(false)),
        ("useJitteredProjectionMatrixForTransparentRendering", "crysirror.jitter", P::Bool(true)),
        ("opaqueSortMode", "crysirror.opaqueSortMode", P::Int(0)),
        ("transparencySortMode", "crysirror.transparencySortMode", P::Int(0)),
        ("cameraType", "crysirror.cameraType", P::Int(1)),
    ]);
    on(vm, e, C, &["get_main"], 0, true, |e, _, _| {
        let main = main_id(e)?;
        Ok(Some(e.world()?.wrapper_opt(main)))
    });
    on(vm, e, C, &["get_current"], 0, true, |e, _, _| {
        let current=e.gfx()?.cameras.current;
        Ok(Some(e.world()?.wrapper_opt(current)))
    });
    on(vm, e, C, &["GetAllCamerasCount", "get_allCamerasCount"], 0, true, |e, _, _| Ok(Some(Value::I32(cameras(e)?.len() as i32))));
    on(vm, e, C, &["GetAllCamerasImpl", "GetAllCameras"], 1, true, |e, vm, a| {
        let all = cameras(e)?;
        let wrappers: Vec<Value> = { let w = e.world()?; all.iter().filter_map(|&c| w.wrapper(c).ok()).collect() };
        let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(a[0].as_object()?)? else {
            return Err(crate::native::host("cameras array"));
        };
        let n = wrappers.len().min(elements.len());
        elements.write_range(0, &wrappers[..n])?;
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, C, &["get_allCameras"], 0, true, |e, vm, _| {
        let all = cameras(e)?;
        let wrappers: Vec<Value> = { let w = e.world()?; all.iter().filter_map(|&c| w.wrapper(c).ok()).collect() };
        let ty = e.managed_type(vm, C)?;
        Ok(Some(Value::Object(vm.new_array(ty, wrappers)?)))
    });
    on(vm, e, C, &["get_pixelWidth", "get_scaledPixelWidth"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(view(e, id)?.pixel[2].round() as i32)))
    });
    on(vm, e, C, &["get_pixelHeight", "get_scaledPixelHeight"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(view(e, id)?.pixel[3].round() as i32)))
    });
    on(vm, e, C, &["INTERNAL_get_pixelRect", "get_pixelRect_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = view(e, id)?.pixel;
        e.layouts.put_rect(vm, &a[1], p)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_set_pixelRect", "set_pixelRect_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let s = screen_size(e);
        let n = vec![r[0] / s.x, r[1] / s.y, r[2] / s.x, r[3] / s.y];
        props::update_fields(e, id, |f| props::set_field(f, "m_NormalizedViewPortRect", crate::managed::Value::Floats(n)))?;
        Ok(None)
    });
    on(vm, e, C, &["get_aspect"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = view(e, id)?;
        let aspect = props::get_num(e, id, "crysirror.aspect", f64::from(v.pixel[2] / v.pixel[3].max(1.0)))?;
        Ok(Some(Value::F32(aspect as f32)))
    });
    on(vm, e, C, &["set_aspect"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = f32_arg(&a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.aspect", crate::managed::Value::Float(f64::from(v))))?;
        Ok(None)
    });
    on(vm, e, C, &["ResetAspect"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| reset_override(f,"crysirror.aspect"))?;
        Ok(None)
    });
    for (names, which) in [
        (&["INTERNAL_get_worldToCameraMatrix", "get_worldToCameraMatrix_Injected"][..], 0),
        (&["INTERNAL_get_projectionMatrix", "get_projectionMatrix_Injected"], 1),
        (&["get_nonJitteredProjectionMatrix_Injected", "INTERNAL_get_nonJitteredProjectionMatrix"], 4),
        (&["INTERNAL_get_cameraToWorldMatrix", "get_cameraToWorldMatrix_Injected"], 2),
        (&["get_cullingMatrix_Injected"], 3),
    ] {
        on(vm, e, C, names, 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = view(e, id)?;
            let m = match which {
                0 => v.world_to_camera,
                1 => v.projection,
                2 => v.world_to_camera.inverse(),
                4 => {
                    let (f,_) = props::component_fields(e,id)?;
                    props::floats(props::field(&f,"crysirror.nonJittered"),16).map_or(v.projection,|c|Mat4::from_cols_slice(&c))
                }
                _ => {
                    let (f, _) = props::component_fields(e, id)?;
                    culling(&f,&v)
                }
            };
            e.layouts.put_mat4(vm, &a[1], m)?;
            Ok(None)
        });
    }
    for (names, key) in [
        (&["INTERNAL_set_nonJitteredProjectionMatrix", "set_nonJitteredProjectionMatrix_Injected"][..], "crysirror.nonJittered"),
        (&["INTERNAL_set_worldToCameraMatrix", "set_worldToCameraMatrix_Injected"][..], "crysirror.worldToCamera"),
        (&["INTERNAL_set_projectionMatrix", "set_projectionMatrix_Injected"], "crysirror.projection"),
    ] {
        on(vm, e, C, names, 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let m = e.layouts.mat4(vm, &a[1])?;
            props::update_fields(e, id, |f| props::set_field(f, key, crate::managed::Value::Floats(m.to_cols_array().to_vec())))?;
            Ok(None)
        });
    }
    for names in [&["ResetWorldToCameraMatrix", "INTERNAL_CALL_ResetWorldToCameraMatrix"][..], &["ResetProjectionMatrix", "INTERNAL_CALL_ResetProjectionMatrix"]] {
        let key = if names[0].contains("World") { "crysirror.worldToCamera" } else { "crysirror.projection" };
        let reset = move |e: &Engine, a: &[Value]| -> R<Option<Value>> {
            let id = e.world()?.id(&a[0])?;
            props::update_fields(e, id, |f| reset_override(f,key))?;
            Ok(None)
        };
        on(vm, e, C, &names[..1], 0, false, move |e, _, a| reset(e, a));
        on(vm, e, C, &names[1..], 1, true, move |e, _, a| reset(e, a));
    }
    on(vm, e, C, &["set_cullingMatrix_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = e.layouts.mat4(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "crysirror.culling", crate::managed::Value::Floats(m.to_cols_array().to_vec())))?;
        Ok(None)
    });
    on(vm, e, C, &["ResetCullingMatrix"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| reset_override(f,"crysirror.culling"))?;
        Ok(None)
    });
    // Camera-space frustum corners at distance z (+z forward): bottom-left,
    // top-left, top-right, bottom-right of the viewport rectangle.
    on(vm, e, C, &["CalculateFrustumCornersInternal_Injected"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let z = f32_arg(&a[2])?;
        let inv = view(e, id)?.projection.inverse();
        let corner = |x: f32, y: f32| {
            let (nx, ny) = (x * 2.0 - 1.0, y * 2.0 - 1.0);
            let near = inv * Vec4::new(nx, ny, -1.0, 1.0);
            let far = inv * Vec4::new(nx, ny, 1.0, 1.0);
            let (near, far) = (near.truncate() / near.w, far.truncate() / far.w);
            let dir = far - near;
            let t = if dir.z.abs() < 1e-12 { 0.0 } else { (-z - near.z) / dir.z };
            let p = near + dir * t;
            Vec3::new(p.x, p.y, -p.z)
        };
        let corners = [corner(r[0], r[1]), corner(r[0], r[1] + r[3]), corner(r[0] + r[2], r[1] + r[3]), corner(r[0] + r[2], r[1])];
        let out = match &a[4] {
            Value::ByRef(b) => vm.read_byref(b)?,
            v => v.clone(),
        };
        if out.is_null() {
            return Err(host("CalculateFrustumCorners requires a Vector3[4] buffer"));
        }
        let array = out.as_object()?;
        for (index, c) in corners.into_iter().enumerate() {
            let v = e.layouts.new_vec3(vm, c)?;
            vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index }, v)?;
        }
        Ok(None)
    });
    // Without an XR device each eye is the mono camera offset by half the
    // stereo separation along the camera x axis.
    on(vm, e, C, &["GetStereoViewMatrix_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let sep = props::get_num(e, id, "m_StereoSeparation", 0.022)? as f32;
        let side = if a[1].as_i32()? == 0 { 0.5 } else { -0.5 };
        let m = Mat4::from_translation(Vec3::new(sep * side, 0.0, 0.0)) * view(e, id)?.world_to_camera;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    on(vm, e, C, &["GetStereoProjectionMatrix_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = oblique(view(e,id)?.projection,e.layouts.vec4(vm,&a[1])?)?;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    // Oblique near plane (Lengyel) from a camera-space clip plane.
    on(vm, e, C, &["INTERNAL_CALL_CalculateObliqueMatrix"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let plane = e.layouts.vec4(vm, &a[1])?;
        let m = oblique(view(e,id)?.projection,plane)?;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    for Conversion { injected, legacy, convert, .. } in CONVERSIONS {
        let run = move |e: &Engine, vm: &mut Runtime, this: &Value, p: &Value, out: &Value| -> R<Option<Value>> {
            let id = e.world()?.id(this)?;
            let v = view(e, id)?;
            let p = e.layouts.vec3(vm, p)?;
            e.layouts.put_vec3(vm, out, convert(&v, p))?;
            Ok(None)
        };
        on(vm, e, C, &[injected], 2, false, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, C, &[injected], 3, false, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[3]));
        on(vm, e, C, &[legacy], 3, true, move |e, vm, a| run(e, vm, &a[0], &a[1], &a[2]));
    }
    let ray = |e: &Engine, vm: &mut Runtime, this: &Value, p: &Value, out: &Value, viewport: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let v = view(e, id)?;
        let point = e.layouts.vec3(vm, p)?.truncate();
        ray_from_screen(e, vm, id, &v, point, out, viewport)
    };
    on(vm, e, C, &["ScreenPointToRay_Injected"], 2, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["ScreenPointToRay_Injected"], 3, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[3], false));
    on(vm, e, C, &["INTERNAL_CALL_ScreenPointToRay"], 3, true, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], false));
    on(vm, e, C, &["ViewportPointToRay_Injected"], 2, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], true));
    on(vm, e, C, &["ViewportPointToRay_Injected"], 3, false, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[3], true));
    on(vm, e, C, &["INTERNAL_CALL_ViewportPointToRay"], 3, true, move |e, vm, a| ray(e, vm, &a[0], &a[1], &a[2], true));
    modern_space::install(vm, e);
    modern_matrices::install(vm, e);
    modern_surface::install(vm, e);
    modern_registry::install(vm, e);
    on(vm, e, C, &["Render"], 0, false, |e, vm, a| {
        let camera = e.world()?.id(&a[0])?;
        if super::srp::legacy2017::run_manual(e, vm, camera)? {
            return Ok(None);
        }
        super::srp::render_camera(e, vm, camera)?;
        Ok(None)
    });
    for (name, arity) in [("AddCommandBuffer", 2), ("AddCommandBufferImpl", 2), ("RemoveCommandBuffer", 2), ("RemoveCommandBufferImpl", 2), ("RemoveCommandBuffers", 1), ("RemoveAllCommandBuffers", 0), ("RenderWithShader", 2), ("SetReplacementShader", 2), ("ResetReplacementShader", 0), ("SetTargetBuffersImpl_Injected", 2), ("SetTargetBuffersMRTImpl_Injected", 2)] {
        on(vm, e, C, &[name], arity, false, |_, _, _| Ok(None));
    }
    on(vm, e, C, &["get_commandBufferCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, C, &["GetCommandBuffers"], 1, false, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rendering.CommandBuffer")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    on(vm, e, C, &["CopyFrom"], 1, false, |e, _, a| {
        let (src, dst) = { let w = e.world()?; (w.id(&a[1])?, w.id(&a[0])?) };
        let (f, _) = props::component_fields(e, src)?;
        props::update_fields(e, dst, |d| {
            let enabled=d.get("m_Enabled").cloned();
            *d=f;
            d.0.retain(|(n,_)|n!="m_Enabled");
            if let Some(value)=enabled {props::set_field(d,"m_Enabled",value);}
        })?;
        Ok(None)
    });
    on(vm, e, C, &["get_stereoEnabled"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, C, &["get_stereoActiveEye"], 0, false, |_, _, _| Ok(Some(Value::I32(2))));
    on(vm, e, C, &["CalculateObliqueMatrix_Injected", "INTERNAL_CALL_CalculateObliqueMatrix"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = oblique(view(e,id)?.projection,e.layouts.vec4(vm,&a[1])?)?;
        e.layouts.put_mat4(vm, &a[2], m)?;
        Ok(None)
    });
    remaining::install(vm, e);
    modern_lens::install(vm, e);
    modern_oblique::install(vm, e);
    modern_frustum::install(vm, e);
}

/// The scene filter is independent of the 32-bit layer mask. Standalone
fn override_scene_mask(f: &crate::managed::Fields) -> i64 {
    // The property store nests dotted keys. Keep all 64 bits, including
    // low-layer flags combined with bit 63, out of the f64 number accessor.
    match props::field(f, "crysirror.overrideSceneCullingMask") {
        Some(crate::managed::Value::Int(mask)) => *mask,
        _ => 0,
    }
}

/// Camera::GetSceneCullingMask uses override, then the selected scene, then
/// camera type (2020.3 c9a6b0, 2021.3 a3b520, 2022.3 9dce70, 2023.2 938ab0).
pub(crate) fn scene_mask(e: &Engine, f: &crate::managed::Fields) -> u64 {
    let mask = override_scene_mask(f);
    if mask != 0 {
        return mask as u64;
    }
    if let Some(mask) = f.int("m_SceneCullingMask") {
        return mask as u64;
    }
    if !e.since(2020, 1) {
        return u64::MAX;
    }
    if props::num(props::field(f, "crysirror.scene")).unwrap_or(0.0) == 0.0
        && props::num(props::field(f, "crysirror.cameraType")) == Some(2.0)
    {
        0x6000_0000_0000_0000
    } else {
        1 << 63
    }
}

pub(crate) fn culling(f: &crate::managed::Fields, v: &View) -> Mat4 {
    props::floats(props::field(f, "crysirror.culling"), 16)
        .map_or(v.projection * v.world_to_camera, |c| {
            Mat4::from_cols_slice(&c)
        })
}

fn oblique(m: Mat4, plane: Vec4) -> R<Mat4> {
    oblique_from_corner(m, plane, Vec2::new(plane.x.signum(), plane.y.signum()))
}

fn oblique_from_corner(mut m: Mat4, plane: Vec4, corner: Vec2) -> R<Mat4> {
    let q = m.inverse() * Vec4::new(corner.x, corner.y, 1., 1.);
    let d = plane.dot(q);
    if !d.is_finite() || d == 0. || plane.truncate() == Vec3::ZERO {
        return Err(host("invalid oblique clip plane"));
    }
    let row = plane * (2. / d) - m.row(3);
    if !row.is_finite() {
        return Err(host("non-finite oblique projection"));
    }
    m.x_axis.z = row.x;
    m.y_axis.z = row.y;
    m.z_axis.z = row.z;
    m.w_axis.z = row.w;
    Ok(m)
}

fn reset_override(f: &mut crate::managed::Fields, key: &str) {
    f.0.retain(|(n, _)| n != key);
    if let Some(name) = key.strip_prefix("crysirror.")
        && let Some((_, crate::managed::Value::Struct(fields))) =
            f.0.iter_mut().find(|(n, _)| n == "crysirror")
    {
        fields.0.retain(|(n, _)| n != name);
    }
}

#[test]
fn oblique_clips_at_tilted_plane_and_reset_keeps_other_fields() {
    for p in [
        Mat4::perspective_rh_gl(1., 1.5, 0.1, 100.),
        Mat4::orthographic_rh_gl(-2., 2., -2., 2., 0.1, 100.),
    ] {
        let m = oblique(p, Vec4::new(0., 0.5, -1., -2.)).unwrap();
        let dist = |z| {
            let c = m * Vec4::new(0., 1., z, 1.);
            c.z + c.w
        };
        assert!(dist(-1.5).abs() < 1e-5 && dist(-2.) > 0. && dist(-1.) < 0.);
        assert!(oblique(p, Vec4::ZERO).is_err());
    }
    let mut f = crate::managed::Fields::default();
    for k in ["crysirror.projection", "crysirror.aspect"] {
        props::set_field(&mut f, k, crate::managed::Value::Int(1));
    }
    reset_override(&mut f, "crysirror.projection");
    assert!(props::field(&f, "crysirror.projection").is_none());
    assert!(props::field(&f, "crysirror.aspect").is_some());
}

#[cfg(test)]
#[path = "camera/modern_tests.rs"]
mod modern_tests;

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, Linux Mono CoreModule"]
fn original_scene_culling_mask_per_camera() -> anyhow::Result<()> {
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Cameras", "Cameras.unity", 0);
    e.world()?.active_scene = scene;
    let ty = vm.find_type(asm, C)?;
    let mut make = |name| -> anyhow::Result<_> {
        let go = crate::native::bind::core::create_game_object(&e, &mut vm, None, name, false)?;
        let id = crate::native::bind::core::add_component(&e, &mut vm, go, &ty)?;
        Ok((id, e.world()?.wrapper(id)?))
    };
    let (id, a) = make("scene")?;
    let (_, b) = make("game")?;
    let get = vm.find_method(asm, C, "get_sceneCullingMask", 0)?;
    let raw = vm.find_method(asm, C, "get_overrideSceneCullingMask", 0)?;
    let set = vm.find_method(asm, C, "set_overrideSceneCullingMask", 1)?;
    let kind = vm.find_method(asm, C, "set_cameraType", 1)?;
    let check = |vm: &mut Runtime, expected: i64| -> anyhow::Result<()> {
        assert_eq!(vm.invoke(get.clone(), &[a.clone()])?, Some(Value::I64(expected)));
        assert_eq!(vm.invoke(get.clone(), &[b.clone()])?, Some(Value::I64(i64::MIN)));
        let (fields, _) = props::component_fields(&e, id)?;
        assert_eq!(scene_mask(&e, &fields), expected as u64);
        Ok(())
    };
    check(&mut vm, i64::MIN)?;
    vm.invoke(kind.clone(), &[a.clone(), Value::I32(2)])?;
    check(&mut vm, 0x6000_0000_0000_0000)?;
    for value in [i64::MIN + 37, 1 << 55, 0] {
        vm.invoke(set.clone(), &[a.clone(), Value::I64(value)])?;
        assert_eq!(vm.invoke(raw.clone(), &[a.clone()])?, Some(Value::I64(value)));
        check(&mut vm, if value == 0 { 0x6000_0000_0000_0000 } else { value })?;
    }
    vm.invoke(kind, &[a.clone(), Value::I32(1)])?;
    check(&mut vm, i64::MIN)?;
    Ok(())
}
