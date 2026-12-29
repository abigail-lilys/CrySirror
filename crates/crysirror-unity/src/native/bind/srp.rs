// SPDX-License-Identifier: MPL-2.0
//! 2018.2 experimental scriptable pipeline. A render-loop epoch owns culls,
//! mutable light maps, attachments and the submitted camera draw order.
mod context;
#[cfg(test)]
mod request_tests;
mod modern;
mod prepare;
pub(crate) mod memory;
mod shadows;
pub(super) mod targets;
pub(crate) mod legacy2017;
use super::{
    auto, camera, commandbuffer, compute,
    culling::frustum_planes,
    extras::put_fields,
    graphics, material, mesh, on,
    physics::{member, named},
    props, renderer, rendertexture,
};
use crate::native::{
    Engine, R, Shared, anyhow_err, host,
    math::{boolean, f32_arg, put},
    render::static_world,
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3, Vec4};
use std::collections::{BTreeMap, BTreeSet};
const CULL: &str = "UnityEngine.Experimental.Rendering.CullResults";
const CTX: &str = "UnityEngine.Experimental.Rendering.ScriptableRenderContext";
const MAN: &str = "UnityEngine.Experimental.Rendering.RenderPipelineManager";
const MAN_2019: &str = "UnityEngine.Rendering.RenderPipelineManager";
#[derive(Default)]
pub(crate) struct Pipeline {
    epoch: isize,
    pub(crate) active: bool,
    /// The managed loop still owns camera callbacks. Only screen geometry
    /// may use the shared material renderer when HDRP cannot initialize.
    pub(crate) hd_material_view: bool,
    pub(crate) hd_perfect_lens: bool,
    running: bool,
    serial: isize,
    shadow: Option<(isize, usize, Mat4, Vec4)>,
    culls: BTreeMap<isize, Cull>,
    draws: context::Commands,
    pub(crate) submitted: context::Commands,
    pass: Option<context::Pass>,
    output: targets::Output,
    region: graphics::offscreen::RasterRegion,
    /// The render pass a command buffer has open.
    native_pass: Option<targets::NativePass>,
    temporaries: std::collections::HashMap<String, targets::Temporary>,
    stereo: Option<i32>,
    camera: Option<i32>,
    cameras_2019: Vec<i32>,
    /// The camera `Camera.Render` runs the pipeline for.
    alone: Option<i32>,
    legacy2017: legacy2017::Results,
    pending_2019: Vec<context::Queued2019>,
    /// `RendererList`s of this render loop, by index.
    lists: Vec<modern::RendererList>,
    preparation_pool: Option<crysirror_tasks::TaskPool>,
    /// Guest rows of 2019 culls, released when the render loop returns.
    native_2019: Vec<usize>,
    #[cfg(feature = "il2cpp-guest")]
    guest_rows: Vec<u64>,
}
struct Cull {
    camera: i32,
    vp: Mat4,
    origin: Vec3,
    far: f32,
    lights: Vec<Light>,
    objects: std::sync::Arc<[Item]>,
    map: Vec<i32>,
    probes: Vec<Probe>,
    probe_map: Vec<i32>,
}
/// A visible reflection probe's box and importance (per-object choice).
#[derive(Clone, Copy)]
struct Probe {
    center: Vec3,
    extents: Vec3,
    importance: i32,
}
#[derive(Clone, Copy)]
struct Light {
    kind: i32,
    matrix: Mat4,
    range: f32,
    angle: f32,
    near: f32,
    mask: u32,
}
struct Item {
    id: i32,
    center: Vec3,
    extents: Vec3,
    layer: i32,
    render_mask: i32,
    queue: i32,
    casts: bool,
    lights: Vec<usize>,
    probes: Vec<usize>,
}
impl Cull {
    fn indices(&self) -> Vec<i32> {
        self.objects
            .iter()
            .flat_map(|o| o.lights.iter().map(|&i| self.map[i]).filter(|i| *i >= 0))
            .collect()
    }
    fn remap(&mut self, map: Vec<i32>) -> R<()> {
        if map.len() != self.lights.len() || map.iter().any(|&n| n < -1) {
            return Err(host("invalid SRP light index map"));
        }
        self.map = map;
        Ok(())
    }
    fn probe_indices(&self) -> Vec<i32> {
        self.objects
            .iter()
            .flat_map(|o| o.probes.iter().map(|&i| self.probe_map[i]).filter(|i| *i >= 0))
            .collect()
    }
    fn remap_probes(&mut self, map: Vec<i32>) -> R<()> {
        if map.len() != self.probes.len() || map.iter().any(|&n| n < -1) {
            return Err(host("invalid SRP reflection probe index map"));
        }
        self.probe_map = map;
        Ok(())
    }
}
impl Pipeline {
    pub(super) fn has_pending_commands(&self) -> bool {
        self.running && !self.pending_2019.is_empty()
    }

    fn get(&self, id: isize) -> R<&Cull> {
        self.culls
            .get(&id)
            .ok_or_else(|| host("expired CullResults"))
    }
    fn insert(&mut self, c: Cull) -> R<isize> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| host("cull handle overflow"))?;
        self.culls.insert(self.serial, c);
        Ok(self.serial)
    }
}
fn release(version: &str) -> (u32, u32) {
    let mut parts = version.split('.').map(|n| n.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}
/// 2019.1 moved the pipeline types out of `Experimental`.
fn modern(version: &str) -> bool {
    release(version).0 >= 2019
}
/// The experimental types of the 2018 line.
fn experimental(version: &str) -> bool {
    release(version).0 == 2018
}
// Up to 2019.2 the native loop passes a Camera array to
// DoRenderLoop_Internal. 2018.4 and 2019.3 made the manager pull the
// cameras through its context.
fn pulls_cameras(version: &str) -> bool {
    let release = release(version);
    release == (2018, 4) || release >= (2019, 3)
}

/// The pipeline asset in force: the quality level's own, else the default.
fn configured(e: &Engine) -> R<Option<(crate::PPtr, Option<usize>)>> {
    for (owner, name) in [("UnityEngine.QualitySettings", "customRenderPipeline"), ("UnityEngine.Rendering.GraphicsSettings", "m_CustomRenderPipeline")] {
        let (f, file) = auto::static_fields(e, owner)?;
        if let Some(p) = f.pptr(name).filter(|p| !p.is_null()) {
            return Ok(Some((p, file)));
        }
    }
    Ok(None)
}

fn install_settings(vm: &mut Runtime, e: &Shared) {
    on(vm, e, "UnityEngine.Camera", &["SubmitRenderRequestsInternal"], 1, false, |e, vm, a| {
        let camera = e.world()?.id(&a[0])?;
        if a[1].is_null() {
            return Err(host("null camera render request"));
        }
        render_single(e, vm, camera, Some(a[1].clone()))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Rendering.GraphicsSettings", &["get_INTERNAL_currentRenderPipeline"], 0, true, |e, vm, _| {
        Ok(Some(match configured(e)? {
            Some((p, file)) => props::resolve_pointer(e, vm, file, Some(p))?,
            None => Value::Null,
        }))
    });
}

pub(crate) fn run(e: &Engine, vm: &mut Runtime) -> R<()> {
    let modern = modern(&e.unity_version);
    let legacy56 = camera::sorting_2017::active(e) && e.unity_version.starts_with("5.6.");
    if !modern && !legacy56 && !experimental(&e.unity_version) {
        return Ok(());
    }
    let Some((ptr, file)) = configured(e)? else {
        let mut g = e.gfx()?;
        if g.srp.active {
            g.srp.active = false;
            g.srp.hd_material_view = false;
            g.srp.submitted = Default::default();
            g.srp.culls.clear();
            if legacy56 {
                drop(g);
                let module=e.managed_type(vm,MAN)?.assembly;
                vm.invoke_static(module,MAN,"CleanupRenderPipeline",&[])?;
            }
        }
        return Ok(());
    };
    let pipe = props::resolve_pointer(e, vm, file, Some(ptr))?;
    if pipe.is_null() {
        return Err(host("unresolved custom render pipeline"));
    }
    if legacy56 {
        return legacy2017::run_automatic(e,vm,pipe);
    }
    let ty = vm.runtime_type(&pipe)?;
    let name = vm.type_name(&ty)?;
    let perfect_lens = name == HD_ASSET && vm.get_field(pipe.as_object()?, "m_LensAttenuation")
        .and_then(|v| v.as_i32()).is_ok_and(|mode| mode == 1);
    let serial = e.gfx()?.srp.serial;
    invoke_pipeline(e, vm, pipe, camera::cameras(e)?, modern)?;
    let mut g = e.gfx()?;
    let p = &mut g.srp;
    p.hd_perfect_lens = perfect_lens;
    p.hd_material_view = needs_hd_material_view(&name, compute::GENERAL_COMPUTE, serial, p);
    Ok(())
}

const HD_ASSET: &str = "UnityEngine.Rendering.HighDefinition.HDRenderPipelineAsset";

fn needs_hd_material_view(name: &str, compute: bool, before: isize, p: &Pipeline) -> bool {
    // An intentionally empty custom pipeline, or a cull returning no objects,
    // must stay empty. Never mix the material path with actual SRP draws.
    !compute && name == HD_ASSET && p.active && p.serial == before
        && p.submitted.order.is_empty() && p.submitted.sky.is_empty()
        && p.submitted.post.is_empty() && p.submitted.modes.is_empty()
        && p.submitted.lights.is_empty()
}

#[test]
fn unsupported_hd_only_admits_geometry_without_pipeline_work() {
    let mut p = Pipeline { active: true, ..Default::default() };
    assert!(needs_hd_material_view(HD_ASSET, false, 0, &p));
    assert!(!needs_hd_material_view("CustomPipeline", false, 0, &p));
    assert!(!needs_hd_material_view(HD_ASSET, true, 0, &p));
    p.serial = 1;
    assert!(!needs_hd_material_view(HD_ASSET, false, 0, &p));
    p.submitted.sky.insert(2);
    assert!(!needs_hd_material_view(HD_ASSET, false, 1, &p));
    p.submitted.sky.clear();
    p.submitted.order.insert(2, vec![9]);
    assert!(!needs_hd_material_view(HD_ASSET, false, 1, &p));
}

#[cfg(test)]
pub(super) fn render_once(e: &Engine, vm: &mut Runtime, pipe: Value) -> R<()> {
    let cameras = camera::cameras(e)?;
    invoke_pipeline(e, vm, pipe, cameras, modern(&e.unity_version))
}

/// `Camera.Render`: the current pipeline renders this camera alone into its
/// target now. The frame's own recorded commands stay as they were.
pub(super) fn render_camera(e: &Engine, vm: &mut Runtime, camera: i32) -> R<()> {
    render_single(e, vm, camera, None)
}

fn render_single(e: &Engine, vm: &mut Runtime, camera: i32, request: Option<Value>) -> R<()> {
    let modern = modern(&e.unity_version);
    let pipeline = if modern || experimental(&e.unity_version) { configured(e)? } else { None };
    let Some((ptr, file)) = pipeline else {
        if request.is_some() {
            return Err(host("camera render request requires a scriptable pipeline"));
        }
        return camera::render_target(e, vm, camera);
    };
    let pipe = props::resolve_pointer(e, vm, file, Some(ptr))?;
    if pipe.is_null() {
        return Err(host("unresolved custom render pipeline"));
    }
    let (active, submitted) = {
        let mut g = e.gfx()?;
        if g.srp.running {
            drop(g);
            e.warn("Camera.Render: recursive rendering is not supported in a scriptable render pipeline");
            return Ok(());
        }
        g.srp.alone = Some(camera);
        (g.srp.active, std::mem::take(&mut g.srp.submitted))
    };
    // Only ordinary Camera.Render writes the camera's own target. A request
    // gives the pipeline control over its destination, including mip and face.
    let result = match request {
        Some(payload) => invoke_loop(e, vm, pipe, vec![camera], modern, Some(payload)),
        None => invoke_pipeline(e, vm, pipe, vec![camera], modern)
            .and_then(|()| camera::render_target(e, vm, camera)),
    };
    let mut g = e.gfx()?;
    g.srp.alone = None;
    g.srp.active = active;
    g.srp.submitted = submitted;
    result
}

/// Version-specific managed call boundary: 2018 passes the camera array,
/// 2019.3+ lets the manager pull cameras through its context.
fn invoke_pipeline(e: &Engine, vm: &mut Runtime, pipe: Value, cameras: Vec<i32>, modern: bool) -> R<()> {
    invoke_loop(e, vm, pipe, cameras, modern, None)
}

// Through 6000.3 the managed manager declares the boxed payload as
// UnityEngine.Object, then reads its m_CachedPtr to test for null. Plain
// request classes have no such field. Enter that manager's non-null arm
// with its actual camera and context, keeping the user's object intact.
fn process_managed_request(
    e: &Engine, vm: &mut Runtime, asset: Value, epoch: isize, request: Value,
) -> R<()> {
    let module = e.managed_type(vm, MAN_2019)?.assembly;
    let ready = vm.invoke_static(module, MAN_2019, "TryPrepareRenderPipeline", &[asset])?
        .ok_or_else(|| host("missing pipeline preparation result"))?;
    if ready.as_i32()? == 0 {
        return Ok(());
    }
    let current = vm.invoke_static(module, MAN_2019, "get_currentPipeline", &[])?
        .ok_or_else(|| host("missing current pipeline"))?;
    let context = named(e, vm, "UnityEngine.Rendering.ScriptableRenderContext",
        &[("m_Ptr", Value::NativeInt(epoch))])?;
    let camera = *e.gfx()?.srp.cameras_2019.first().ok_or_else(|| host("request without camera"))?;
    let mut method = vm.find_method(module, "UnityEngine.Rendering.RenderPipeline",
        "InternalProcessRenderRequests", 3)?;
    method.method_args = vec![vm.builtin("System.Object")].into();
    let wrapper = e.world()?.wrapper(camera)?;
    vm.invoke(method, &[current, context, wrapper, request])?;
    Ok(())
}

fn invoke_loop(
    e: &Engine, vm: &mut Runtime, pipe: Value, cameras: Vec<i32>, modern: bool,
    request: Option<Value>,
) -> R<()> {
    let manager = if modern { MAN_2019 } else { MAN };
    let module = e.managed_type(vm, manager)?.assembly;
    let pull = pulls_cameras(&e.unity_version);
    let accepts_request = pull && vm.find_method(module, manager, "DoRenderLoop_Internal", 3).is_ok();
    if request.is_some() && !accepts_request {
        return Err(host("render pipeline has no request entry point"));
    }
    let plain_payload = if let Some(payload) = &request {
        let method = vm.find_method(module, manager, "DoRenderLoop_Internal", 3)?;
        let def = vm.assembly(module)?.method(method.token)?;
        let sig = def.signature.params[2].clone();
        let managed = def.body.is_some();
        let param = vm.signature_type(module, &sig, &[], &[])?;
        let actual = vm.runtime_type(payload)?;
        managed && vm.type_name(&param)? == "UnityEngine.Object"
            && !vm.type_assignable(&actual, &param)?
    } else {
        false
    };
    let camera_array = if pull {
        None
    } else {
        let ty = e.managed_type(vm, "UnityEngine.Camera")?;
        let objects = {
            let world = e.world()?;
            cameras.iter().map(|&id| world.wrapper(id)).collect::<R<Vec<_>>>()?
        };
        Some(vm.new_array(ty, objects)?)
    };
    let epoch = {
        let mut g = e.gfx()?;
        let p = &mut g.srp;
        if p.running {
            return Err(host("recursive scriptable render loop"));
        }
        p.epoch = p
            .epoch
            .checked_add(1)
            .ok_or_else(|| host("render context overflow"))?;
        p.running = true;
        p.active = true;
        p.camera = None;
        p.output = Default::default();
        p.region = Default::default();
        p.cameras_2019 = if pull { cameras } else { Vec::new() };
        p.pending_2019.clear();
        p.lists.clear();
        p.culls.clear();
        p.draws = Default::default();
        p.submitted = Default::default();
        p.epoch
    };
    let result = match request {
        Some(payload) if plain_payload => process_managed_request(e, vm, pipe, epoch, payload),
        payload => {
            let mut args = vec![pipe];
            if let Some(array) = camera_array { args.push(Value::Object(array)); }
            args.push(Value::NativeInt(epoch));
            if accepts_request {
                args.push(payload.unwrap_or(Value::Null));
            }
            vm.invoke_static(module, manager, "DoRenderLoop_Internal", &args).map(|_| ())
        }
    };
    #[cfg(feature = "il2cpp-guest")]
    memory::release_rows(e)?;
    let rows = std::mem::take(&mut e.gfx()?.srp.native_2019);
    for ptr in rows {
        vm.release_domain_storage(ptr)?;
    }
    let mut g = e.gfx()?;
    let p = &mut g.srp;
    p.running = false;
    p.cameras_2019.clear();
    p.pending_2019.clear();
    p.lists.clear();
    p.culls.clear();
    p.stereo = None;
    let pass = p.pass.take();
    drop(g);
    rendertexture::finish_submission(e, vm)?;
    if let Some(pass) = pass {
        rendertexture::bind_target(e, pass.previous)?;
        return Err(host("SRP render pass left open"));
    }
    result?;
    Ok(())
}
/// Replays a `RendererList` recorded in a command buffer.
pub(super) fn draw_list(e: &Engine, vm: &mut Runtime, handle: &Value) -> R<()> {
    match modern::capture_list(e, vm, handle)? {
        Some(command) => context::replay(e, vm, command),
        None => Ok(()),
    }
}
fn matrix(e: &Engine, vm: &mut Runtime, m: Mat4) -> R<Value> {
    e.layouts
        .make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())
}
fn vector(e: &Engine, vm: &mut Runtime, v: Vec4) -> R<Value> {
    e.layouts.make(vm, "UnityEngine.Vector4", &v.to_array())
}
pub(super) fn test(planes: &[Vec4], c: Vec3, b: Vec3) -> bool {
    planes
        .iter()
        .all(|v| v.dot(c.extend(1.)) + v.truncate().abs().dot(b) >= 0.)
}
fn mask(f: &crate::managed::Fields, name: &str) -> u32 {
    f.fields(name)
        .and_then(|m| m.int("m_Bits"))
        .or_else(|| f.int(name))
        .unwrap_or(-1) as u32
}
fn parameters(e: &Engine, vm: &mut Runtime, a: &[Value], sort: bool) -> R<Option<Value>> {
    let cam = e.world()?.id(&a[0])?;
    let v = camera::view(e, cam)?;
    let view = v.world_to_camera;
    let proj = v.projection;
    let vp = proj * view;
    let inv = view.inverse();
    let pos = inv.w_axis.truncate();
    let ortho = proj.w_axis.w == 1.;
    let wtc = matrix(e, vm, view)?;
    let w2p = matrix(e, vm, vp)?;
    let position = e.layouts.new_vec3(vm, pos)?;
    if sort {
        // 2018.3 renamed the sort metric; both number orthographic as 1.
        let metric = if release(&e.unity_version) >= (2018, 3) { "sortMode" } else { "_sortOrthographic" };
        put_fields(
            vm,
            &a[1],
            &[
                ("worldToCameraMatrix", wtc),
                ("cameraPosition", position),
                (metric, Value::I32(ortho as i32)),
                ("_nonJitteredVPMatrix", w2p),
            ],
        )?;
        return Ok(None);
    }
    if a[3].as_i32()? <= 0 || !vp.is_finite() || v.pixel[2] <= 0. || v.pixel[3] <= 0. {
        return Ok(boolean(false));
    }
    let stereo = a[1].as_i32()? != 0;
    let (f, _) = props::component_fields(e, cam)?;
    let near = f.float("near clip plane").unwrap_or(0.3) as f32;
    let far = f.float("far clip plane").unwrap_or(1000.) as f32;
    let lod_fields = [
        ("m_IsOrthographic", Value::I32(ortho as i32)),
        ("m_CameraPosition", position.clone()),
        (
            "m_FieldOfView",
            Value::F32(f.float("field of view").unwrap_or(60.) as f32),
        ),
        (
            "m_OrthoSize",
            Value::F32(f.float("orthographic size").unwrap_or(5.) as f32),
        ),
        ("m_CameraPixelHeight", Value::I32(v.pixel[3] as i32)),
    ];
    let lod = named(
        e,
        vm,
        "UnityEngine.Experimental.Rendering.LODParameters",
        &lod_fields,
    )?;
    let fields = [
        ("screenRect", e.layouts.new_rect(vm, v.pixel)?),
        ("viewDir", e.layouts.new_vec3(vm, -inv.z_axis.truncate())?),
        ("cameraNear", Value::F32(near)),
        ("cameraFar", Value::F32(far)),
        ("projectionNear", Value::F32(near)),
        ("projectionFar", Value::F32(far)),
        ("cameraAspect", Value::F32(v.pixel[2] / v.pixel[3])),
        ("worldToCamera", wtc.clone()),
        ("cameraToWorld", matrix(e, vm, inv)?),
        ("actualWorldToClip", w2p.clone()),
        ("cameraWorldToClip", w2p.clone()),
        ("cameraClipToWorld", matrix(e, vm, vp.inverse())?),
        ("implicitProjection", matrix(e, vm, proj)?),
        ("right", e.layouts.new_vec3(vm, inv.x_axis.truncate())?),
        ("up", e.layouts.new_vec3(vm, inv.y_axis.truncate())?),
    ];
    let cp = named(
        e,
        vm,
        "UnityEngine.Experimental.Rendering.CameraProperties",
        &fields,
    )?;
    let stereo_proj = matrix(e, vm, proj)?;
    put_fields(
        vm,
        &a[2],
        &[
            ("m_IsOrthographic", Value::I32(ortho as i32)),
            ("m_LodParameters", lod),
            ("m_CameraProperties", cp),
            ("m_Position", position),
            ("m_CullingMatrix", w2p),
            ("m_CullingPlaneCount", Value::I32(6)),
            (
                "m_CullingMask",
                Value::I32(mask(&f, "m_CullingMask") as i32),
            ),
            ("m_SceneMask", Value::I64(-1)),
            ("m_shadowDistance", Value::F32(far)),
            (
                "m_CullingFlags",
                Value::I32(12 | if stereo { 16 } else { 0 }),
            ),
            ("cullStereoView", wtc),
            ("cullStereoProj", stereo_proj),
        ],
    )?;
    Ok(boolean(true))
}
fn transform(e: &Engine, id: i32) -> R<Mat4> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(id)?)?;
    w.world_matrix(tr)
}
fn visible(e: &Engine, class: i32, layers: u32) -> R<Vec<i32>> {
    let w = e.world()?;
    Ok(w.component_ids(class)
        .iter()
        .copied()
        .filter(|&id| {
            let Ok(obj) = w.obj(id) else { return false };
            let Kind::Component(c) = &obj.kind else {
                return false;
            };
            c.enabled
                && w.active_in_hierarchy(c.go)
                && w.go(c.go).is_ok_and(|go| {
                    go.scene != crate::native::loader::ASSET_SCENE
                        && layers & (1u32.wrapping_shl(go.layer as u32)) != 0
                })
        })
        .collect())
}
/// A visible light: its cull record and the values a VisibleLight carries.
struct LightRow {
    id: i32,
    color: [f32; 4],
    rect: [f32; 4],
    light: Light,
}
/// A visible reflection probe and the values a VisibleReflectionProbe carries.
struct ProbeRow {
    id: i32,
    texture: i32,
    matrix: Mat4,
    blend: f32,
    intensity: f32,
    box_projection: bool,
    probe: Probe,
}
/// Lights, reflection probes and renderers inside `planes` for the layer
/// mask and CullingOptions bits (4: lights, 8: probes, 32: no per-object
/// culling). Each renderer lists the lights that reach it and at most the
/// two most important probes containing its bounds.
fn gather(e: &Engine, vm: &mut Runtime, planes: &[Vec4], vp: Mat4, layers: u32, flags: i32) -> R<(Vec<LightRow>, Vec<ProbeRow>, Vec<Item>)> {
    let mut lights = vec![];
    let mut probes = vec![];
    if flags & 4 != 0 {
        for id in visible(e, 108, layers)? {
            let (f, _) = props::component_fields(e, id)?;
            let kind = f.int("m_Type").unwrap_or(2) as i32;
            let matrix_w = transform(e, id)?;
            let range = f.float("m_Range").unwrap_or(10.) as f32;
            let pos = matrix_w.w_axis.truncate();
            if kind != 1 && !test(planes, pos, Vec3::splat(range)) {
                continue;
            }
            let angle = f.float("m_SpotAngle").unwrap_or(30.) as f32;
            let mut color = [1.; 4];
            if let Some(c) = f.components("m_Color") {
                for (v, a) in color.iter_mut().zip(c) {
                    *v = a
                }
            }
            for c in &mut color[..3] {
                *c *= f.float("m_Intensity").unwrap_or(1.) as f32
            }
            let q = vp * pos.extend(1.);
            let rect = if kind == 1 || q.w.abs() <= range {
                [0., 0., 1., 1.]
            } else {
                let r = (range / q.w.abs()).min(1.);
                let c = q.truncate() / q.w * 0.5 + Vec3::splat(0.5);
                [
                    (c.x - r).max(0.),
                    (c.y - r).max(0.),
                    (c.x + r).min(1.) - (c.x - r).max(0.),
                    (c.y + r).min(1.) - (c.y - r).max(0.),
                ]
            };
            lights.push(LightRow {
                id,
                color,
                rect,
                light: Light {
                    kind,
                    matrix: matrix_w,
                    range,
                    angle,
                    near: f.float("m_ShadowNearPlane").unwrap_or(0.2) as f32,
                    mask: mask(&f, "m_CullingMask"),
                },
            });
        }
    }
    if flags & 8 != 0 {
        for id in visible(e, 215, layers)? {
            let (f, _) = props::component_fields(e, id)?;
            let m = transform(e, id)?;
            let center = m.transform_point3(
                f.components("m_BoxOffset")
                    .filter(|c| c.len() == 3)
                    .map_or(Vec3::ZERO, |c| Vec3::from_slice(&c)),
            );
            let ext = f
                .components("m_BoxSize")
                .filter(|c| c.len() == 3)
                .map_or(Vec3::splat(5.), |c| Vec3::from_slice(&c) * 0.5);
            if !test(planes, center, ext) {
                continue;
            }
            let texture = props::object_id(e, vm, id, "m_CustomBakedTexture")?
                .or(props::object_id(e, vm, id, "m_BakedTexture")?)
                .unwrap_or(0);
            probes.push(ProbeRow {
                id,
                texture,
                matrix: m,
                blend: f.float("m_BlendDistance").unwrap_or(1.) as f32,
                intensity: f.float("m_Intensity").unwrap_or(1.) as f32,
                box_projection: f.bool("m_BoxProjection").unwrap_or(false),
                probe: Probe { center, extents: ext, importance: f.int("m_Importance").unwrap_or(1) as i32 },
            });
        }
    }
    let mut objects = vec![];
    for (id, layer) in static_world::candidates(e).map_err(anyhow_err)? {
        if layers & 1u32.wrapping_shl(layer as u32) == 0 {
            continue;
        }
        let (center, extents) = renderer::world_bounds(e, vm, id)?;
        if flags & 32 == 0 && !test(planes, center, extents) {
            continue;
        }
        let (f, _) = props::component_fields(e, id)?;
        let queue = if let Some(mid) = renderer::shared_materials(e, vm, id)?
            .into_iter()
            .flatten()
            .next()
        {
            let q = material::material(e, vm, mid)?.render_queue;
            if q < 0 { 2000 } else { q }
        } else {
            2000
        };
        let selected = lights
            .iter()
            .enumerate()
            .filter(|(_, l)| l.light.affects(center, extents, layer))
            .map(|(i, _)| i)
            .collect();
        let mut near = probes
            .iter()
            .enumerate()
            .filter(|(_, p)| ((p.probe.center - center).abs() - p.probe.extents - extents).max_element() <= 0.)
            .map(|(i, p)| (i, p.probe.importance, (p.probe.extents * 2.).element_product()))
            .collect::<Vec<_>>();
        near.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.total_cmp(&b.2)));
        objects.push(Item {
            id,
            center,
            extents,
            layer,
            render_mask: f.int("m_RenderingLayerMask").unwrap_or(1) as i32,
            queue,
            casts: f.int("m_CastShadows") != Some(0),
            lights: selected,
            probes: near.into_iter().take(2).map(|(i, _, _)| i).collect(),
        });
    }
    Ok((lights, probes, objects))
}
/// The rendering camera whose world-to-camera matrix produced a cull.
fn cull_camera(e: &Engine, view: Mat4) -> R<i32> {
    let alone = e.gfx()?.srp.alone;
    alone
        .into_iter()
        .chain(camera::cameras(e)?)
        .find(|&id| camera::view(e, id).is_ok_and(|v| v.world_to_camera.abs_diff_eq(view, 1e-5)))
        .ok_or_else(|| host("no active camera for cull"))
}
fn cull(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let params = &a[0];
    let out = &a[2];
    let vp = e
        .layouts
        .mat4(vm, &member(vm, params, "m_CullingMatrix")?)?;
    let origin = e.layouts.vec3(vm, &member(vm, params, "m_Position")?)?;
    let far = f32_arg(&member(vm, params, "m_shadowDistance")?)?;
    let layers = member(vm, params, "m_CullingMask")?.as_i32()? as u32;
    let flags = member(vm, params, "m_CullingFlags")?.as_i32()?;
    let planes = frustum_planes(vp);
    let n = member(vm, params, "m_CullingPlaneCount")?.as_i32()?;
    if !(0..=6).contains(&n) {
        return Err(host("custom SRP frusta require explicit plane storage"));
    }
    let planes = &planes[..n as usize];
    let cp = member(vm, params, "m_CameraProperties")?;
    let view = e.layouts.mat4(vm, &member(vm, &cp, "worldToCamera")?)?;
    let camera = cull_camera(e, view)?;
    let (light_rows, probe_rows, objects) = gather(e, vm, planes, vp, layers, flags)?;
    let mut vl = vec![];
    for row in &light_rows {
        let fields = [
            ("instanceId", Value::I32(row.id)),
            ("lightType", Value::I32(row.light.kind)),
            ("finalColor", e.layouts.new_color(vm, row.color)?),
            ("range", Value::F32(row.light.range)),
            ("spotAngle", Value::F32(row.light.angle)),
            ("screenRect", e.layouts.new_rect(vm, row.rect)?),
            ("localToWorld", matrix(e, vm, row.light.matrix)?),
        ];
        vl.push(named(
            e,
            vm,
            "UnityEngine.Experimental.Rendering.VisibleLight",
            &fields,
        )?);
    }
    let mut probes = vec![];
    for row in &probe_rows {
        let fields = [
            ("instanceId", Value::I32(row.id)),
            ("textureId", Value::I32(row.texture)),
            ("center", e.layouts.new_vec3(vm, row.probe.center)?),
            ("bounds", mesh::bounds_value(e, vm, row.probe.center, row.probe.extents)?),
            ("localToWorld", matrix(e, vm, row.matrix)?),
            ("importance", Value::I32(row.probe.importance)),
            ("boxProjection", Value::I32(row.box_projection as i32)),
            ("blendDistance", Value::F32(row.blend)),
            ("hdr", vector(e, vm, Vec4::new(row.intensity, 1., 0., 0.))?),
        ];
        probes.push(named(
            e,
            vm,
            "UnityEngine.Experimental.Rendering.VisibleReflectionProbe",
            &fields,
        )?);
    }
    for (name, items) in [
        ("visibleLights", vl),
        ("visibleReflectionProbes", probes),
        ("visibleOffscreenVertexLights", vec![]),
    ] {
        let list = member(vm, out, name)?.as_object()?;
        vm.list_assign(list, items)?;
    }
    let ptr = e.gfx()?.srp.insert(Cull {
        camera,
        vp,
        origin,
        far,
        map: (0..light_rows.len() as i32).collect(),
        lights: light_rows.into_iter().map(|r| r.light).collect(),
        probe_map: (0..probe_rows.len() as i32).collect(),
        probes: probe_rows.into_iter().map(|r| r.probe).collect(),
        objects: objects.into(),
    })?;
    let filter = named(
        e,
        vm,
        "UnityEngine.Experimental.Rendering.FilterResults",
        &[("m_CullResults", Value::NativeInt(ptr))],
    )?;
    put_fields(
        vm,
        out,
        &[
            ("cullResults", Value::NativeInt(ptr)),
            ("visibleRenderers", filter),
        ],
    )?;
    Ok(None)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if camera::sorting_2017::active(e) {
        legacy2017::install(vm, e);
    }
    if modern(&e.unity_version) {
        install_settings(vm, e);
        context::install_2019_frontend(vm, e);
        modern::install(vm, e);
    }
    if !experimental(&e.unity_version) {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Experimental.Rendering.DrawRendererSettings",
        &["InitializeSortSettings"],
        2,
        true,
        |e, vm, a| parameters(e, vm, a, true),
    );
    on(
        vm,
        e,
        CULL,
        &["GetCullingParameters_Internal"],
        4,
        true,
        |e, vm, a| parameters(e, vm, a, false),
    );
    on(vm, e, CULL, &["INTERNAL_CALL_Internal_Cull", "Internal_Cull_Injected"], 3, true, cull);
    on(
        vm,
        e,
        CULL,
        &["GetLightIndicesCount"],
        1,
        true,
        |e, _, a| {
            Ok(Some(Value::I32(
                e.gfx()?.srp.get(a[0].as_native_int()?)?.indices().len() as i32,
            )))
        },
    );
    on(vm, e, CULL, &["GetLightIndexMap"], 1, true, |e, vm, a| {
        let map = e.gfx()?.srp.get(a[0].as_native_int()?)?.map.clone();
        let ty = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(
            ty,
            map.into_iter().map(Value::I32).collect(),
        )?)))
    });
    on(vm, e, CULL, &["SetLightIndexMap"], 2, true, |e, vm, a| {
        let data = vm
            .array_values(&a[1])?
            .iter()
            .map(Value::as_i32)
            .collect::<R<Vec<_>>>()?;
        e.gfx()?
            .srp
            .culls
            .get_mut(&a[0].as_native_int()?)
            .ok_or_else(|| host("expired CullResults"))?
            .remap(data)?;
        Ok(None)
    });
    on(vm, e, CULL, &["FillLightIndices"], 2, true, |e, vm, a| {
        let indices = e.gfx()?.srp.get(a[0].as_native_int()?)?.indices();
        compute::fill_indices(e, vm, &a[1], &indices)?;
        Ok(None)
    });
    shadows::install(vm, e);
    context::install(vm, e);
}

#[test]
#[ignore = "requires installed 2019 CoreModule and synthetic 2019 custom pipeline fixture"]
fn installed_kks_2019_srp_manager_pulls_camera_snapshot_and_submits_commands() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&std::fs::read(std::env::var("UNITY_SRP_2019_CONTEXT_PROBE")?)?)?;
    let e = session::empty_engine("2019.4.9f1", [640, 480]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("SRPProbe", "SRPProbe.unity", 0);
    e.world()?.active_scene = scene;
    let ty = e.managed_type(&vm, "UnityEngine.Camera")?;
    let mut ids = Vec::new();
    for (name, depth) in [("later", 10.), ("earlier", -2.)] {
        let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
        props::update_fields(&e, id, |fields| {
            props::set_field(fields, "m_Depth", crate::managed::Value::Float(depth));
        })?;
        ids.push(id);
    }
    let source_order = camera::cameras(&e)?;
    assert_eq!(source_order, [ids[1], ids[0]]);
    let asset_name = "Srp2019ContextAsset";
    let asset = vm.new_object(&vm.find_type(fixture, asset_name)?)?;
    let _root = vm.root(asset)?;
    let ctor = vm.find_method(fixture, asset_name, ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(asset)])?;
    invoke_pipeline(&e, &mut vm, Value::Object(asset), source_order, true)?;
    let probe = "Srp2019ContextAsset+Probe";
    assert_eq!(vm.invoke_static(fixture, probe, "ReadCount", &[])?, Some(Value::I32(2)));
    assert_eq!(vm.invoke_static(fixture, probe, "ReadFirst", &[])?, Some(e.world()?.wrapper(ids[1])?));
    assert_eq!(vm.invoke_static(fixture, probe, "ReadSecond", &[])?, Some(e.world()?.wrapper(ids[0])?));
    {
        let gfx = e.gfx()?;
        assert_eq!(gfx.global_floats.get("_CrySirror2019SrpSync"), Some(&17.25));
        assert_eq!(gfx.global_floats.get("_CrySirror2019SrpAsync"), Some(&21.5));
        assert!(!gfx.srp.running);
        assert!(gfx.srp.cameras_2019.is_empty());
    }
    let err = vm.invoke_static(fixture, probe, "ExpiredSubmit", &[]).unwrap_err();
    assert!(err.to_string().contains("expired ScriptableRenderContext"), "{err}");

    // Isolate the original managed GetCamera wrapper's active index
    // error behavior from the expired-context check above.
    let epoch = {
        let mut gfx = e.gfx()?;
        gfx.srp.epoch += 1;
        gfx.srp.running = true;
        gfx.srp.cameras_2019 = ids.clone();
        gfx.srp.epoch
    };
    let ctx_name = "UnityEngine.Rendering.ScriptableRenderContext";
    let ctx = named(&e, &mut vm, ctx_name, &[("m_Ptr", Value::NativeInt(epoch))])?;
    let ctx_type = e.managed_type(&vm, ctx_name)?;
    let ctx_obj = vm.box_value(ctx, &ctx_type)?.as_object()?;
    let _root = vm.root(ctx_obj)?;
    let get = vm.find_method(ctx_type.assembly, ctx_name, "GetCamera_Internal", 1)?;
    let byref = crysirror_dotnet::clr::value::ManagedByRef::Boxed(ctx_obj);
    for index in [-1, 2] {
        let found = vm.invoke(get.clone(), &[Value::ByRef(byref.clone()), Value::I32(index)])?;
        assert_eq!(found, Some(Value::Null));
        assert!(e.log.lock().unwrap().contains(&format!("Index {index} is out of bounds")));
    }
    {
        let mut gfx = e.gfx()?;
        gfx.srp.running = false;
        gfx.srp.cameras_2019.clear();
    }
    // Execute the retail public wrapper, not an artificial direct
    // internal call: existing camera + either subset have no draw or
    // submit effects. A null or destroyed Camera must still throw.
    let draw_gizmos = vm.find_method(ctx_type.assembly, ctx_name, "DrawGizmos", 2)?;
    let cam = e.world()?.wrapper(ids[0])?;
    let _camera_root = vm.root(cam.as_object()?)?;
    for subset in [0, 1] {
        assert_eq!(vm.invoke(draw_gizmos.clone(), &[
            Value::ByRef(byref.clone()), cam.clone(), Value::I32(subset),
        ])?, None);
    }
    {
        let gfx = e.gfx()?;
        assert!(gfx.srp.draws.order.is_empty());
        assert!(gfx.srp.draws.sky.is_empty());
        assert!(!gfx.srp.running);
    }
    e.world()?.forget(&mut vm, ids[0])?;
    for invalid in [Value::Null, cam] {
        let err = vm.invoke(draw_gizmos.clone(), &[
            Value::ByRef(byref.clone()), invalid, Value::I32(0),
        ]).unwrap_err();
        assert!(err.to_string().contains("System.NullReferenceException"), "{err}");
    }
    Ok(())
}

#[test]
#[ignore = "requires installed 2019 original CoreModule fixed culling parameter layout"]
fn installed_kks_2019_culling_fixed_buffers_round_trip_in_original_accessors() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    const NAME: &str = "UnityEngine.Rendering.ScriptableCullingParameters";
    const SIZE: usize = 0x620;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let params = vm.find_type(core, NAME)?;
    let first = vm.allocate_domain_storage(SIZE, 16)?;
    let copy = vm.allocate_domain_storage(SIZE, 16)?;
    let mut bytes = vec![0u8; SIZE];
    let nums = [
        (0xc0, 6u32.to_ne_bytes()), (0xc4, 0x8000_0181u32.to_ne_bytes()),
        (0x20 + 5 * 16, 0.25f32.to_ne_bytes()), (0x20 + 5 * 16 + 4, 0.5f32.to_ne_bytes()),
        (0x20 + 5 * 16 + 8, 0.75f32.to_ne_bytes()), (0x20 + 5 * 16 + 12, 2.5f32.to_ne_bytes()),
        (0xd0 + 31 * 4, 703.5f32.to_ne_bytes()),
        (0x61c, (-1i32).to_ne_bytes()),
    ];
    for (offset, word) in nums {
        bytes[offset..offset+4].copy_from_slice(&word);
    }
    vm.write_native(first, &bytes)?;
    let value = vm.native_typed_read(first, &params)?;
    vm.native_typed_write(copy, &params, &value)?;
    assert_eq!(vm.read_native(copy, SIZE)?, bytes, "authored fixed buffer tails lost on CIL copy");
    let boxed = vm.box_value(value, &params)?.as_object()?;
    let _root = vm.root(boxed)?;
    let receiv = Value::ByRef(ManagedByRef::Boxed(boxed));
    let read_plane = vm.find_method(core, NAME, "GetCullingPlane", 1)?;
    let section = vm.invoke(read_plane, &[receiv.clone(), Value::I32(5)])?.unwrap();
    let normal = member(&vm, &section, "m_Normal")?;
    assert_eq!(e.layouts.vec3(&mut vm, &normal)?, Vec3::new(0.25, 0.5, 0.75));
    assert_eq!(member(&vm, &section, "m_Distance")?, Value::F32(2.5));
    let read_layer = vm.find_method(core, NAME, "GetLayerCullingDistance", 1)?;
    assert_eq!(vm.invoke(read_layer, &[receiv, Value::I32(31)])?, Some(Value::F32(703.5)));
    vm.release_domain_storage(first)?;
    vm.release_domain_storage(copy)?;
    Ok(())
}

#[test]
#[ignore = "requires installed 2019 original CoreModule and managed context fixture"]
fn installed_kks_2019_culling_borrowed_native_arrays_require_live_owner() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&std::fs::read(std::env::var("UNITY_SRP_2019_CONTEXT_PROBE")?)?)?;
    crate::native::bind::install(&mut vm, &crate::native::session::empty_engine("2019.4.9f1", [640, 480]));
    let result_type = vm.find_type(core, "UnityEngine.Rendering.CullingResults")?;
    // Exact original 64-bit Unity 2019 type sizes from the installed
    // CoreModule: CullingResults=16, CullingAllocationInfo=40,
    // VisibleLight=116. Supply a 2-element borrowed span with distinct rows
    // so this tests actual typed native pointer strides, not only size.
    let result_addr = vm.allocate_domain_storage(16, 16)?;
    let owner = vm.allocate_domain_storage(40, 16)?;
    let lights = vm.allocate_domain_storage(232, 16)?;
    vm.write_native(result_addr, &23isize.to_ne_bytes())?;
    vm.write_native(result_addr + 8, &owner.to_ne_bytes())?;
    vm.write_native(owner, &lights.to_ne_bytes())?;
    vm.write_native(owner + 24, &2i32.to_ne_bytes())?;
    vm.write_native(lights + 100, &5.5f32.to_ne_bytes())?;
    vm.write_native(lights + 116 + 100, &12.25f32.to_ne_bytes())?;
    // Drive the real managed public Cull wrapper into a test-only shim. It
    // lowers an initialized local through conv.u and IntPtr.op_Explicit;
    // the native output must be visible when IL subsequently loads the local.
    let observed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let out_pointer = observed.clone();
    const CTX: &str = "UnityEngine.Rendering.ScriptableRenderContext";
    let engine = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    on(&mut vm, &engine, CTX, &["Internal_Cull_Injected"], 3, true, move |_, vm, args| {
        let a = crate::native::math::deref(vm, &args[0])?;
        assert_eq!(member(vm, &a, "m_CullingMask")?, Value::I32(0x601));
        let c = crate::native::math::deref(vm, &args[1])?;
        assert_eq!(member(vm, &c, "m_Ptr")?, Value::NativeInt(291));
        let address = args[2].as_native_int()? as usize;
        assert_eq!(vm.read_native(address, 16)?, [0; 16]);
        let native = vm.read_native(result_addr, 16)?;
        vm.write_native(address, &native)?;
        out_pointer.store(address, std::sync::atomic::Ordering::Relaxed);
        Ok(None)
    });
    let context_type = vm.find_type(core, CTX)?;
    let context_value = named(&engine, &mut vm, CTX, &[("m_Ptr", Value::NativeInt(291))])?;
    let context = vm.box_value(context_value, &context_type)?.as_object()?;
    let _context_root = vm.root(context)?;
    const PARAM: &str = "UnityEngine.Rendering.ScriptableCullingParameters";
    let params_type = vm.find_type(core, PARAM)?;
    let params_value = named(&engine, &mut vm, PARAM, &[("m_CullingMask", Value::I32(0x601))])?;
    let params = vm.box_value(params_value, &params_type)?.as_object()?;
    let _params_root = vm.root(params)?;
    let method = vm.find_method(core, CTX, "Cull", 1)?;
    use crysirror_dotnet::clr::value::ManagedByRef;
    let result = vm.invoke(method, &[
        Value::ByRef(ManagedByRef::Boxed(context)),
        Value::ByRef(ManagedByRef::Boxed(params)),
    ])?.unwrap();
    let mirror = observed.load(std::sync::atomic::Ordering::Relaxed);
    assert_ne!(mirror, 0);
    assert!(vm.read_native(mirror, 16).is_err(), "Cull's managed local address escaped its frame");
    assert_eq!(result, vm.native_typed_read(result_addr, &result_type)?);
    let count = vm.invoke_static(fixture, "Srp2019ContextAsset", "GetVisibleLightCount", std::slice::from_ref(&result))?;
    assert_eq!(count, Some(Value::I32(2)));
    for (i, expected) in [(0, 5.5), (1, 12.25)] {
        let found = vm.invoke_static(fixture, "Srp2019ContextAsset", "GetVisibleLightRange", &[result.clone(), Value::I32(i)])?;
        assert_eq!(found, Some(Value::F32(expected)));
    }
    let out_of_range = vm.invoke_static(fixture, "Srp2019ContextAsset", "GetVisibleLightRange", &[result.clone(), Value::I32(2)]);
    assert!(out_of_range.is_err());
    vm.release_domain_storage(result_addr)?;
    vm.release_domain_storage(lights)?;
    vm.release_domain_storage(owner)?;
    // The managed copy contains only two pointers. Retaining it must not
    // extend the native allocation or make a later read legal.
    let expired = vm.invoke_static(fixture, "Srp2019ContextAsset", "GetVisibleLightCount", &[result]);
    assert!(expired.is_err(), "stale CullingResults unexpectedly readable");
    Ok(())
}
