// SPDX-License-Identifier: MPL-2.0
//! 2017.4 retail SRP CPU-visible command submission. Recorders at
//! 470870/470950 copy buffers; 4772C0 records a live camera instance id.
//! Neither caller owns or executes the recorded work before Submit.
use super::super::{camera, commandbuffer, material};
use super::{CTX, Engine, R, Runtime, Shared, Value, context, host, member, on, props};
use crate::native::bind::culling::frustum_planes;
use crate::native::world::null_reference;
use glam::{Mat4, Vec3, Vec4};

mod draws;
mod passes;

pub(super) enum Pending {
    Camera(i32),
    Draw(draws::Request),
    Sky(i32),
    Buffer(Vec<LegacyCommand>),
    BeginPass(passes::Request),
    Subpass(passes::Subpass),
    EndPass,
    /// DrawShadows: cull result, visible light index, split culling sphere.
    Shadows(isize, usize, Vec4),
    /// StartMultiEye/StopMultiEye/StereoEndRender of a camera.
    Stereo(&'static str, i32),
}

pub(super) enum LegacyCommand {
    Global(i32, f32),
    Matrices {
        view: Option<(Mat4, Mat4)>,
        projection: Option<Mat4>,
    },
}

impl LegacyCommand {
    fn read(
        e: &Engine,
        vm: &mut Runtime,
        cmd: commandbuffer::Command,
        asynchronous: bool,
    ) -> R<Self> {
        let (view, projection) = match (cmd.name.as_str(), cmd.args.as_slice()) {
            ("SetGlobalFloat", [id, v]) => {
                return Ok(Self::Global(id.as_i32()?, crate::native::math::f32_arg(v)?));
            }
            ("INTERNAL_CALL_SetViewMatrix", [v]) if !asynchronous => (Some(v), None),
            ("INTERNAL_CALL_SetProjectionMatrix", [p]) if !asynchronous => (None, Some(p)),
            ("INTERNAL_CALL_SetViewProjectionMatrices", [v, p]) if !asynchronous => {
                (Some(v), Some(p))
            }
            _ => {
                return Err(host(format!(
                    "unsupported Unity 2017 SRP command {}",
                    cmd.name
                )));
            }
        };
        let view = view.map(|v| e.layouts.mat4(vm, v)).transpose()?;
        let projection = projection.map(|p| e.layouts.mat4(vm, p)).transpose()?;
        let view = view
            .map(|m| {
                let inv = m.inverse();
                if m.is_finite() && inv.is_finite() {
                    Ok((m, inv))
                } else {
                    Err(host("unsupported Unity 2017 SRP view matrix"))
                }
            })
            .transpose()?;
        if projection.is_some_and(|m| !m.is_finite()) {
            return Err(host("unsupported Unity 2017 SRP projection matrix"));
        }
        Ok(Self::Matrices { view, projection })
    }

    fn apply(self, e: &Engine) -> R<()> {
        let mut g = e.gfx()?;
        let (view, projection) = match self {
            Self::Global(id, value) => {
                let key = g.property_name(id);
                g.global_floats.insert(key, value);
                return Ok(());
            }
            Self::Matrices { view, projection } => (view, projection),
        };
        if let Some((matrix, inverse)) = view {
            g.gl.model_view = matrix;
            g.global_matrices.insert("unity_MatrixV".into(), matrix);
            g.global_matrices.insert("unity_MatrixInvV".into(), inverse);
        }
        if let Some(matrix) = projection {
            // Native records the raw matrix. GPU clip depth and target
            // orientation depend on the target active when consumed; Unity
            // also refreshes it when a later target bind changes orientation.
            g.srp_2017_explicit_projection = Some(matrix);
        }
        g.refresh_projection_2017();
        Ok(())
    }
}

fn valid(e: &Engine, vm: &Runtime, this: &Value) -> R<()> {
    context::validate(e, member(vm, this, "m_Ptr")?.as_native_int()?)
}

fn queue_buffer(e: &Engine, vm: &mut Runtime, a: &[Value], asynchronous: bool) -> R<Option<Value>> {
    if a[1].is_null() {
        return Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "Value cannot be null. Parameter name: commandBuffer".into(),
            stack_trace: Vec::new(),
        });
    }
    valid(e, vm, &a[0])?;
    if vm.get_field(a[1].as_object()?, "m_Ptr")?.as_native_int()? == 0 {
        return Err(null_reference());
    }
    if asynchronous && !(0..=2).contains(&a[2].as_i32()?) {
        return Err(host("unsupported Unity 2017 SRP compute queue"));
    }
    let snapshot = commandbuffer::snapshot(e, vm, &a[1])?;
    // Validate and snapshot the entire supported buffer before publication.
    // Legacy Native Submit replays this copy independently of the live list.
    let snapshot = snapshot
        .into_iter()
        .map(|cmd| LegacyCommand::read(e, vm, cmd, asynchronous))
        .collect::<R<Vec<_>>>()?;
    e.gfx()?
        .srp
        .legacy2017
        .pending
        .push(Pending::Buffer(snapshot));
    Ok(None)
}

fn queue_camera(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = {
        let w = e.world()?;
        let id = w.try_id(&a[1]).ok_or_else(null_reference)?;
        if w.obj(id)?.class != camera::CLASS_CAMERA {
            return Err(host("expected Unity 2017 SRP camera"));
        }
        id
    };
    valid(e, vm, &a[0])?;
    if a.len()>2 && a[2].as_i32()? != 0 {
        return Err(host("2017 SRP stereo camera setup requires an XR backend"));
    }
    e.gfx()?.srp.legacy2017.pending.push(Pending::Camera(id));
    Ok(None)
}

fn apply_camera(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if e.world()?.obj(id).is_err() {
        return Ok(()); // The stored camera is an instance id, not a retained object.
    }
    let target = props::object_id(e, vm, id, "m_TargetTexture")?;
    let state = if let Some(rt) = target {
        let (w, h) = material::texture_size(e, rt)?;
        let rect = props::get_floats(e, id, "m_NormalizedViewPortRect", &[0., 0., 1., 1.])?;
        camera::view_in(
            e,
            id,
            [
                rect[0] * w as f32,
                rect[1] * h as f32,
                rect[2] * w as f32,
                rect[3] * h as f32,
            ],
        )?
    } else {
        camera::view(e, id)?
    };
    let [_, _, w, h] = state.pixel;
    let near = props::get_num(e, id, "near clip plane", 0.3)? as f32;
    let far = props::get_num(e, id, "far clip plane", 1000.)? as f32;
    let ortho = props::get_num(e, id, "orthographic", 0.)? != 0.;
    let extent = props::get_num(e, id, "orthographic size", 5.)? as f32;
    let aspect = props::get_num(e, id, "crysirror.aspect", f64::from(w / h))? as f32;
    let view = state.world_to_camera;
    let proj = state.projection;
    let inv = view.inverse();
    if w <= 0. || h <= 0. || near <= 0. || far <= near || !proj.is_finite() || !inv.is_finite() {
        return Err(host(
            "unsupported Unity 2017 SRP camera projection or viewport",
        ));
    }
    let invert_y = if target.is_some() { -1. } else { 1. };
    let flip = Mat4::from_scale(Vec3::new(1., 1., -1.));
    // Retail Null device matrix uses [0,1] clip-depth and target Y flip,
    // whereas the camera projection properties retain native GL-style clip depth.
    let clip = Mat4::from_cols(
        Vec4::X,
        Vec4::Y * invert_y,
        Vec4::Z * 0.5,
        Vec4::W + Vec4::Z * 0.5,
    );
    let gpu_proj = clip * proj;
    let planes = frustum_planes(proj * view);
    let mut g = e.gfx()?;
    g.gl.model_view = view;
    g.srp_2017_explicit_projection = None;
    g.gl.projection = gpu_proj;
    g.gl.viewport = state.pixel;
    g.srp.camera = Some(id);
    let ratio = far / near;
    g.global_vectors.extend([
        (
            "_WorldSpaceCameraPos".into(),
            inv.w_axis.truncate().extend(0.),
        ),
        (
            "_ProjectionParams".into(),
            Vec4::new(invert_y, near, far, 1. / far),
        ),
        (
            "_ScreenParams".into(),
            Vec4::new(w, h, 1. + 1. / w, 1. + 1. / h),
        ),
        (
            "_ZBufferParams".into(),
            Vec4::new(1. - ratio, ratio, (1. - ratio) / far, ratio / far),
        ),
        (
            "unity_OrthoParams".into(),
            Vec4::new(extent * aspect, extent, 0., if ortho { 1. } else { 0. }),
        ),
        // The original public Shader.GetGlobalVector exposes this
        // builtin's first plane. GetGlobalVectorArray returns null.
        ("unity_CameraWorldClipPlanes".into(), planes[0]),
    ]);
    g.global_matrices.extend([
        ("unity_MatrixV".into(), view),
        ("unity_MatrixInvV".into(), inv),
        ("unity_MatrixVP".into(), gpu_proj * view),
        ("unity_CameraProjection".into(), proj),
        ("unity_CameraInvProjection".into(), proj.inverse()),
        ("unity_WorldToCamera".into(), flip * view),
        ("unity_CameraToWorld".into(), inv * flip),
    ]);
    Ok(())
}

fn queue_sky(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = {
        let w = e.world()?;
        let id = w.try_id(&a[1]).ok_or_else(null_reference)?;
        if w.obj(id)?.class != camera::CLASS_CAMERA {
            return Err(host("expected Unity 2017 SRP Camera"));
        }
        id
    };
    valid(e, vm, &a[0])?;
    e.gfx()?.srp.legacy2017.pending.push(Pending::Sky(id));
    Ok(None)
}

fn draw_sky(e: &Engine, vm: &mut Runtime, cam: i32) -> R<()> {
    use crate::native::render::{skybox, static_world::programs::sky::ambient};
    // 4711D9 resolves the instance ID on Submit. 30EBE0 checks clear
    // flags and resolves a live sky material before either hook fires.
    if e.world()?.obj(cam).is_err() || props::get_num(e, cam, "m_ClearFlags", 1.)? != 1. {
        return Ok(());
    }
    let Some(id) = skybox::camera_material(e, vm, cam)? else {
        return Ok(());
    };
    if e.unity_version.starts_with("5.6.") && e.gfx()?.active_render_texture.is_none() {
        e.gfx()?.srp.draws.sky.insert(cam);
        return Ok(());
    }
    let data = material::material(e, vm, id)?;
    let shader = data
        .shader
        .ok_or_else(|| host("Unity 2017 SRP sky material has no shader"))?;
    if material::shader_name(e, shader)? != "Skybox/Cubemap" {
        return Err(host(
            "Unity 2017 CPU SRP DrawSkybox only supports the built-in cubemap shader",
        ));
    }
    let target = {
        let gfx = e.gfx()?;
        gfx.active_render_texture
            .filter(|id| gfx.textures.contains_key(id))
            .ok_or_else(|| host("Unity 2017 CPU SRP sky requires a live bound RenderTexture"))?
    };
    let (f, _) = props::component_fields(e, target)?;
    let r = props::get_floats(e, cam, "m_NormalizedViewPortRect", &[0., 0., 1., 1.])?;
    if f.int("m_Depth").unwrap_or(24) != 0
        || f.int("m_AntiAliasing").unwrap_or(1) != 1
        || r != [0., 0., 1., 1.]
        || f.int("m_Dimension").unwrap_or(2) != 2
        || !matches!(f.int("m_Format").unwrap_or(0), 0 | 7)
        || f.int("m_Flags").unwrap_or(0) & 1 != 0
        || props::object_id(e, vm, cam, "m_TargetTexture")? != Some(target)
        || props::get_num(e, cam, "orthographic", 0.)? != 0.
    {
        return Err(host(
            "Unity 2017 CPU SRP sky requires a full perspective viewport on the bound color-only target",
        ));
    }
    let before = commandbuffer::sky_event_2017(e, cam, 14)?;
    let after = commandbuffer::sky_event_2017(e, cam, 15)?;
    if before
        .iter()
        .chain(&after)
        .any(|cmd| cmd.name != "SetGlobalFloat")
    {
        return Err(host("unsupported Unity 2017 CPU sky event command"));
    }
    commandbuffer::execute_snapshot(e, vm, before)?;
    ambient::background(e, vm, cam, target).map_err(crate::native::anyhow_err)?;
    commandbuffer::execute_snapshot(e, vm, after)?;
    Ok(())
}

/// 2017 DrawShadows: the light's shadow casters (cast mode on, reached by
/// the light, inside the split culling sphere when it is finite) drawn
/// with the shadow-caster state into the bound target under the matrices
/// the SRP set, as the 2018/2019 path does.
fn draw_shadows(e: &Engine, vm: &mut Runtime, cull: isize, light: usize, sphere: Vec4) -> R<()> {
    let (l, layers) = {
        let g = e.gfx()?;
        let c = g.srp.legacy2017.cull(cull)?;
        if !c.shadows_enabled {
            return Ok(());
        }
        let Some(l) = c.lights.get(light).filter(|l| l.shadows) else { return Ok(()) };
        (l.clone(), c.renderers.iter().map(|r| r.1).fold(0, |a, b| a | b))
    };
    let _ = layers;
    let mut ids = Vec::new();
    for (id, layer) in super::static_world::candidates(e).map_err(crate::native::anyhow_err)? {
        let layer = 1u32.wrapping_shl(layer as u32);
        let (f, _) = props::component_fields(e, id)?;
        if f.int("m_CastShadows") == Some(0) {
            continue;
        }
        let (center, extent) = crate::native::bind::renderer::world_bounds(e, vm, id)?;
        if !super::reaches(&l, super::Bounds { center, extent }, layer) {
            continue;
        }
        if sphere.w.is_finite() && sphere.w > 0. && center.distance(sphere.truncate()) > sphere.w + extent.length() {
            continue;
        }
        ids.push((id, Default::default()));
    }
    let (target, vp) = {
        let g = e.gfx()?;
        let cpu_clip = Mat4::from_cols(Vec4::X, -Vec4::Y, 2. * Vec4::Z, Vec4::W - Vec4::Z);
        (g.active_render_texture.ok_or_else(|| host("no shadow map bound"))?, cpu_clip * g.gl.projection * g.gl.model_view)
    };
    super::super::context::draw_mesh(e, vm, target, vp, &ids, 0, true)
}

fn queue_shadows(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    valid(e, vm, &a[0])?;
    let settings = crate::native::math::deref(vm, &a[1])?;
    let cull = member(vm, &settings, "_cullResults")?.as_native_int()?;
    e.gfx()?.srp.legacy2017.cull(cull)?;
    let light = member(vm, &settings, "lightIndex")?.as_i32()?;
    let split = member(vm, &settings, "splitData")?;
    let s = member(vm, &split, "cullingSphere")?;
    let c = |n: &str| member(vm, &s, n).and_then(|v| crate::native::math::f32_arg(&v));
    let sphere = Vec4::new(c("x")?, c("y")?, c("z")?, c("w")?);
    let light = usize::try_from(light).map_err(|_| host("negative Unity 2017 shadow light index"))?;
    e.gfx()?.srp.legacy2017.pending.push(Pending::Shadows(cull, light, sphere));
    Ok(None)
}

fn submit(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    valid(e, vm, &a[0])?;
    let mut cmds = std::mem::take(&mut e.gfx()?.srp.legacy2017.pending).into_iter();
    while let Some(cmd) = cmds.next() {
        match cmd {
            Pending::Buffer(ops) => {
                for op in ops {
                    op.apply(e)?;
                }
            }
            Pending::Camera(id) => apply_camera(e, vm, id)?,
            Pending::Draw(req) => draws::play(e, vm, req)?,
            Pending::Sky(id) => draw_sky(e, vm, id)?,
            Pending::BeginPass(req) => passes::submit(e, req, &mut cmds)?,
            Pending::Shadows(cull, light, sphere) => draw_shadows(e, vm, cull, light, sphere)?,
            Pending::Stereo(name, cam) => super::super::context::camera_operation(e, vm, name, cam, false)?,
            Pending::Subpass(_) | Pending::EndPass => {
                return Err(host(
                    "Unity 2017 render pass unsupported: subpass or end without begin",
                ));
            }
        }
    }
    context::call(e, vm, a, "Submit_Internal")
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("5.") {
        on(vm,e,CTX,&["ExecuteCommandBuffer"],1,false,|e,vm,a|queue_buffer(e,vm,a,false));
        on(vm,e,CTX,&["SetupCameraProperties"],1,false,queue_camera);
        on(vm,e,CTX,&["DrawShadows"],1,false,queue_shadows);
        on(vm,e,CTX,&["DrawSkybox"],1,false,queue_sky);
        on(vm,e,CTX,&["Submit"],0,false,submit);
        on(vm,e,CTX,&["DrawRenderers"],1,false,draws::record56);
        return;
    }
    // The installed RenderStateBlock/BlendState/DepthState constructors
    // reach this exact Bool overload in their original 2017 managed IL.
    // Keep other Convert overloads and the other engine versions unaffected.
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new(
            "System.Convert", "ToByte", &["System.Boolean"], true,
        ),
        |_, a| Ok(crate::native::math::boolean(crate::native::math::bool_arg(&a[0])?)),
    );
    on(
        vm,
        e,
        CTX,
        &["ExecuteCommandBuffer_Internal"],
        1,
        false,
        |e, vm, a| queue_buffer(e, vm, a, false),
    );
    on(
        vm,
        e,
        CTX,
        &["ExecuteCommandBufferAsync_Internal"],
        2,
        false,
        |e, vm, a| queue_buffer(e, vm, a, true),
    );
    on(
        vm,
        e,
        CTX,
        &["SetupCameraProperties_Internal"],
        2,
        false,
        queue_camera,
    );
    on(vm, e, CTX, &["DrawSkybox_Internal"], 1, false, queue_sky);
    on(vm, e, CTX, &["DrawShadows_Internal"], 1, false, queue_shadows);
    for name in ["StartMultiEye_Internal", "StopMultiEye_Internal", "StereoEndRender_Internal"] {
        on(vm, e, CTX, &[name], 1, false, move |e, vm, a| {
            valid(e, vm, &a[0])?;
            let cam = e.world()?.id(&a[1])?;
            e.gfx()?.srp.legacy2017.pending.push(Pending::Stereo(name, cam));
            Ok(None)
        });
    }
    on(vm, e, CTX, &["Submit_Internal"], 0, false, submit);
    on(vm, e, CTX, &["INTERNAL_CALL_DrawRenderers_Internal"], 4, true, draws::record);
    on(
        vm, e, CTX, &["INTERNAL_CALL_DrawRenderers_StateBlock_Internal"],
        5, true, draws::record_block,
    );
    on(
        vm, e, CTX, &["INTERNAL_CALL_DrawRenderers_StateMap_Internal"],
        6, true, draws::record_map,
    );

    on(
        vm,
        e,
        CTX,
        &["BeginRenderPassInternal"],
        6,
        true,
        passes::begin,
    );
    on(
        vm,
        e,
        CTX,
        &["BeginSubPassInternal"],
        4,
        true,
        passes::subpass,
    );
    on(vm, e, CTX, &["EndRenderPassInternal"], 1, true, passes::end);
}

#[test]
#[ignore = "requires installed EC 2017 Mono and captured original SRP command oracle"]
fn installed_ec_2017_srp_queue_and_camera_properties() -> anyhow::Result<()> {
    use crate::native::{bind, math::f32_arg, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/LegacyCommands2017.cs");
    let out = std::env::temp_dir().join(format!("crysirror-legacy-cmd-{}.dll", std::process::id()));
    let compiled = std::process::Command::new("mcs")
        .args([
            "-sdk:4.5",
            "-target:library",
            &format!("-out:{}", out.display()),
            &format!("-r:{}", dir.join("UnityEngine.CoreModule.dll").display()),
            &format!("-r:{}", dir.join("UnityEngine.dll").display()),
        ])
        .arg(source)
        .status()?;
    anyhow::ensure!(
        compiled.success(),
        "could not compile managed Unity 2017 command fixture"
    );
    let bytes = fs::read(&out);
    fs::remove_file(&out)?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&bytes?)?;
    let e = session::empty_engine("2017.4.24f1", [1290, 683]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "ScopeCamera", false)?;
    let camera_type = vm.find_type(core, "UnityEngine.Camera")?;
    let camera = bind::core::add_component(&e, &mut vm, go, &camera_type)?;
    let cam = e.world()?.wrapper(camera)?;
    let fixture_type = "CryLegacyCommandFixture";
    vm.invoke_static(fixture, fixture_type, "Configure", &[])?;
    let out = vm
        .invoke_static(fixture, fixture_type, "Run", std::slice::from_ref(&cam))?
        .unwrap();
    let values = vm
        .array_values(&out)?
        .iter()
        .map(f32_arg)
        .collect::<R<Vec<_>>>()?;
    let oracle = include_str!("../../../../../tests/fixtures/legacy-commands-2017-retail.txt");
    let mut names = vec![];
    let mut expected = vec![];
    let mut after = 0.;
    for row in oracle.lines() {
        let mut s = row.split_whitespace();
        let Some(name) = s.next() else { continue };
        if name == "nullSky" || name.starts_with("cam") {
            continue;
        }
        if name == "afterRender" {
            after = s.next().unwrap().parse::<f32>()?;
            continue;
        }
        for field in s {
            expected.push(match field {
                "NullReferenceException" => 1.,
                "ArgumentNullException" => 2.,
                other => other.parse::<f32>()?,
            });
            names.push(name);
        }
    }
    assert_eq!(values.len(), expected.len());
    let diffs = values
        .into_iter()
        .zip(expected)
        .enumerate()
        .filter(|(_, (got, want))| (got - want).abs() > 3e-5_f32.max(want.abs() * 1e-6))
        .take(12)
        .map(|(i, (got, want))| (i, names[i], got, want))
        .collect::<Vec<_>>();
    anyhow::ensure!(diffs.is_empty(), "Unity 2017 command globals: {diffs:?}");
    assert_eq!(
        vm.invoke_static(fixture, fixture_type, "Global", &[])?,
        Some(Value::F32(after))
    );
    let err = vm
        .invoke_static(fixture, fixture_type, "Expired", &[cam])
        .unwrap_err();
    assert!(
        err.to_string().contains("expired ScriptableRenderContext"),
        "{err}"
    );
    assert!(e.gfx()?.srp.legacy2017.pending.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires installed EC 2017 Mono and original SRP sky event fixture"]
fn installed_ec_2017_srp_sky_draws_color_and_runs_retained_callbacks() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as F};
    use crate::native::{bind, gfx::TexEnv, math::f32_arg, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/LegacySky2017.cs");
    let out = std::env::temp_dir().join(format!("crysirror-legacy-sky-{}.dll", std::process::id()));
    let compiled = std::process::Command::new("mcs")
        .args([
            "-sdk:4.5",
            "-target:library",
            &format!("-out:{}", out.display()),
            &format!("-r:{}", dir.join("UnityEngine.CoreModule.dll").display()),
            &format!("-r:{}", dir.join("UnityEngine.dll").display()),
        ])
        .arg(source)
        .status()?;
    anyhow::ensure!(
        compiled.success(),
        "could not compile managed Unity 2017 sky fixture"
    );
    let bytes = fs::read(&out);
    fs::remove_file(&out)?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&bytes?)?;
    let e = session::empty_engine("2017.4.24f1", [1290, 683]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "ScopeCamera", false)?;
    let camera_type = vm.find_type(core, "UnityEngine.Camera")?;
    let sky_type = vm.find_type(core, "UnityEngine.Skybox")?;
    let camera = bind::core::add_component(&e, &mut vm, go, &camera_type)?;
    let sky = bind::core::add_component(&e, &mut vm, go, &sky_type)?;
    let cam = e.world()?.wrapper(camera)?;
    let sky = e.world()?.wrapper(sky)?;
    let new_asset = |vm: &mut Runtime, name: &str, class, asset_name, fields| {
        let ty = vm.find_type(core, name)?;
        let obj = vm.new_object(&ty)?;
        material::new_asset(&e, vm, obj, class, asset_name, fields)
    };
    let shader = new_asset(
        &mut vm,
        "UnityEngine.Shader",
        48,
        "Skybox/Cubemap",
        Fields::default(),
    )?;
    let make = |vm: &mut Runtime, color: [u8; 4]| -> anyhow::Result<Value> {
        let n = 16;
        let raw = color.into_iter().cycle().take(4 * 6 * n * n).collect();
        let tex = new_asset(
            vm,
            "UnityEngine.Cubemap",
            89,
            "AuthoredFixtureCube",
            Fields(vec![
                ("m_Width".into(), F::Int(n as i64)),
                ("m_Height".into(), F::Int(n as i64)),
                ("m_ImageCount".into(), F::Int(6)),
                ("m_MipCount".into(), F::Int(1)),
                ("m_TextureFormat".into(), F::Int(4)),
                ("image data".into(), F::Bytes(raw)),
            ]),
        )?;
        let id = new_asset(
            vm,
            "UnityEngine.Material",
            21,
            "AuthoredFixtureSky",
            Fields::default(),
        )?;
        material::update_material(&e, vm, id, |m| {
            m.shader = Some(shader);
            m.textures.insert(
                "_Tex".into(),
                TexEnv {
                    texture: Some(tex),
                    scale: glam::Vec2::ONE,
                    offset: glam::Vec2::ZERO,
                },
            );
        })?;
        Ok(e.world()?.wrapper(id)?)
    };
    let scene_color = make(&mut vm, [255, 0, 0, 255])?;
    let local_color = make(&mut vm, [0, 255, 0, 255])?;
    let ty = "CryLegacySkyFixture";
    vm.invoke_static(fixture, ty, "Configure", &[scene_color, local_color, sky])?;
    let out = vm
        .invoke_static(fixture, ty, "Run", std::slice::from_ref(&cam))?
        .unwrap();
    let mut actual = vm
        .array_values(&out)?
        .iter()
        .map(f32_arg)
        .collect::<R<Vec<_>>>()?;
    actual.push(f32_arg(
        &vm.invoke_static(fixture, ty, "Global", &[])?.unwrap(),
    )?);
    let oracle = include_str!("../../../../../tests/fixtures/legacy-sky-2017-retail.txt");
    let expected = oracle
        .lines()
        .flat_map(|row| row.split_whitespace().skip(1))
        .map(|v| {
            if v == "True" {
                Ok(1.)
            } else {
                v.parse::<f32>()
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        actual, expected,
        "original Before/AfterSkybox callback timeline"
    );
    let v = vm.invoke_static(fixture, ty, "PixelData", &[])?.unwrap();
    let pixels = vm
        .array_values(&v)?
        .iter()
        .map(f32_arg)
        .collect::<R<Vec<_>>>()?;
    let black = [0., 0., 0., 0.];
    let red = [1., 0., 0., 1.];
    let green = [0., 1., 0., 1.];
    assert_eq!(
        pixels,
        [black, black, red, red, red, red, green].concat(),
        "CPU color target bytes must actually change on Submit"
    );
    let err = vm
        .invoke_static(fixture, ty, "Expired", &[cam])
        .unwrap_err();
    assert!(
        err.to_string().contains("expired ScriptableRenderContext"),
        "{err}"
    );
    Ok(())
}

#[test]
#[ignore = "requires installed EC 2017 Mono and stock matrix command oracle"]
fn installed_ec_2017_srp_shadow_command_matrices_match_stock() -> anyhow::Result<()> {
    use crate::native::{bind, math::f32_arg, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/LegacyShadowCommandMatrices2017.cs");
    let out = std::env::temp_dir().join(format!(
        "crysirror-legacy-shadow-matrix-{}.dll",
        std::process::id()
    ));
    let compiled = std::process::Command::new("mcs")
        .args([
            "-sdk:4.5",
            "-target:library",
            &format!("-out:{}", out.display()),
            &format!("-r:{}", dir.join("UnityEngine.CoreModule.dll").display()),
            &format!("-r:{}", dir.join("UnityEngine.dll").display()),
        ])
        .arg(source)
        .status()?;
    anyhow::ensure!(
        compiled.success(),
        "could not compile stock command ABI fixture"
    );
    let bytes = fs::read(&out);
    fs::remove_file(&out)?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&bytes?)?;
    let e = session::empty_engine("2017.4.24f1", [1290, 683]);
    bind::install(&mut vm, &e);
    {
        let mut w = e.world()?;
        w.active_scene = w.new_scene("Matrix Fixture", "Matrix Fixture.unity", 0);
    }
    let go = bind::core::create_game_object(&e, &mut vm, None, "MatrixFixture", false)?;
    let camera_ty = vm.find_type(core, "UnityEngine.Camera")?;
    let cam = bind::core::add_component(&e, &mut vm, go, &camera_ty)?;
    let cam = e.world()?.wrapper(cam)?;
    let ty = "CryLegacyShadowMatrixFixture";
    vm.invoke_static(fixture, ty, "Configure", &[])?;
    for (switch, count, expected) in [
        (
            false,
            624,
            include_str!("../../../../../tests/fixtures/legacy-shadow-matrix-2017-retail.txt"),
        ),
        (
            true,
            816,
            include_str!(
                "../../../../../tests/fixtures/legacy-shadow-matrix-2017-target-retail.txt"
            ),
        ),
    ] {
        let managed = vm
            .invoke_static(
                fixture,
                ty,
                "Run",
                &[cam.clone(), Value::I32(i32::from(switch))],
            )?
            .unwrap();
        let got = vm
            .array_values(&managed)?
            .iter()
            .map(f32_arg)
            .collect::<R<Vec<_>>>()?;
        let mut fields = Vec::new();
        for line in expected.lines() {
            let mut split = line.split_whitespace();
            let tag = split.next().unwrap();
            let column = if matches!(tag, "requestView" | "requestProjection" | "otherView") {
                tag
            } else {
                split.next().unwrap()
            };
            for field in split {
                fields.push((tag, column, field.parse::<f32>()?));
            }
        }
        assert_eq!(got.len(), count);
        assert_eq!(got.len(), fields.len());
        let mut max = 0.0_f32;
        for (i, (x, (tag, field, y))) in got.into_iter().zip(fields).enumerate() {
            let error = (x - y).abs();
            max = max.max(error);
            assert!(
                error <= 3e-5_f32.max(y.abs() * 1e-6),
                "{tag}/{field} [{i}]: {x} != {y}"
            );
        }
        eprintln!(
            "2017 queued matrix state (target switch={switch}): {count} scalar fields, max {max}"
        );
    }
    assert!(e.gfx()?.srp.legacy2017.pending.is_empty());
    Ok(())
}
