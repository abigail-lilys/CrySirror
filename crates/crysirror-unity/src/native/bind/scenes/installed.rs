// SPDX-License-Identifier: MPL-2.0
use super::*;
use std::path::PathBuf;

fn installed_kks() -> Result<Live> {
    installed_mono("UNITY_KKS_DATA")
}

fn installed_mono(variable: &'static str) -> Result<Live> {
    let data = PathBuf::from(std::env::var_os(variable).context(variable)?);
    let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs =
        crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
    let client = ClientId(1);
    static CASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let case = CASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    vfs.register(client, "unity", &format!("addressables-{case}"))?;
    let config = Config {
        data_dir: data
            .file_name()
            .and_then(|n| n.to_str())
            .context("data directory name")?
            .to_owned(),
        backend: Backend::Mono,
        canvas: None,
    };
    let boot = prepare(config, vfs.storage(client)?, Cancellation::default())?;
    Live::start(boot, 0)
}

// Play opens an additive tutorial. The original callback looks up the scene
// after one yield, sets the requested page and wires the completion action.
#[test]
#[ignore = "requires UNITY_EC_DATA and an isolated UNITY_QA_STATE"]
fn installed_ec_play_passes_parameters_to_additive_scene() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    use crysirror_dotnet::clr::Value;
    let mut live = installed_mono("UNITY_EC_DATA")?;
    for n in 0..=315 {
        let held = if n == 235 { buttons::MOUSE_LEFT } else { 0 };
        let input = InputFrame { pointer_x: 437, pointer_y: 550, buttons_down: held, buttons_pressed: held };
        live.session.as_ref().context("session")?.engine.input()?.receive(input, 720.);
        live.update(n * 50).with_context(|| format!("Play update at frame {n}"))?;
    }
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "Tutorial2D.Tutorial2D")?;
    let object = {
        let world = e.world()?;
        world.objects.values().find(|o| o.ty == ty && matches!(&o.kind,
            crate::native::world::Kind::Script(s) if s.started))
            .context("no active tutorial after Play")?.wrapper.object()
    };
    for (getter, expected) in [("get_nowKind", 7), ("get_isAll", 0)] {
        let method = vm.find_method_by_signature(&ty, getter, &[])?;
        let actual = vm.invoke(method, &[Value::Object(object)])?;
        ensure!(actual == Some(Value::I32(expected)), "{getter}: {actual:?}");
    }
    ensure!(!vm.get_field(object, "onEndFunc")?.is_null(), "missing tutorial completion callback");
    Ok(())
}

#[test]
#[ignore = "set UNITY_KKS_DATA to the KKS Data directory and UNITY_QA_STATE to a scratch directory"]
fn installed_kks_addressables_complete() -> Result<()> {
    let mut live = installed_kks()?;
    // These six original InstantiateAsync completions move their results
    // into the persistent scene. The Manager completion requests Config.
    let required = [
        "Manager",
        "ExitDialog",
        "ConfirmDialog",
        "SaveLoad",
        "CapFileViewer",
        "ConfigScene",
    ];
    let mut roots = Vec::new();
    for frame in 1..=30 {
        let update = live.update(frame * 1000 / 60);
        let world = live
            .session
            .as_ref()
            .context("Mono session")?
            .engine
            .world()?;
        roots = world
            .persistent_roots
            .iter()
            .map(|id| world.obj(*id).map(|o| o.name.clone()))
            .collect::<Result<_, _>>()?;
        let output = update.with_context(|| format!("frame {frame}, persistent roots: {roots:?}"))?;
        ensure!(!output.contains("ProvideHandle is invalid"), "frame {frame}: {output}");
        if required.iter().all(|name| {
            roots.iter().any(|n: &String| {
                n.trim_end_matches("(Clone)")
                    .trim_matches(['[', ']'])
                    .eq_ignore_ascii_case(name)
            })
        }) {
            let cap = world.persistent_roots.iter().copied()
                .find(|&id| world.obj(id).is_ok_and(|o| o.name == "CapFileViewer(Clone)"))
                .context("capture viewer root")?;
            let group = crate::native::bind::ui::component(&world, cap, crate::native::bind::ui::CLASS_CANVAS_GROUP)
                .context("capture viewer CanvasGroup")?;
            ensure!(matches!(&world.obj(group)?.kind, crate::native::world::Kind::Component(c)
                if c.fields.bool("m_BlocksRaycasts") == Some(false)),
                "hidden capture viewer intercepts input after original initialization");
            return Ok(());
        }
    }
    bail!("missing completed startup prefabs; persistent roots were {roots:?}");
}

#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the original KKS player and isolated storage"]
fn installed_kks_config_slider_delivers_original_subscription() -> Result<()> {
    use crate::native::world::{Kind, PERSISTENT_SCENE};
    use crysirror_dotnet::clr::{TypeHandle, Value};

    let mut live = installed_kks()?;
    for frame in 1..=30 {
        live.update(frame * 1000 / 60).with_context(|| format!("KKS Config startup frame {frame}"))?;
        let e = &live.session.as_ref().context("Mono session")?.engine;
        let mut vm = live.domain.lock()?;
        let setting_ty = e.managed_type(&vm, "Config.GraphicSetting")?;
        let setting = {
            let w = e.world()?;
            w.objects.values().find_map(|o| {
                let Kind::Script(script) = &o.kind else { return None };
                (o.ty == setting_ty && w.go(script.go?).ok()?.scene == PERSISTENT_SCENE)
                    .then(|| o.wrapper.object())
            })
        };
        let Some(setting) = setting else { continue };
        let slider = vm.get_field(setting, "lineWidthSlider")?;
        let event = vm.get_field(slider.as_object()?, "m_OnValueChanged")?.as_object()?;
        let calls = vm.get_field(event, "m_Calls")?;
        if calls.is_null() { continue; }
        let listeners = vm.get_field(calls.as_object()?, "m_RuntimeCalls")?;
        if listeners.is_null() || vm.list_backing(listeners.as_object()?)?.1 == 0 { continue; }

        let config = e.managed_type(&vm, "Manager.Config")?;
        let data = vm.invoke_static(config.assembly, "Manager.Config", "get_GraphicData", &[])?
            .context("game graphic settings")?.as_object()?;
        let ui = e.managed_type(&vm, "UnityEngine.UI.Slider")?;
        let get = |vm: &mut crysirror_dotnet::clr::Runtime, name| -> Result<f32> {
            let method = vm.find_method_by_signature(&ui, name, &[])?;
            let Some(Value::F32(v)) = vm.invoke(method, std::slice::from_ref(&slider))? else { bail!("{name} returned no float") };
            Ok(v)
        };
        let min = get(&mut vm, "get_minValue")?;
        let max = get(&mut vm, "get_maxValue")?;
        ensure!(min < max, "invalid original Slider range");
        let set = vm.find_method_by_signature(&ui, "set_value", &[TypeHandle::builtin(12)])?;
        for target in [min, max, min] {
            vm.invoke(set.clone(), &[slider.clone(), Value::F32(target)])?;
            ensure!(vm.get_field(data, "lineWidth")? == Value::F32(target), "Slider did not update the original GraphicSystem");
        }
        return Ok(());
    }
    bail!("game never subscribed its graphics slider");
}

#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the 2019.4 original player"]
fn installed_kks_project_input_maps_return_and_horizontal_arrows() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    use crysirror_dotnet::clr::Value;
    let live = installed_kks()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Input")?;
    let submit = Value::Object(vm.string("Submit")?);
    let horizontal = Value::Object(vm.string("Horizontal")?);
    let call = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str, input: &Value| {
        vm.invoke_static(ty.assembly, "UnityEngine.Input", name, std::slice::from_ref(input))
    };
    let push = |held, edge| -> Result<()> {
        let mut i = e.input()?;
        i.receive(InputFrame { buttons_down: held, buttons_pressed: edge, ..Default::default() }, 720.);
        i.update_axes(1. / 60.);
        Ok(())
    };
    let keys = buttons::ENTER | buttons::RIGHT;
    push(keys, keys)?;
    ensure!(call(&mut vm, "GetButtonDown", &submit)? == Some(Value::I32(1)));
    ensure!(call(&mut vm, "GetAxisRaw", &horizontal)? == Some(Value::F32(1.)));
    let Some(Value::F32(v)) = call(&mut vm, "GetAxis", &horizontal)? else { bail!("GetAxis return") };
    ensure!(v > 0. && v < 1., "digital axis sensitivity {v}");
    push(keys, 0)?;
    ensure!(call(&mut vm, "GetButtonDown", &submit)? == Some(Value::I32(0)));
    ensure!(call(&mut vm, "GetButton", &submit)? == Some(Value::I32(1)));
    push(0, 0)?;
    ensure!(call(&mut vm, "GetButtonUp", &submit)? == Some(Value::I32(1)));
    ensure!(call(&mut vm, "GetAxisRaw", &horizontal)? == Some(Value::F32(0.)));
    Ok(())
}

fn kks_left_pointer(
    e: &crate::native::Engine,
    vm: &mut crysirror_dotnet::clr::Runtime,
) -> Result<crysirror_dotnet::clr::Value> {
    use crysirror_dotnet::clr::{TypeHandle, Value};
    let system = e.managed_type(vm, "UnityEngine.EventSystems.EventSystem")?;
    let current = vm.invoke_static(system.assembly, "UnityEngine.EventSystems.EventSystem", "get_current", &[])?
        .context("EventSystem.current")?;
    ensure!(!current.is_null(), "no original EventSystem.current");
    let module = vm.get_field(current.as_object()?, "m_CurrentInputModule")?;
    ensure!(!module.is_null(), "no current input module");
    let base = e.managed_type(vm, "UnityEngine.EventSystems.PointerInputModule")?;
    let get = vm.find_method_by_signature(&base, "GetLastPointerEventData", &[TypeHandle::builtin(8)])?;
    let data = vm.invoke(get, &[module, Value::I32(-1)])?.context("mouse data")?;
    ensure!(!data.is_null(), "no Unity left-pointer event");
    Ok(data)
}

#[test]
#[ignore = "UNITY_KKS_DATA and UNITY_QA_STATE point to the 2019.4 original title"]
fn installed_kks_title_event_system_hits_visible_config_button() -> Result<()> {
    use crysirror_core::service::InputFrame;
    use crysirror_dotnet::clr::Value;
    let mut live = installed_kks()?;
    // Drive the original scene loads, logo, title setup and fade. Use the
    // shipped EventSystem as the oracle for the hover target, not a host hit.
    for n in 0..=145 {
        let e = &live.session.as_ref().context("session")?.engine;
        let input = if n < 140 { InputFrame::default() } else {
            InputFrame { pointer_x: 640, pointer_y: 601, ..Default::default() }
        };
        e.input()?.receive(input, 720.);
        live.update(n * 50).with_context(|| format!("original update at {n}"))?;
    }
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let data = kks_left_pointer(e, &mut vm)?;
    let data_ty = e.managed_type(&vm, "UnityEngine.EventSystems.PointerEventData")?;
    let loc = vm.find_method_by_signature(&data_ty, "get_position", &[])?;
    let p = vm.invoke(loc, std::slice::from_ref(&data))?.context("pointer position")?;
    let point = e.layouts.vec2(&mut vm, &p)?;
    let enter = vm.find_method_by_signature(&data_ty, "get_pointerEnter", &[])?;
    let hovered = vm.invoke(enter, &[data])?.context("pointerEnter")?;
    let world = e.world()?;
    let path = world.try_id(&hovered).map(|id| world.path(id));
    if !path.as_deref().is_some_and(|s| s.contains("/Button Config")) {
        let gfx = e.gfx()?;
        let mut ancestor = world.try_id(&hovered);
        while let Some(go) = ancestor {
            for &id in &world.go(go)?.components {
                let object = world.obj(id)?;
                match &object.kind {
                    crate::native::world::Kind::Component(c) if matches!(object.class, 222..=225) => {
                        eprintln!("{} {} enabled={} flags={:?} order={:?} depth={:?}", world.path(go),
                            vm.type_name(&object.ty)?, c.enabled, c.fields, gfx.canvas_render_order.get(&id),
                            gfx.canvas_depths.get(&id));
                    },
                    crate::native::world::Kind::Script(s) => {
                        eprintln!("{} {} enabled={}", world.path(go), vm.type_name(&object.ty)?, s.enabled);
                    },
                    _ => {}
                }
            }
            ancestor = world.tr(world.transform_of(go)?)?.parent.map(|tr| world.tr(tr).map(|t| t.go)).transpose()?;
        }
    }
    ensure!(path.as_deref().is_some_and(|s| s.contains("/Button Config")), "pointer {point:?} hit {path:?}");
    drop(world);
    let config = e.managed_type(&vm, "ConfigScene")?;
    ensure!(vm.invoke_static(config.assembly, "ConfigScene", "get_active", &[])? == Some(Value::I32(0)),
        "original settings overlay already open");
    drop(vm);
    for n in 146..=153 {
        let held = if n == 146 { crysirror_core::service::buttons::MOUSE_LEFT } else { 0 };
        let input = InputFrame { pointer_x: 640, pointer_y: 601, buttons_down: held, buttons_pressed: held };
        live.session.as_ref().context("session")?.engine.input()?.receive(input, 720.);
        live.update(n * 50).with_context(|| format!("original click update at {n}"))?;
    }
    let mut vm = live.domain.lock()?;
    ensure!(vm.invoke_static(config.assembly, "ConfigScene", "get_active", &[])? == Some(Value::I32(1)),
        "title button did not activate the original settings overlay");
    Ok(())
}

// SceneFadeCanvas disables the Canvas during initialization. On re-enable
// the already active Graphics must register with the original GraphicRegistry.
// Verify the actual press target and destruction after release, without sending
// a synthetic Button.onClick or manually changing the Canvas.
fn kks_dismiss_tutorial(x: i32, y: i32, button: &str) -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let mut live = installed_kks()?;
    for n in 0..=320 {
        let held = if matches!(n, 146 | 270) { buttons::MOUSE_LEFT } else { 0 };
        let (px, py) = if n < 265 { (640, 424) } else { (x, y) };
        let input = if n < 140 {
            InputFrame::default()
        } else {
            InputFrame { pointer_x: px, pointer_y: py, buttons_down: held, buttons_pressed: held }
        };
        live.session.as_ref().context("session")?.engine.input()?.receive(input, 720.);
        live.update(n * 50).with_context(|| format!("{button} update at frame {n}"))?;
        if n != 270 { continue; }
        let e = &live.session.as_ref().context("session")?.engine;
        let mut vm = live.domain.lock()?;
        let data = kks_left_pointer(e, &mut vm)?;
        let ty = e.managed_type(&vm, "UnityEngine.EventSystems.PointerEventData")?;
        let press = vm.find_method_by_signature(&ty, "get_pointerPress", &[])?;
        let target = vm.invoke(press, &[data])?.context("press target")?;
        let world = e.world()?;
        let path = world.try_id(&target).map(|id| world.path(id));
        let expected = format!("TutorialDialog(Clone)/Panel/Image/{button}");
        ensure!(path.as_ref() == Some(&expected), "expected {expected}, got {path:?}");
    }
    let world = live.session.as_ref().context("session")?.engine.world()?;
    ensure!(!world.objects.values().any(|o| o.name == "TutorialDialog(Clone)"),
        "tutorial still present after clicking {button}");
    Ok(())
}

#[test]
#[ignore = "requires UNITY_KKS_DATA and an isolated UNITY_QA_STATE"]
fn installed_kks_tutorial_ok() -> Result<()> {
    kks_dismiss_tutorial(640, 447, "OK")
}

#[test]
#[ignore = "requires UNITY_KKS_DATA and an isolated UNITY_QA_STATE"]
fn installed_kks_tutorial_close() -> Result<()> {
    kks_dismiss_tutorial(853, 226, "CloseButton")
}

#[test]
#[ignore = "set UNITY_KKS_DATA and UNITY_QA_STATE for the Unity 2019.4 binding fixture"]
fn installed_kks_native_event_and_containers() -> Result<()> {
    use crysirror_dotnet::clr::Value;
    let live = installed_kks()?;
    let engine = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let event = engine.managed_type(&vm, "UnityEngine.Event")?;
    let mut invoke = |name: &str, arity: usize, args: &[Value]| -> Result<Option<Value>> {
        let method = vm.find_method(event.assembly, "UnityEngine.Event", name, arity)?;
        Ok(vm.invoke(method, args)?)
    };
    let first = invoke("Internal_Create", 1, &[Value::I32(7)])?.context("Event creation")?;
    let second = invoke("Internal_Copy", 1, std::slice::from_ref(&first))?.context("Event copy")?;
    ensure!(first != second);
    let a = vm.new_object(&event)?;
    let b = vm.new_object(&event)?;
    let _objects = [vm.root(a)?, vm.root(b)?];
    vm.set_field(a, "m_Ptr", first.clone())?;
    vm.set_field(b, "m_Ptr", second.clone())?;
    let get = vm.find_method(event.assembly, "UnityEngine.Event", "get_rawType", 0)?;
    let use_event = vm.find_method(event.assembly, "UnityEngine.Event", "Internal_Use", 0)?;
    let display = vm.find_method(event.assembly, "UnityEngine.Event", "get_displayIndex", 0)?;
    ensure!(vm.invoke(display, &[Value::Object(b)])? == Some(Value::I32(7)));
    vm.invoke(use_event, &[Value::Object(a)])?;
    ensure!(vm.invoke(get.clone(), &[Value::Object(a)])? == Some(Value::I32(12)));
    ensure!(vm.invoke(get, &[Value::Object(b)])? == Some(Value::I32(11)));
    let destroy = vm.find_method(event.assembly, "UnityEngine.Event", "Internal_Destroy", 1)?;
    vm.invoke(destroy.clone(), &[first])?;
    vm.invoke(destroy, &[second])?;

    let ty = "UnityEngine.Jobs.TransformAccessArray";
    let asm = engine.managed_type(&vm, ty)?.assembly;
    let h = vm
        .invoke_static(asm, ty, "Create", &[Value::I32(1), Value::I32(-1)])?
        .context("Transform array")?;
    let transform = engine.managed_type(&vm, "UnityEngine.Transform")?;
    let go = crate::native::bind::core::create_game_object(
        engine,
        &mut vm,
        None,
        "Transform fixture",
        false,
    )?;
    let tr = {
        let w = engine.world()?;
        w.wrapper(w.transform_of(go)?)?
    };
    let list = vm.new_array(transform, vec![Value::Null, tr.clone()])?;
    vm.invoke_static(asm, ty, "SetTransforms", &[h.clone(), Value::Object(list)])?;
    ensure!(
        vm.invoke_static(asm, ty, "GetCapacity", std::slice::from_ref(&h))? == Some(Value::I32(4))
    );
    vm.invoke_static(asm, ty, "RemoveAtSwapBack", &[h.clone(), Value::I32(0)])?;
    ensure!(vm.invoke_static(asm, ty, "GetTransform", &[h.clone(), Value::I32(0)])? == Some(tr));
    ensure!(
        vm.invoke_static(asm, ty, "GetLength", std::slice::from_ref(&h))? == Some(Value::I32(1))
    );
    vm.invoke_static(asm, ty, "SetTransforms", &[h.clone(), Value::Null])?;
    ensure!(
        vm.invoke_static(asm, ty, "GetLength", std::slice::from_ref(&h))? == Some(Value::I32(0))
    );
    vm.invoke_static(asm, ty, "DestroyTransformAccessArray", &[h])?;

    let ty = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    let asm = engine.managed_type(&vm, ty)?.assembly;
    let p = vm
        .invoke_static(
            asm,
            ty,
            "Malloc",
            &[Value::I64(8), Value::I32(4), Value::I32(4)],
        )?
        .context("Malloc")?;
    ensure!(p.as_native_int()? % 16 == 0);
    vm.invoke_static(
        asm,
        ty,
        "MemSet",
        &[p.clone(), Value::I32(42), Value::I64(8)],
    )?;
    let address = p.as_native_int()? as usize;
    ensure!(
        vm.read_domain_storage_value(address, &crysirror_dotnet::clr::TypeHandle::builtin(8))?
            == Value::I32(0x2a2a2a2a)
    );
    ensure!(vm.fill_guest_memory(address + 7, 0, 2).is_err());
    ensure!(
        vm.invoke_static(asm, ty, "Free", &[p.clone(), Value::I32(3)])
            .is_err()
    );
    vm.invoke_static(asm, ty, "Free", &[p, Value::I32(4)])?;
    ensure!(vm.fill_guest_memory(address, 0, 1).is_err());
    Ok(())
}

#[test]
#[ignore = "set UNITY_KKS_DATA and UNITY_QA_STATE for the Unity 2019.4 Mono job producer"]
fn installed_kks_transform_jobs_run_owned_data_in_dependency_order() -> Result<()> {
    let live = installed_kks()?;
    let engine = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let parent =
        crate::native::bind::core::create_game_object(engine, &mut vm, None, "job parent", false)?;
    let child =
        crate::native::bind::core::create_game_object(engine, &mut vm, None, "job child", false)?;
    let args = {
        let mut w = engine.world()?;
        let parent = w.transform_of(parent)?;
        let child = w.transform_of(child)?;
        w.set_parent(child, Some(parent), false)?;
        [w.wrapper(parent)?, w.wrapper(child)?]
    };
    let assembly = vm.load_assembly(include_bytes!(
        "../../../../tests/fixtures/TransformJobs.dll.bytes"
    ))?;
    let output = vm.invoke_static(assembly, "TransformJobs", "Run", &args)?;
    ensure!(
        output == Some(crysirror_dotnet::clr::Value::I32(1213)),
        "expected child world X=12 in the first job and 13 after its dependent, observed {output:?}"
    );
    Ok(())
}

#[test]
#[ignore = "set UNITY_KKS_DATA and UNITY_QA_STATE for Texture2D's original managed wrappers"]
fn installed_kks_apply_publishes_edits_and_releases_cpu_access() -> Result<()> {
    use crate::native::bind::material::{create_texture, pixels};
    use crysirror_dotnet::clr::Value;
    let live = installed_kks()?;
    let engine = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = engine.managed_type(&vm, "UnityEngine.Texture2D")?;
    let wrapper = Value::Object(vm.new_object(&ty)?);
    let id = create_texture(engine, &mut vm, &wrapper, 1, 2, 4)?;
    let script = vm.load_assembly(include_bytes!(
        "../../../../tests/fixtures/TransformJobs.dll.bytes"
    ))?;
    vm.invoke_static(
        script,
        "TextureEdits",
        "Paint",
        std::slice::from_ref(&wrapper),
    )?;
    ensure!(
        vm.invoke_static(
            script,
            "TextureEdits",
            "RedAtBottom",
            std::slice::from_ref(&wrapper)
        )? == Some(Value::I32(255))
    );
    ensure!(pixels(engine, id)?.context("presentation pixels")?.rgba[..] == [0; 8]);
    let apply = vm.find_method(ty.assembly, "UnityEngine.Texture2D", "Apply", 2)?;
    vm.invoke(apply, &[wrapper.clone(), Value::I32(0), Value::I32(1)])?;
    ensure!(
        pixels(engine, id)?.context("published pixels")?.rgba[..] == [0, 0, 255, 255, 255, 0, 0, 255]
    );
    let get = vm.find_method(ty.assembly, "UnityEngine.Texture2D", "get_isReadable", 0)?;
    ensure!(vm.invoke(get, std::slice::from_ref(&wrapper))? == Some(Value::I32(0)));
    let error = vm
        .invoke_static(script, "TextureEdits", "RedAtBottom", &[wrapper])
        .unwrap_err();
    ensure!(error.to_string().contains("not readable"), "{error}");
    Ok(())
}

#[test]
#[ignore = "set UNITY_KKS_DATA and UNITY_QA_STATE for the Unity 2019 uGUI stream wrappers"]
fn installed_kks_ui_triangle_stream_replaces_stale_channels_and_indices() -> Result<()> {
    let live = installed_kks()?;
    let mut vm = live.domain.lock()?;
    let script = vm.load_assembly(include_bytes!(
        "../../../../tests/fixtures/TransformJobs.dll.bytes"
    ))?;
    ensure!(vm.invoke_static(script, "UIVertexStreams", "Check", &[])? == Some(crysirror_dotnet::clr::Value::I32(0)));
    Ok(())
}

#[test]
#[ignore = "set UNITY_KKS_DATA and UNITY_QA_STATE for the installed Mono Stopwatch profile"]
fn installed_kks_stopwatch_uses_the_guest_frequency() -> Result<()> {
    let live = installed_kks()?;
    let mut vm = live.domain.lock()?;
    let script = vm.load_assembly(include_bytes!(
        "../../../../tests/fixtures/TransformJobs.dll.bytes"
    ))?;
    let mut read = |method| -> Result<i64> {
        Ok(vm.invoke_static(script, "MonotonicClock", method, &[])?.context("clock result")?.as_i64()?)
    };
    let frequency = read("Frequency")?;
    ensure!(frequency == 10_000_000);
    let before = std::time::Instant::now();
    let start = read("Now")?;
    std::thread::sleep(std::time::Duration::from_millis(10));
    let finish = read("Now")?;
    let upper = before.elapsed().as_secs_f64();
    let elapsed = (finish - start) as f64 / frequency as f64;
    ensure!(elapsed >= 0.009 && elapsed <= upper + 0.001, "elapsed {elapsed}s, wall interval {upper}s");
    Ok(())
}
