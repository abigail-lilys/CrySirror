// SPDX-License-Identifier: MPL-2.0
//! Linux standalone strips SimulateTouch at the C# call site. Its private
//! relay nevertheless reaches an icall. NativeConditional("UNITY_EDITOR")
//! is on the relay. Confirm the icall independently of that attribute:
//! 6000.7.0f1 UnityPlayer.so (SHA256 09e8f6faaee63cbafecb2132d53a9f62c72d4e9ec8cbe6d5c8d477b6c4fa8d25)
//! has parallel name/entry tables at 0x30aea10/0x30aecc0. Slot 27 maps
//! 0x30aeae8 to 0x1cc1fb0. Only a stack canary check precedes ret at
//! 0x1cc1fce. Neither the Touch nor the frame's input state changes.
use super::{MethodKey, Runtime, Shared, TypeSig, Value, host, managed_utf16, matches_call};

const INPUT: &str = "UnityEngine.Input";
const TOUCH: &str = "UnityEngine.Touch";
const INJECTED: &str = "SimulateTouchInternal_Injected";

pub(super) fn install(vm: &mut Runtime, e: &Shared, asm: usize) {
    if e.build_target != Some(24) {
        return;
    }
    let (Ok(module), Ok(touch), Ok(input)) = (
        vm.assembly(asm),
        vm.find_type(asm, TOUCH),
        vm.find_type(asm, INPUT),
    ) else {
        return;
    };
    // The private native call is a single RET on these standalone
    // players (8ca4b0, 84e950, 7cb210). Also verify the relay is still
    // conditional on UNITY_EDITOR before accepting the two-operand ABI.
    // For 6000.0–6 this is a managed contract check only. The native
    // player check above is specific to 6000.7, not a mobile input test.
    let older = matches!(e.unity_version.as_str(), "2021.3.45f2" | "2022.3.62f3" | "2023.2.22f1");
    if older || e.unity_version.starts_with("6000.") {
        let Ok(relay) = vm.find_method(asm, INPUT, "SimulateTouchInternal", 2) else { return };
        if !module.custom_attributes_for(relay.token).any(|attr| {
            module.custom_attribute_type_name(attr).ok().as_deref()
                == Some("UnityEngine.Bindings.NativeConditionalAttribute")
                && attr.value.as_slice() == b"\x01\x00\x0cUNITY_EDITOR\x00\x00"
        }) {
            return;
        }
    } else {
        return;
    }
    let Ok(native) = vm.find_method(asm, INPUT, INJECTED, 2) else { return };
    let Ok(def) = module.method(native.token) else {
        return;
    };
    let params = [
        TypeSig::ByRef(Box::new(TypeSig::ValueType(touch.token))),
        TypeSig::I8,
    ];
    if def.name != INJECTED
        || def.owner != input.token
        || !matches_call(def, &params, &TypeSig::Void)
    {
        return;
    }
    vm.bind(
        MethodKey::new(
            INPUT,
            INJECTED,
            &["UnityEngine.Touch&", "System.Int64"],
            true,
        ),
        move |vm, args| {
            let [arg, Value::I64(_)] = args else {
                return Err(host("expected Touch& and Int64 for SimulateTouchInternal"));
            };
            managed_utf16::typed_referenced_value(vm, arg, &touch)?;
            // Player accepts the typed request but cannot publish editor input.
            Ok(None)
        },
    );
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR with original Linux Mono modules"]
fn original_player_simulate_touch_scope() -> anyhow::Result<()> {
    use crate::native::{bind, session::empty_engine_for_target};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{fs, path::PathBuf};
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.InputLegacyModule.dll"))?)?;
    let e = empty_engine_for_target(&version, [320, 180], Some(24));
    let wrong = empty_engine_for_target(&version, [320, 180], Some(19));
    install(&mut vm, &wrong, asm);
    assert!(!vm.has_any_binding(INPUT, INJECTED, 2, true));
    bind::install(&mut vm, &e);
    let entry = vm.find_method(asm, INPUT, "SimulateTouch", 1)?;
    let relay = vm.find_method(asm, INPUT, "SimulateTouchInternal", 2)?;
    let native = vm.find_method(asm, INPUT, INJECTED, 2)?;
    let module = vm.assembly(asm)?;
    let code = &module.method(entry.token)?.body.as_ref().unwrap().code;
    assert!(matches!(code.as_slice(), [0, 0x2a] | [0x2a]));
    let mut expected = vec![0x0f, 0, 0x03, 0x28];
    expected.extend(native.token.to_le_bytes());
    expected.push(0x2a);
    assert_eq!(
        module.method(relay.token)?.body.as_ref().unwrap().code,
        expected
    );
    assert!(module.custom_attributes_for(relay.token).any(|attr| {
        module.custom_attribute_type_name(attr).ok().as_deref()
            == Some("UnityEngine.Bindings.NativeConditionalAttribute")
            && attr.value.as_slice() == b"\x01\x00\x0cUNITY_EDITOR\x00\x00"
    }));
    let ty = vm.find_type(asm, TOUCH)?;
    let touch = vm.default_value(&ty)?;
    let array = vm.new_array(ty, vec![touch])?;
    let _root = vm.root(array)?;
    let slot = ManagedByRef::ArrayElement { array, index: 0 };
    let arg = Value::ByRef(slot.clone());
    bind::extras::put_fields(
        &mut vm,
        &arg,
        &[
            ("m_FingerId", Value::I32(7)),
            ("m_Pressure", Value::F32(0.75)),
        ],
    )?;
    let before = vm.read_byref(&slot)?;
    let pos = glam::Vec2::new(85., 31.);
    e.input()?.warp(pos);
    e.input()?.inject_button(1, true);
    assert_eq!(vm.invoke(entry, &[before.clone()])?, None);
    // Every tested module above has the editor-only relay and a stripped
    // public player method. Probe both private entries even on earlier 6.x.
    assert!(vm.has_any_binding(INPUT, INJECTED, 2, true));
    for stamp in [i64::MIN, 0, i64::MAX] {
        vm.invoke(relay.clone(), &[before.clone(), Value::I64(stamp)])?;
        vm.invoke(native.clone(), &[arg.clone(), Value::I64(stamp)])?;
        assert_eq!(vm.read_byref(&slot)?, before);
    }
    assert!(
        vm.invoke(native, &[Value::NativeInt(1), Value::I64(1)])
            .is_err()
    );
    assert_eq!(
        vm.invoke_static(asm, INPUT, "get_touchCount", &[])?,
        Some(Value::I32(0))
    );
    let touches = vm.invoke_static(asm, INPUT, "get_touches", &[])?.unwrap();
    assert!(vm.array_values(&touches)?.is_empty());
    let input = e.input()?;
    assert_eq!(input.mouse, pos);
    assert_eq!(input.buttons, [false, true, false]);
    assert_eq!(input.pressed, [false, true, false]);
    Ok(())
}
