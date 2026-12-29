// SPDX-License-Identifier: MPL-2.0
//! Linux CoreCLR emits managed stubs ending in a Cdecl calli through the
//! module's NativeFunctionPtrs table. Bind the exact leaf, keeping Unity's
//! public IL (including pending-exception tests) in the guest. Never call a
//! native address from a player assembly.
use super::{Runtime, Shared, Value};
use crysirror_dotnet::clr::{
    metadata::{Assembly, MethodDef, MethodSig, StandaloneSig, TypeSig},
    runtime::MethodKey,
};

pub(crate) const VERSION: &str = "7000.0.0b2";
// Linux CoreCLR support 60b2a45256de, Variations/coreclr/Managed.
const CORE: [u8; 16] = [
    0xd9, 0x40, 0xd4, 0x81, 0xd9, 0x13, 0x13, 0x4f, 0xae, 0x64, 0xb7, 0x6c, 0x27, 0x37, 0x0f, 0x7b,
];

/// A field name can occur more than once in a single native table. Keep
/// its FieldDef token, not just the spelling, for matching and inventories.
pub(crate) fn slot<'a>(asm: &'a Assembly, method: &MethodDef) -> Option<(u32, &'a MethodSig)> {
    let code = &method.body.as_ref()?.code;
    let tail = code.get(code.len().checked_sub(16)?..)?;
    if (tail[0], tail[5], tail[10], tail[14], tail[15]) != (0x7e, 0x7b, 0x29, 0x11, 0x2a) {
        return None;
    }
    let token = |i: usize| u32::from_le_bytes(tail[i..i + 4].try_into().unwrap());
    let base = asm.field(token(1)).ok()?;
    let entry = asm.field(token(6)).ok()?;
    let StandaloneSig::Method(sig) = asm
        .standalone_signatures
        .get(token(11).checked_sub(0x1100_0001)? as usize)?
    else {
        return None;
    };
    let owner = asm.type_name(base.owner).ok()?;
    (base.name == "_functionPtrs"
        && base.flags & 0x10 != 0
        && base.ty == TypeSig::I
        && entry.ty == TypeSig::I
        && entry.flags & 0x10 == 0
        && owner == format!("{}_BindingsFunctionPointers", asm.name.replace('.', "_"))
        && asm.type_name(entry.owner).ok()? == format!("{owner}+NativeFunctionPtrs"))
    .then_some((entry.token, sig))
}

const SCREEN: &str = "UnityEngine.Screen";
const APP: &str = "UnityEngine.Application";
const TIME: &str = "UnityEngine.Time";

const CURSOR: &str = "UnityEngine.Cursor";
const INPUT: &str = "UnityEngine.Input";
const QUAT: &str = "UnityEngine.Quaternion";
const RATIONAL: &str = "Unity.IntegerTime.RationalTime&";
const FLAG: &str = "System.Byte*";
const V2_REF: &str = "UnityEngine.Vector2&";
const V3_REF: &str = "UnityEngine.Vector3&";
const Q_REF: &str = "UnityEngine.Quaternion&";
const FLOAT: &str = "System.Single";
const BOOL: &str = "System.Boolean";
const INT: &str = "System.Int32";
const VOID: &str = "System.Void";
const LOCK: &str = "UnityEngine.CursorLockMode";
const INPUT_LEGACY: [u8; 16] = [
    0xd2, 0x0a, 0x09, 0xbf, 0xc3, 0x2a, 0x25, 0x4a, 0x8d, 0x3d, 0xf6, 0xa2, 0x39, 0x37, 0x42, 0xfe,
];

/// Parameter order in the *managed* stub. A byte flag precedes a struct
/// result, but follows the ordinary arguments of a scalar call.
fn shape(owner: &str, name: &str) -> Option<(&'static [&'static str], &'static str)> {
    Some(match (owner, name) {
        (SCREEN, "get_width" | "get_height") => (&[], INT),
        (APP, "get_targetFrameRate") | (TIME, "get_frameCount" | "get_renderedFrameCount") => {
            (&[FLAG], INT)
        }
        (APP, "set_targetFrameRate") => (&[INT, FLAG], VOID),
        (APP, "get_runInBackground")
        | (TIME, "get_inFixedTimeStep")
        | (CURSOR, "get_visible")
        | (INPUT, "get_anyKey" | "get_anyKeyDown") => (&[FLAG], BOOL),
        (APP, "set_runInBackground") | (CURSOR, "set_visible") => (&[BOOL, FLAG], VOID),
        (CURSOR, "get_lockState") => (&[FLAG], LOCK),
        (CURSOR, "set_lockState") => (&[LOCK, FLAG], VOID),
        (INPUT, "GetKeyInt" | "GetKeyUpInt" | "GetKeyDownInt") => {
            (&["UnityEngine.KeyCode", FLAG], BOOL)
        }
        (INPUT, "GetMouseButton" | "GetMouseButtonDown" | "GetMouseButtonUp") => {
            (&[INT, FLAG], BOOL)
        }
        (INPUT, "ResetInputAxes") => (&[FLAG], VOID),
        (INPUT, "get_mousePosition" | "get_mousePositionDelta") => (&[FLAG, V3_REF], VOID),
        (INPUT, "get_mouseScrollDelta") => (&[FLAG, V2_REF], VOID),
        (QUAT, "Internal_Inverse") => (&[Q_REF, Q_REF], VOID),
        (QUAT, "Internal_FromToRotation" | "Internal_LookRotation") => {
            (&[V3_REF, V3_REF, Q_REF], VOID)
        }
        (
            QUAT,
            "Internal_Slerp"
            | "Internal_SlerpUnclamped"
            | "Internal_Lerp"
            | "Internal_LerpUnclamped",
        ) => (&[Q_REF, Q_REF, FLOAT, Q_REF], VOID),
        (QUAT, "Internal_FromEulerRad") => (&[V3_REF, Q_REF], VOID),
        (QUAT, "Internal_ToEulerRad") => (&[Q_REF, V3_REF], VOID),
        (QUAT, "Internal_ToAxisAngleRad") => (&[Q_REF, V3_REF, "System.Single&"], VOID),
        (QUAT, "Internal_AngleAxis") => (&[FLOAT, V3_REF, Q_REF], VOID),
        (
            TIME,
            "get_timeAsDouble"
            | "get_unscaledTimeAsDouble"
            | "get_fixedTimeAsDouble"
            | "get_fixedUnscaledTimeAsDouble"
            | "get_timeSinceLevelLoadAsDouble"
            | "get_realtimeSinceStartupAsDouble",
        ) => (&[FLAG], "System.Double"),
        (
            TIME,
            "get_time"
            | "get_unscaledTime"
            | "get_fixedTime"
            | "get_fixedUnscaledTime"
            | "get_timeSinceLevelLoad"
            | "get_realtimeSinceStartup"
            | "get_deltaTime"
            | "get_fixedDeltaTime"
            | "get_fixedUnscaledDeltaTime"
            | "get_unscaledDeltaTime"
            | "get_maximumDeltaTime"
            | "get_timeScale",
        ) => (&[FLAG], FLOAT),
        (
            TIME,
            "set_timeScale"
            | "set_fixedDeltaTime"
            | "set_maximumDeltaTime"
            | "set_captureDeltaTime",
        ) => (&[FLOAT, FLAG], VOID),
        (TIME, "get_captureDeltaTime") => (&[FLAG], FLOAT),
        (TIME, "get_timeAsRational" | "get_captureDeltaTimeRational") => (&[FLAG, RATIONAL], VOID),
        (TIME, "set_captureDeltaTimeRational") => (&[RATIONAL, FLAG], VOID),
        _ => return None,
    })
}

fn matches_arg(asm: &Assembly, ty: &TypeSig, name: &str) -> bool {
    use TypeSig::*;
    match ty {
        Bool => name == BOOL,
        Void => name == VOID,
        R4 => name == FLOAT,
        R8 => name == "System.Double",
        I4 => name == INT,
        Ptr(t) => **t == U1 && name == FLAG,
        ValueType(token) => asm.type_name(*token).is_ok_and(|n| n == name),
        ByRef(t) => name
            .strip_suffix('&')
            .is_some_and(|inner| matches_arg(asm, t, inner)),
        _ => false,
    }
}

pub(crate) fn key(asm: &Assembly, owner: &str, m: &MethodDef) -> Option<MethodKey> {
    use TypeSig::*;
    let name = m.name.strip_suffix("_Injected")?;
    let (params, result) = shape(owner, name)?;
    let (field, call) = slot(asm, m)?;
    let sig = &m.signature;
    let body = m.body.as_ref()?;
    if !body.exception_clauses.is_empty()
        || m.flags & 0x2417 != 0x11
        || asm.field(field).ok()?.name != format!("{}_method_ptr", m.name)
        || asm.type_name(m.owner).ok()? != owner
        || sig.has_this
        || sig.generic_arity != 0
        || sig.explicit_this
        || sig.calling_convention != 0
        || sig.sentinel.is_some()
        || !matches_arg(asm, &sig.return_type, result)
        || sig.params.len() != params.len()
    {
        return None;
    }
    // Check every IL operand before the slot load and its Cdecl type.
    // Unity booleans are bytes. Struct references become native unsigned
    // addresses in calli, but the final Single& of ToAxisAngleRad stays &.
    let mut abi = sig.clone();
    abi.calling_convention = 1;
    if abi.return_type == Bool {
        abi.return_type = U1;
    }
    let mut code = &body.code[..body.code.len() - 16];
    for (i, (ty, expected)) in abi.params.iter_mut().zip(params).enumerate() {
        if !matches_arg(asm, ty, expected) {
            return None;
        }
        code = code.strip_prefix(&[0x02 + i as u8])?;
        if matches!(ty, Ptr(_) | ByRef(_)) {
            code = code.strip_prefix(&[0xd3])?;
        }
        match ty {
            Bool => *ty = U1,
            ByRef(t) if matches!(&**t, ValueType(_)) => *ty = U,
            _ => {}
        }
    }
    (code.is_empty() && call == &abi).then(|| MethodKey::new(owner, &m.name, params, true))
}

pub(crate) fn is_core(asm: &Assembly) -> bool {
    asm.module_name == "UnityEngine.CoreModule.dll" && asm.module_version_id == CORE
}

pub(crate) fn is_input(asm: &Assembly) -> bool {
    asm.module_name == "UnityEngine.InputLegacyModule.dll" && asm.module_version_id == INPUT_LEGACY
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != VERSION || e.build_target != Some(24) {
        return;
    }
    let mut keys = Vec::new();
    {
        let mut modules = vm
            .assemblies()
            .filter(|(_, a)| a.name == "UnityEngine.CoreModule");
        let Some((_, asm)) = modules.next() else {
            return;
        };
        if !is_core(asm) || modules.next().is_some() {
            return;
        }
        let mut inputs = vm
            .assemblies()
            .filter(|(_, a)| a.name == "UnityEngine.InputLegacyModule");
        let input = inputs
            .next()
            .map(|(_, a)| a)
            .filter(|a| is_input(a) && inputs.next().is_none());
        for owner in [SCREEN, APP, TIME, CURSOR, QUAT, INPUT] {
            let asm = if owner == INPUT {
                let Some(input) = input else { continue };
                input
            } else {
                asm
            };
            let Some(ty) = asm
                .type_def_by_name(owner)
                .and_then(|t| asm.type_def(t).ok())
            else {
                continue;
            };
            for m in ty.methods.iter().filter_map(|&t| asm.method(t).ok()) {
                if let Some(key) = key(asm, owner, m) {
                    keys.push(key);
                }
            }
        }
    }
    for key in keys {
        if vm.has_exact_binding(&key) {
            continue;
        }
        let name = key.name.strip_suffix("_Injected").unwrap();
        let pending = key.parameter_types.iter().position(|p| p == FLAG);
        let arity = key.parameter_types.len() - usize::from(pending.is_some());
        if key.type_name == TIME && name.ends_with("Rational") {
            // The shared Time handlers accept/return a managed RationalTime.
            // Unity 7 instead pins the input, or supplies a trailing result.
            let write = name.starts_with("set_");
            let Some(callback) = vm.named_callback(TIME, name, usize::from(write), true) else {
                continue;
            };
            vm.bind(key, move |vm, args| {
                vm.write_native(args[usize::from(write)].as_native_int()? as usize, &[0])?;
                if write {
                    let value = crate::native::math::deref(vm, &args[0])?;
                    return callback(vm, &[value]);
                }
                let answer = callback(vm, &[])?
                    .ok_or_else(|| crate::native::host("missing rational time"))?;
                crate::native::math::put(vm, &args[1], answer)?;
                Ok(None)
            });
            continue;
        }
        if key.type_name == TIME && name == "set_fixedDeltaTime" {
            // maximumDeltaTime cannot be less than the fixed step, even
            // if scripts change the step after the maximum.
            let e = e.clone();
            let Some(set) = vm.named_callback(TIME, name, 1, true) else {
                continue;
            };
            vm.bind(key, move |vm, args| {
                vm.write_native(args[1].as_native_int()? as usize, &[0])?;
                set(vm, &args[..1])?;
                let mut clock = e
                    .clock
                    .lock()
                    .map_err(|_| crate::native::host("Unity clock lock"))?;
                clock.maximum_delta = clock.maximum_delta.max(clock.fixed_delta);
                Ok(None)
            });
            continue;
        }
        if key.type_name == INPUT && name == "get_mousePositionDelta" {
            let e = e.clone();
            vm.bind(key, move |vm, args| {
                vm.write_native(args[0].as_native_int()? as usize, &[0])?;
                let [x, y] = e.input()?.mouse_motion();
                e.layouts
                    .put_vec3(vm, &args[1], glam::Vec3::new(x, y, 0.0))?;
                Ok(None)
            });
            continue;
        }
        let shared = match (key.type_name.as_str(), name) {
            (QUAT, "Internal_FromEulerRad" | "Internal_ToEulerRad" | "Internal_ToAxisAngleRad") => {
                &key.name
            }
            (QUAT, _) => key.name.strip_prefix("Internal_").unwrap_or(&key.name),
            (INPUT, "get_mousePosition" | "get_mouseScrollDelta") => &key.name,
            _ => name,
        };
        let callback = vm.named_callback(&key.type_name, shared, arity, true);
        // Double queries added after the original Mono Time surface should
        // never round through their single-precision counterparts.
        if key.type_name == TIME && name.ends_with("AsDouble") {
            let read: fn(&crate::native::Clock) -> f64 = match name {
                "get_timeAsDouble" => |c| c.current_time(),
                "get_unscaledTimeAsDouble" => |c| c.current_unscaled_time(),
                "get_fixedTimeAsDouble" => |c| c.fixed_time,
                "get_fixedUnscaledTimeAsDouble" => |c| c.fixed_unscaled_time,
                "get_timeSinceLevelLoadAsDouble" => |c| c.current_time() - c.level_load_time,
                "get_realtimeSinceStartupAsDouble" => |c| c.realtime,
                _ => continue,
            };
            let engine = e.clone();
            vm.bind(key, move |vm, args| {
                vm.write_native(args[0].as_native_int()? as usize, &[0])?;
                Ok(Some(Value::F64(read(&engine.clock()?))))
            });
        } else if let Some(callback) = callback {
            vm.bind(key, move |vm, args| {
                if let Some(i) = pending {
                    vm.write_native(args[i].as_native_int()? as usize, &[0])?;
                    if i == 0 {
                        return callback(vm, &args[1..]);
                    }
                }
                callback(vm, &args[..arity])
            });
        }
    }
}

#[cfg(test)]
mod tests;
