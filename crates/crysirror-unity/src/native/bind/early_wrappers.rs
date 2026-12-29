// SPDX-License-Identifier: MPL-2.0
//! Unity 1.x public methods are managed one-line relays to private static
//! InternalCalls (`Internal_*`), with the instance as an explicit first
//! argument. Shared handlers are registered under the later public or
//! `INTERNAL_*` names, so find the private call by reading that relay.
use super::{R, Runtime, Value};
use crysirror_dotnet::clr::{
    TypeHandle,
    metadata::{Assembly, MethodDef, TypeSig},
    value::ManagedByRef,
};

/// `ldarg.*` for every argument in order, `call` MethodDef, `ret`.
fn direct_call(code: &[u8], arguments: usize) -> Option<u32> {
    let mut rest = code;
    for index in 0..arguments {
        rest = match index {
            0..=3 => rest.strip_prefix(&[0x02 + index as u8])?,
            _ => rest.strip_prefix(&[0x0e, u8::try_from(index).ok()?])?,
        };
    }
    let &[0x28, lo, mid, hi, 0x06, 0x2a] = rest else {
        return None;
    };
    Some(u32::from_le_bytes([lo, mid, hi, 0x06]))
}

/// One private InternalCall behind a public 1.x method.
#[derive(Clone, Debug)]
pub(super) struct Relay {
    pub name: String,
    pub arity: usize,
    /// Set when the shared handler writes its result through a trailing
    /// byref while this framework returns the value type directly.
    pub out: Option<TypeHandle>,
}

/// Overloads that share a name and an argument count. The listed parameter
/// type is the one the shared handler implements; everything else with
/// several verified relays stays unbound.
fn selected_overload(owner: &str, name: &str) -> Option<&'static [&'static str]> {
    Some(match (owner, name) {
        ("UnityEngine.Random", "Range") => &["System.Single", "System.Single"],
        ("UnityEngine.Transform", "LookAt") => &["UnityEngine.Vector3", "UnityEngine.Vector3"],
        _ => return None,
    })
}

/// Same name and argument count, different contract from the shared handler.
fn different_contract(owner: &str, name: &str) -> bool {
    matches!((owner, name), ("UnityEngine.Component", "GetComponent"))
}

/// The callee of a public method which only forwards its arguments to a
/// private static InternalCall of the same class. An instance method passes
/// itself as the explicit first parameter.
pub(super) fn callee<'a>(asm: &'a Assembly, public: &MethodDef) -> Option<&'a MethodDef> {
    let sig = &public.signature;
    let body = public.body.as_ref()?;
    if sig.generic_arity != 0 || sig.explicit_this || sig.sentinel.is_some() || !body.exception_clauses.is_empty() {
        return None;
    }
    let arguments = sig.params.len() + usize::from(sig.has_this);
    let callee = asm.method(direct_call(&body.code, arguments)?).ok()?;
    let target = &callee.signature;
    let explicit = if sig.has_this {
        let (this, rest) = target.params.split_first()?;
        if !matches!(this, TypeSig::Class(token) if *token == public.owner) {
            return None;
        }
        rest
    } else {
        &target.params[..]
    };
    let valid = callee.owner == public.owner
        && callee.name.starts_with("Internal_")
        && explicit == sig.params.as_slice()
        && target.return_type == sig.return_type
        && !target.has_this
        && !target.explicit_this
        && target.generic_arity == 0
        && target.sentinel.is_none()
        && target.calling_convention == 0
        && callee.flags & 0x0410 == 0x10
        && callee.impl_flags & 0x1000 != 0
        && callee.impl_flags & 3 != 3
        && callee.body.is_none();
    valid.then_some(callee)
}

pub(super) fn public_name(handler: &str) -> (&str, bool) {
    if let Some(name) = handler.strip_prefix("INTERNAL_CALL_").or_else(|| handler.strip_prefix("INTERNAL_")) {
        return (name, true);
    }
    match handler.strip_suffix("_Injected") {
        Some(name) => (name, true),
        None => (handler, false),
    }
}

/// Private InternalCalls which `handler` implements in this framework.
/// `None` means the framework has no managed method of that shape, so the
/// caller keeps its ordinary registration.
pub(super) fn relays(vm: &mut Runtime, owner: &str, handler: &str, arity: usize, is_static: bool) -> Option<Vec<Relay>> {
    let (name, byref_form) = public_name(handler);
    let supplied = arity + usize::from(!is_static);
    let (module, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let ty = asm.type_def(vm.find_type(module, owner).ok()?.token).ok()?;
    let methods: Vec<&MethodDef> = ty.methods.iter().filter_map(|t| asm.method(*t).ok()).collect();
    let mut matched = Vec::new();
    for public in &methods {
        let sig = &public.signature;
        if public.name != name || public.flags & 7 != 6 || public.body.is_none() {
            continue;
        }
        let arguments = sig.params.len() + usize::from(sig.has_this);
        let out = byref_form && arguments + 1 == supplied && matches!(sig.return_type, TypeSig::ValueType(_));
        if out || arguments == supplied && (byref_form || sig.has_this != is_static) {
            matched.push((*public, out));
        }
    }
    if matched.is_empty() {
        return None;
    }
    if different_contract(owner, name) {
        return Some(Vec::new());
    }
    if matched.len() > 1 {
        let parameters = selected_overload(owner, name);
        matched.retain(|(m, _)| {
            parameters.is_some_and(|p| {
                m.signature.params.len() == p.len()
                    && m.signature.params.iter().zip(p).all(|(have, want)| match have {
                        TypeSig::Class(t) | TypeSig::ValueType(t) => asm.type_name(*t).is_ok_and(|n| n == *want),
                        TypeSig::String => *want == "System.String",
                        TypeSig::I4 => *want == "System.Int32",
                        TypeSig::R4 => *want == "System.Single",
                        _ => false,
                    })
            })
        });
        if matched.len() != 1 {
            return Some(Vec::new());
        }
    }
    let (public, out) = matched[0];
    let Some(target) = callee(asm, public) else {
        // Real managed logic in front of the native call: running it is the
        // original behavior, but a value handler may still replace it whole.
        return None;
    };
    // The host binds by name and argument count, so both must be unique.
    let unique = methods
        .iter()
        .filter(|m| m.name == target.name && m.signature.params.len() == target.signature.params.len())
        .count()
        == 1;
    if !unique {
        return Some(Vec::new());
    }
    let relay = (target.name.clone(), target.signature.params.len(), target.signature.return_type.clone());
    let out = if out { Some(vm.signature_type(module, &relay.2, &[], &[]).ok()?) } else { None };
    Some(vec![Relay { name: relay.0, arity: relay.1, out }])
}

/// The InternalCall behind one non-overloaded public static method.
pub(super) fn target(vm: &Runtime, owner: &str, name: &str, arity: usize) -> Option<String> {
    let (module, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let public = asm.method(vm.find_method(module, owner, name, arity).ok()?.token).ok()?;
    if public.signature.has_this {
        return None;
    }
    callee(asm, public).map(|m| m.name.clone())
}

/// Run a trailing-byref handler and return what it wrote.
pub(super) fn call_with_out(
    vm: &mut Runtime,
    ty: &TypeHandle,
    args: &[Value],
    f: impl FnOnce(&mut Runtime, &[Value]) -> R<Option<Value>>,
) -> R<Option<Value>> {
    let initial = vm.default_value(ty)?;
    let boxed = vm.box_value(initial, ty)?.as_object()?;
    let _root = vm.root(boxed)?;
    let out = ManagedByRef::Boxed(boxed);
    let mut all = args.to_vec();
    all.push(Value::ByRef(out.clone()));
    f(vm, &all)?;
    vm.read_byref(&out).map(Some)
}

#[test]
fn only_simple_methoddef_relays_are_accepted() {
    assert_eq!(direct_call(&[2, 40, 3, 2, 1, 6, 42], 1), Some(0x06010203));
    assert_eq!(direct_call(&[40, 3, 2, 1, 6, 42], 0), Some(0x06010203));
    for bytes in [
        &[2, 40, 3, 2, 1, 6, 42][..],
        &[40, 3, 2, 1, 10, 42],
        &[40, 3, 2, 1, 6, 0, 42],
    ] {
        assert_eq!(direct_call(bytes, 0), None);
    }
    assert_eq!(direct_call(&[40, 3, 2, 1, 6, 42], 1), None);
    assert_eq!(direct_call(&[2, 3, 4, 5, 14, 4, 40, 3, 2, 1, 6, 42], 5), Some(0x06010203));
    // Arguments out of order are not a relay.
    assert_eq!(direct_call(&[3, 2, 40, 3, 2, 1, 6, 42], 2), None);
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original Unity 1.x desktop framework"]
fn original_early_wrappers() -> anyhow::Result<()> {
    use crate::native::session;
    const TIME: &str = "UnityEngine.Time";
    const SCREEN: &str = "UnityEngine.Screen";
    const APP: &str = "UnityEngine.Application";
    const INPUT: &str = "UnityEngine.Input";
    use crysirror_core::service::{InputFrame, buttons};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let id = vm.load_assembly(&fs::read(dir.join("UnityEngine.dll"))?)?;
    let version = env::var("UNITY_FRAMEWORK_VERSION").unwrap_or_else(|_| "1.6.2".into());
    let first = version == "1.2.2";
    let e = session::empty_engine(&version, [817, 491]);
    super::install(&mut vm, &e);
    let check = |vm: &mut Runtime,
                 owner: &str,
                 name: &str,
                 args: &[Value],
                 expected: Option<Value>|
     -> anyhow::Result<()> {
        let private = relays(vm, owner, name, args.len(), true)
            .and_then(|r| r.first().cloned())
            .unwrap_or_else(|| panic!("missing direct relay {owner}.{name}"))
            .name;
        assert!(
            vm.has_named_binding(owner, &private, args.len(), true),
            "{private}"
        );
        assert!(
            !vm.has_named_binding(owner, name, args.len(), true),
            "IL shadowed for {name}"
        );
        assert_eq!(vm.invoke_static(id, owner, name, args)?, expected, "{name}");
        Ok(())
    };
    {
        let mut c = e.clock.lock().unwrap();
        c.time = 17.25;
        c.fixed_time = 7.75;
        c.level_load_time = 2.0;
        c.realtime = 19.5;
        c.delta = 0.125;
        c.frame = 91;
    }
    for (name, value) in [
        ("get_time", 17.25),
        ("get_timeSinceLevelLoad", 15.25),
        ("get_fixedTime", 7.75),
        ("get_realtimeSinceStartup", 19.5),
        ("get_deltaTime", 0.125),
    ] {
        check(&mut vm, TIME, name, &[], Some(Value::F32(value)))?;
    }
    check(&mut vm, TIME, "get_frameCount", &[], Some(Value::I32(91)))?;
    for (owner, property, value) in [
        (TIME, "timeScale", Value::F32(0.75)),
        (TIME, "fixedDeltaTime", Value::F32(0.03125)),
        (TIME, "captureFramerate", Value::I32(25)),
        (SCREEN, "fullScreen", Value::I32(1)),
        (APP, "runInBackground", Value::I32(1)),
    ] {
        check(
            &mut vm,
            owner,
            &format!("set_{property}"),
            std::slice::from_ref(&value),
            None,
        )?;
        check(&mut vm, owner, &format!("get_{property}"), &[], Some(value))?;
    }
    e.clock.lock().unwrap().in_fixed = true;
    check(
        &mut vm,
        TIME,
        "get_deltaTime",
        &[],
        Some(Value::F32(0.03125)),
    )?;
    check(&mut vm, TIME, "get_time", &[], Some(Value::F32(7.75)))?;
    assert_eq!(e.clock()?.capture_delta, 0.04);
    check(&mut vm, SCREEN, "get_width", &[], Some(Value::I32(817)))?;
    check(&mut vm, SCREEN, "get_height", &[], Some(Value::I32(491)))?;
    check(&mut vm, APP, "get_isPlaying", &[], Some(Value::I32(1)))?;
    e.input()?.text = "ABC".into();
    let input = vm
        .invoke_static(id, INPUT, "get_inputString", &[])?
        .unwrap();
    assert_eq!(crate::native::text(&vm, &input)?, "ABC");
    assert!(!vm.has_named_binding(INPUT, "get_inputString", 0, true));
    check(&mut vm, APP, "Quit", &[], None)?;
    assert!(e.settings()?.quit_requested);
    if first {
        assert!(vm.find_method(id, APP, "CancelQuit", 0).is_err());
    } else {
        check(&mut vm, APP, "CancelQuit", &[], None)?;
        assert!(!e.settings()?.quit_requested);
    }
    let mask = buttons::MOUSE_LEFT | buttons::ESCAPE;
    for (down, pressed, released) in [
        (true, true, false),
        (true, false, false),
        (false, false, true),
    ] {
        e.input()?.receive(
            InputFrame {
                buttons_down: if down { mask } else { 0 },
                buttons_pressed: if pressed { mask } else { 0 },
                ..Default::default()
            },
            491.0,
        );
        for (suffix, value) in [("", down), ("Down", pressed), ("Up", released)] {
            if first && suffix == "Up" {
                assert!(vm.find_method(id, INPUT, "GetKeyUp", 1).is_err());
                assert!(vm.find_method(id, INPUT, "GetMouseButtonUp", 1).is_err());
                continue;
            }
            let expected = Some(Value::I32(i32::from(value)));
            let arg = Value::Object(vm.string("escape")?);
            check(
                &mut vm,
                INPUT,
                &format!("GetKey{suffix}"),
                &[arg],
                expected.clone(),
            )?;
            check(
                &mut vm,
                INPUT,
                &format!("GetMouseButton{suffix}"),
                &[Value::I32(0)],
                expected.clone(),
            )?;
            if suffix != "Up" {
                check(
                    &mut vm,
                    INPUT,
                    &format!("get_anyKey{suffix}"),
                    &[],
                    expected,
                )?;
            }
        }
    }
    Ok(())
}
