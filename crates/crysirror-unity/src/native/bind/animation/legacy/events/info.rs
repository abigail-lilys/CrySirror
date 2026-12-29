// SPDX-License-Identifier: MPL-2.0
//! AnimationEventInfo is byref-like. Only the callback owns a live event
//! view. Linux 6000.7 UnityPlayer.so 1bd0f70/1bd1040 read the strings,
//! 1bd1110 resolves a reference, and 1bd1220 reads the legacy sender.
use super::*;
use crate::native::bind::binding_spans::Allocator;

pub(super) const TYPE: &str = "UnityEngine.AnimationEventInfo";

pub(super) fn available(e: &Engine, vm: &Runtime) -> bool {
    vm.assemblies().any(|(_, m)| {
        m.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, m.module_version_id)
    }) && vm
        .assemblies()
        .any(|(id, m)| m.name == "UnityEngine.AnimationModule" && vm.find_type(id, TYPE).is_ok())
}

pub(super) struct Lease<'a>(&'a Engine, isize);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut a) = self.0.animators() {
            a.legacy.borrowed_events.remove(&self.1);
        }
    }
}

pub(super) fn lend<'a>(
    e: &'a Engine,
    vm: &mut Runtime,
    s: &State,
    event: &Event,
) -> R<(Value, Lease<'a>)> {
    let reference = parameter_object(e, vm, s, event)?;
    let object = e.world()?.try_id(&reference).unwrap_or(0);
    let id = {
        let mut a = e.animators()?;
        let r = &mut a.legacy;
        let id = r
            .next_event
            .checked_add(1)
            .ok_or_else(|| host("animation event identity exhausted"))?;
        r.next_event = id;
        r.borrowed_events.insert(
            id,
            native_event::Data {
                object,
                function: event.function.clone(),
                string: event.string.clone(),
                state: s.wrapper.clone(),
                ..Default::default()
            },
        );
        id
    };
    let lease = Lease(e, id);
    let value = crate::native::bind::text::make_struct(
        e,
        vm,
        TYPE,
        &[
            ("m_EventPtr", Value::NativeInt(id)),
            ("m_Time", Value::F32(event.time)),
            ("m_FloatParameter", Value::F32(event.float)),
            ("m_IntParameter", Value::I32(event.int)),
            ("m_MessageOptions", Value::I32(event.options)),
            ("m_Source", Value::I32(1)),
        ],
    )?;
    Ok((value, lease))
}

fn current(e: &Engine, v: &Value) -> R<native_event::Data> {
    let id = v.as_native_int()?;
    if id == 0 {
        return Ok(Default::default());
    }
    e.animators()?
        .legacy
        .borrowed_events
        .get(&id)
        .cloned()
        .ok_or_else(|| host("expired AnimationEventInfo"))
}

pub(in crate::native::bind::animation) fn install(vm: &mut Runtime, e: &Shared, spans: Allocator) {
    if !available(e, vm) {
        return;
    }
    for (name, function) in [
        ("GetStringParameterInternal_Injected", false),
        ("GetFunctionNameParameter_Injected", true),
    ] {
        let spans = spans.clone();
        let e = e.clone();
        vm.bind_named(TYPE, name, 2, true, move |vm, a| {
            let event = current(&e, &a[0])?;
            let s = if function {
                event.function
            } else {
                event.string
            };
            spans.write_string(vm, &a[1], &s)?;
            Ok(None)
        });
    }
    let engine = e.clone();
    vm.bind_named(
        TYPE,
        "GetObjectReferenceParameterInternal_Injected",
        1,
        true,
        move |vm, a| {
            let id = current(&engine, &a[0])?.object;
            let mut w = engine.world()?;
            let handle = if id != 0 && w.obj(id).is_ok() {
                w.marshal_handle(vm, id)?
            } else {
                0
            };
            Ok(Some(Value::NativeInt(handle)))
        },
    );
    let engine = e.clone();
    vm.bind_named(TYPE, "GetStateSenderInternal", 1, true, move |_, a| {
        let event = current(&engine, &a[0])?;
        Ok(Some(
            event
                .state
                .map_or(Value::Null, |s| Value::Object(s.object())),
        ))
    });
}

// Build from the workspace root (Roslyn csc.dll from the installed .NET 8 SDK):
// d=$UNITY_FRAMEWORK_DIR; export UNITY_ANIMATION_INFO_PROBE=$PWD/AnimationInfoProbe.dll
// dotnet "$CSC" -nologo -nostdlib -target:library -out:"$UNITY_ANIMATION_INFO_PROBE" \
//   -r:$d/mscorlib.dll -r:$d/netstandard.dll -r:$d/UnityEngine.CoreModule.dll \
//   -r:$d/UnityEngine.AnimationModule.dll crates/crysirror-unity/tools/AnimationInfoProbe.cs
#[test]
#[ignore = "requires original Linux 6000.5–7 modules and AnimationInfoProbe.dll"]
fn original_animation_event_info() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    let path = env::var("UNITY_ANIMATION_INFO_PROBE")?;
    let probe = vm.load_assembly(&fs::read(path)?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Dispatch", "Dispatch.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "actor", false)?;
    let animation = vm.find_type(asm, "UnityEngine.Animation")?;
    let owner = bind::core::add_component(&e, &mut vm, go, &animation)?;
    let receiver = vm.find_type(probe, "AnimationInfoProbe")?;
    let first = bind::core::add_component(&e, &mut vm, go, &receiver)?;
    let obj = e.world()?.wrapper(first)?.as_object()?;
    let clip = vm.find_type(asm, "UnityEngine.AnimationClip")?;
    let wrapper = vm.new_object(&clip)?;
    let mut fields = Fields::default();
    props::set_field(&mut fields, "m_Legacy", Field::Bool(true));
    let clip_id = bind::material::new_asset(&e, &mut vm, wrapper, 74, "actions", fields)?;
    let key = add(&e, &mut vm, owner, clip_id, "swing".into(), None)?;
    let state = e.animators()?.legacy.states[&key].clone();
    let mut event = Event {
        time: 0.25,
        function: "Receive".into(),
        string: "跳躍🌿".into(),
        float: -1.25,
        int: -87,
        object: PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: i64::from(clip_id),
        },
        options: 0,
    };
    send(&e, &mut vm, go, &state, &event)?;
    let read_text = |vm: &mut Runtime, key: &str| -> R<String> {
        let v = vm.get_field(obj, key)?;
        crate::native::text(vm, &v)
    };
    assert_eq!(read_text(&mut vm, "function")?, "Receive");
    assert_eq!(read_text(&mut vm, "text")?, "跳躍🌿");
    for (k, v) in [
        ("calls", Value::I32(1)),
        ("number", Value::I32(-87)),
        ("amount", Value::F32(-1.25)),
        ("time", Value::F32(0.25)),
        ("legacy", Value::I32(1)),
        ("animator", Value::I32(0)),
        ("target", Value::Object(wrapper)),
        (
            "sender",
            Value::Object(state.wrapper.as_ref().unwrap().object()),
        ),
    ] {
        assert_eq!(vm.get_field(obj, k)?, v, "{k}");
    }
    let expired = e.animators()?.legacy.next_event;
    assert!(e.animators()?.legacy.borrowed_events.is_empty());
    assert!(
        vm.invoke_static(
            asm,
            TYPE,
            "GetStateSenderInternal",
            &[Value::NativeInt(expired)]
        )
        .is_err()
    );
    assert_eq!(
        vm.invoke_static(asm, TYPE, "GetStateSenderInternal", &[Value::NativeInt(0)])?,
        Some(Value::Null)
    );
    event.function = "Reject".into();
    event.object = PPtr::default();
    event.string.clear();
    let error = send(&e, &mut vm, go, &state, &event).unwrap_err();
    assert!(
        error.to_string().contains("InvalidOperationException"),
        "{error}"
    );
    assert_eq!(vm.get_field(obj, "calls")?, Value::I32(2));
    assert_eq!(vm.get_field(obj, "target")?, Value::Null);
    assert_eq!(read_text(&mut vm, "text")?, "");
    assert!(e.animators()?.legacy.borrowed_events.is_empty());
    let next = bind::core::add_component(&e, &mut vm, go, &receiver)?;
    let victim = e.world()?.wrapper(next)?;
    let _keep = vm.root(victim.as_object()?)?;
    vm.set_field(obj, "victim", victim.clone())?;
    event.function = "RemoveNext".into();
    send(&e, &mut vm, go, &state, &event)?;
    assert_eq!(vm.get_field(obj, "calls")?, Value::I32(3));
    assert_eq!(vm.get_field(victim.as_object()?, "calls")?, Value::I32(0));
    assert!(e.world()?.try_id(&victim).is_none());
    assert!(e.animators()?.legacy.borrowed_events.is_empty());
    Ok(())
}
