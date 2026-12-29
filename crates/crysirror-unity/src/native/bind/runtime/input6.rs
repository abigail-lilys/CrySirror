// SPDX-License-Identifier: MPL-2.0
//! Unity 6 legacy Input C# wrappers use a managed UTF-16 span. Keep the
//! Burst byte*/length controller query on the same frame state as managed input.
use super::key_code;
use crate::native::{
    Shared,
    bind::{managed_utf16, props::mono6::matches_call},
    host,
    math::boolean,
};
use crysirror_dotnet::clr::{Error, Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const MODULE: &str = "UnityEngine.InputLegacyModule";
const NAME: &str = "UnityEngine.Internal.InputUnsafeUtility";
const LIMIT: usize = 4096;

#[path = "input6_touch.rs"]
mod touch;

#[derive(Clone, Copy)]
enum Query {
    Key(Edge),
    Axis { raw: bool },
    Button(Edge),
}

#[derive(Clone, Copy)]
enum Edge {
    Held,
    Down,
    Up,
}

fn invalid_key(key: &str) -> Error {
    Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: format!("Input Key named: {key} is unknown"),
        stack_trace: Vec::new(),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(a) = vm
        .assemblies()
        .find(|(_, a)| a.name == MODULE)
        .map(|(a, _)| a)
    else {
        return;
    };
    touch::install(vm, e, a);
    if e.build_target == Some(24) && e.since(2020, 3) && !e.since(7000, 0) {
        install_controllers(vm, e, a);
    }
    if !e.unity_version.starts_with("6000.") {
        return;
    }
    for (method, query) in [
        ("GetKeyString_Injected", Query::Key(Edge::Held)),
        ("GetKeyDownString_Injected", Query::Key(Edge::Down)),
        ("GetKeyUpString_Injected", Query::Key(Edge::Up)),
        ("GetAxis_Injected", Query::Axis { raw: false }),
        ("GetAxisRaw_Injected", Query::Axis { raw: true }),
        ("GetButton_Injected", Query::Button(Edge::Held)),
        ("GetButtonDown_Injected", Query::Button(Edge::Down)),
        ("GetButtonUp_Injected", Query::Button(Edge::Up)),
    ] {
        let ret = match query {
            Query::Axis { .. } => TypeSig::R4,
            _ => TypeSig::Bool,
        };
        let Ok(m) = vm.find_method(a, NAME, method, 1) else {
            continue;
        };
        let Ok(def) = vm.assembly(a).and_then(|asm| asm.method(m.token)) else {
            continue;
        };
        let sig = def.signature.params[0].clone();
        if !matches_call(def, std::slice::from_ref(&sig), &ret) {
            continue;
        }
        let Some((_, span)) = managed_utf16::parameter(vm, a, &sig) else {
            continue;
        };
        let e = e.clone();
        vm.bind(
            MethodKey {
                type_name: NAME.into(),
                name: method.into(),
                is_static: true,
                parameter_types: vec![format!("{}&", managed_utf16::SPAN)],
            },
            move |vm, args| {
                let [arg] = args else {
                    return Err(host("wrong Unity input query arity"));
                };
                let text = managed_utf16::read(vm, arg, &span, LIMIT)?.unwrap_or_default();
                let input = e.input()?;
                match query {
                    Query::Key(edge) => {
                        // Unlike the legacy config parser, the original modern native key
                        // registry compares bytes without converting enum names or case.
                        let key = (!text.bytes().any(|b| b.is_ascii_uppercase()))
                            .then(|| key_code(&text))
                            .flatten()
                            .ok_or_else(|| invalid_key(&text))?;
                        let keys = match edge {
                            Edge::Held => &input.keys,
                            Edge::Down => &input.keys_down,
                            Edge::Up => &input.keys_up,
                        };
                        Ok(boolean(keys.contains(&key)))
                    }
                    Query::Axis { raw } => Ok(Some(Value::F32(
                        input.configured_axis_value(&text, raw).unwrap_or(0.0),
                    ))),
                    Query::Button(edge) => {
                        let edge = match edge {
                            Edge::Held => 0,
                            Edge::Down => 1,
                            Edge::Up => 2,
                        };
                        Ok(boolean(
                            input.configured_axis_button(&text, edge).unwrap_or(false),
                        ))
                    }
                }
            },
        );
    }
}

#[test]
#[ignore = "requires exact original Unity 6 Linux Mono assemblies"]
fn unity6_input_rejects_untyped_and_foreign_spans() -> anyhow::Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::path::PathBuf;

    let fixture = PathBuf::from(std::env::var("UNITY_INPUT_FIXTURE")?);
    let version = fixture.file_name().unwrap().to_str().unwrap();
    let dir = fixture.join("Smoke_Data/Managed");
    let e = crate::native::session::empty_engine(version, [1280, 720]);
    let mut vm = Runtime::with_game_config(Default::default());
    for file in [
        "Unity.Scripting.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.InputLegacyModule.dll",
    ] {
        let p = dir.join(file);
        if p.is_file() {
            vm.load_assembly(&std::fs::read(p)?)?;
        }
    }
    super::super::install(&mut vm, &e);
    e.input()?.receive(
        InputFrame {
            buttons_down: buttons::ENTER,
            ..Default::default()
        },
        720.0,
    );
    let asm = vm.assemblies().find(|(_, a)| a.name == MODULE).unwrap().0;
    let m = vm.find_method(asm, NAME, "GetKeyString_Injected", 1)?;
    let sig = vm.assembly(asm)?.method(m.token)?.signature.params[0].clone();
    let (_, ty) = managed_utf16::parameter(&mut vm, asm, &sig).unwrap();
    fn slot(
        vm: &mut Runtime,
        ty: crysirror_dotnet::clr::TypeHandle,
    ) -> anyhow::Result<(Value, crysirror_dotnet::clr::heap::RootedObject)> {
        let initial = vm.default_value(&ty)?;
        let array = vm.new_array(ty, vec![initial])?;
        let root = vm.root(array)?;
        Ok((
            Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }),
            root,
        ))
    }
    let (input, _root) = slot(&mut vm, ty)?;
    let owned = vm.allocate_domain_storage(12, 2)?;
    let mut foreign = Runtime::with_game_config(Default::default());
    let other = foreign.allocate_domain_storage(12, 2)?;
    let text = "return"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    vm.write_native(owned, &text)?;
    foreign.write_native(other, &text)?;
    for (begin, len, accept) in [
        (owned, 6, true),
        (other, 6, false),
        (owned, 7, false),
        (owned, -1, false),
        (1, 1, false),
        (1, 0, false), // ABI-valid empty name, native invalid key
    ] {
        crate::native::bind::extras::put_fields(
            &mut vm,
            &input,
            &[
                ("begin", Value::NativeInt(begin as isize)),
                ("length", Value::I32(len)),
            ],
        )?;
        let result = vm.invoke(m.clone(), &[input.clone()]);
        if accept {
            assert_eq!(result?, boolean(true));
        } else {
            assert!(
                result.is_err(),
                "invalid span or key silently accepted: {result:?}"
            );
        }
    }
    let wrong_type = vm.builtin("System.Int32");
    let (wrong, _root_wrong) = slot(&mut vm, wrong_type)?;
    assert!(vm.invoke(m.clone(), &[wrong]).is_err());
    assert!(vm.invoke(m, &[Value::NativeInt(owned as isize)]).is_err());
    Ok(())
}

// Linux player GetJoystickIsPreconfigured, 2020.3.49f1 1059400,
// 2021.3.45f2 e7ee20, 2022.3.62f3 e7ffb0 and 2023.2.22f1 ddcd50.
fn install_controllers(vm: &mut Runtime, e: &Shared, module: usize) {
    use crate::native::bind::native_entry;
    const QUERY: &str = "IsJoystickPreconfigured";
    for ty in ["UnityEngine.Input", NAME] {
        if native_entry(vm, module, ty, QUERY, 1).is_some_and(|s| s.params == [TypeSig::String]) {
            let engine = e.clone();
            vm.bind(MethodKey::new(ty, QUERY, &["System.String"], true), move |vm, a| {
                let name = crate::native::text(vm, &a[0])?;
                Ok(boolean(engine.input()?.tracking.named_controller(name.as_bytes())))
            });
        }
    }
    const INJECT: &str = "IsJoystickPreconfigured_Injected";
    if let Some(s) = native_entry(vm, module, NAME, INJECT, 1)
        && s.return_type == TypeSig::Bool
        && let Some((_, span)) = managed_utf16::parameter(vm, module, &s.params[0])
    {
        let engine = e.clone();
        vm.bind(MethodKey::new(NAME, INJECT, &["UnityEngine.Bindings.ManagedSpanWrapper&"], true),
            move |vm, a| {
                let name = managed_utf16::read(vm, &a[0], &span, LIMIT)?.unwrap_or_default();
                Ok(boolean(engine.input()?.tracking.named_controller(name.as_bytes())))
            });
    }
    // The unmanaged overload copies exactly joystickNameLen bytes before
    // adding a terminator (2022.3.62f3 850580). Never dereference host pointers.
    const BYTES: &str = "IsJoystickPreconfigured__Unmanaged";
    if native_entry(vm, module, NAME, BYTES, 2).is_some_and(|s|
        s.return_type == TypeSig::Bool && s.params == [TypeSig::Ptr(Box::new(TypeSig::U1)), TypeSig::I4]) {
        let engine = e.clone();
        vm.bind(MethodKey::new(NAME, BYTES, &["System.Byte*", "System.Int32"], true), move |vm, a| {
            let n = usize::try_from(a[1].as_i32()?).map_err(|_| host("negative joystick name length"))?;
            if n > LIMIT {
                return Err(host("joystick name exceeds player input limit"));
            }
            let bytes = if n == 0 {
                Vec::new()
            } else {
                let ptr = a[0].as_native_int()? as usize;
                vm.check_owned_guest_range(ptr, n)?;
                vm.read_native(ptr, n)?
            };
            Ok(boolean(engine.input()?.tracking.named_controller(&bytes)))
        });
    }
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION, Linux 2020.3–6000.7"]
fn original_preconfigured_controller_names() -> anyhow::Result<()> {
    use crate::native::{bind, session::empty_engine_for_target};
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "netstandard", "UnityEngine.SharedInternalsModule",
                 "UnityEngine.ScriptingModule", "UnityEngine.ManagedKernelModule", "UnityEngine.CoreModule"] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.InputLegacyModule.dll"))?)?;
    let e = empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    const PAD: &str = "パッド A";
    let check = |vm: &mut Runtime, s: &str| -> anyhow::Result<bool> {
        let name = Value::Object(vm.string(s)?);
        Ok(vm.invoke_static(asm, "UnityEngine.Input", "IsJoystickPreconfigured", &[name])?.unwrap().as_i32()? != 0)
    };
    assert!(!check(&mut vm, PAD)?);
    e.input()?.tracking.set_test_controller(Some(PAD));
    assert!(check(&mut vm, PAD)?);
    assert!(!check(&mut vm, "パッド a")?);
    assert!(!check(&mut vm, "パッド")?);
    if e.since(2022, 1) {
        let ptr = vm.allocate_domain_storage(PAD.len()+2, 8)?;
        vm.write_native(ptr, format!("{PAD}\0X").as_bytes())?;
        let raw = |vm: &mut Runtime, n| vm.invoke_static(asm, NAME, "IsJoystickPreconfigured__Unmanaged",
            &[Value::NativeInt(ptr as isize), Value::I32(n)]);
        for (n, yes) in [(PAD.len(), 1), (PAD.len()-1, 0), (PAD.len()+2, 1)] {
            assert_eq!(raw(&mut vm, n as i32)?, Some(Value::I32(yes)));
        }
        assert!(raw(&mut vm, -1).is_err());
        assert!(raw(&mut vm, i32::MAX).is_err());
        vm.release_domain_storage(ptr)?;
        assert!(raw(&mut vm, PAD.len() as i32).is_err());
    }
    e.input()?.tracking.set_test_controller(None);
    assert!(!check(&mut vm, PAD)?);
    Ok(())
}
