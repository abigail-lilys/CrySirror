// SPDX-License-Identifier: MPL-2.0
//! Value and asset calls whose operands changed between releases.
use super::*;
use crate::native::bind::early_wrappers::call_with_out;
use crysirror_dotnet::clr::{TypeHandle, metadata::TypeSig, value::ManagedByRef};

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    rotations(vm, e);
    preferences(vm, e);
    terrain(vm, e);
    objects(vm, e);
    clips(vm, e);
    text(vm, e);
    graphics(vm, e);
    picking(vm, e);
}

/// Serve `old`, which returns the struct `new` writes through its last
/// operand.
fn alias_out(vm: &mut Runtime, e: &Shared, old: Call, new: Call, result: &str) {
    let (ty, name, arity, is_static) = old;
    if vm.has_any_binding(ty, name, arity, is_static) {
        return;
    }
    let Some(shared) = vm.named_callback(new.0, new.1, new.2, new.3) else { return };
    let Ok(result) = e.managed_type(vm, result) else { return };
    on(vm, e, ty, &[name], arity, is_static, move |_, vm, a| call_with_out(vm, &result, a, |vm, a| shared(vm, a)));
}

/// 1.x converts degrees in C#; `EulerRotation` and `EulerAngles` are two
/// names of the radian call 2.0 renamed `Internal_FromEulerRad`.
fn rotations(vm: &mut Runtime, e: &Shared) {
    const Q: &str = "UnityEngine.Quaternion";
    const V: &str = "UnityEngine.Vector3";
    for old in ["Internal_EulerAnglesCustom", "Internal_EulerRotationCustom"] {
        alias_out(vm, e, (Q, old, 1, STATIC), (Q, "INTERNAL_CALL_Internal_FromEulerRad", 2, STATIC), Q);
    }
    for old in ["Internal_ToEulerAnglesCustom", "Internal_ToEulerCustom"] {
        alias_out(vm, e, (Q, old, 1, STATIC), (Q, "INTERNAL_CALL_Internal_ToEulerRad", 2, STATIC), V);
    }
    alias(vm, e, (Q, "Internal_ToAxisAngle", 3, STATIC), (Q, "INTERNAL_CALL_Internal_ToAxisAngleRad", 3, STATIC), same);
    const T: &str = "UnityEngine.Transform";
    alias(vm, e, (T, "Internal_CUSTOM_LookAt", 3, STATIC), (T, "INTERNAL_CALL_LookAt", 3, STATIC), same);
    // Before rotation orders (5.4) the order was always the default ZXY.
    let (get, set) = (vm.named_callback(T, "INTERNAL_CALL_GetLocalEulerAngles", 3, STATIC), vm.named_callback(T, "INTERNAL_CALL_SetLocalEulerAngles", 3, STATIC));
    if let (Some(get), Some(set)) = (get, set) {
        on(vm, e, T, &["INTERNAL_get_localEulerAngles"], 1, INSTANCE, move |_, vm, a| get(vm, &[a[0].clone(), Value::I32(4), a[1].clone()]));
        on(vm, e, T, &["INTERNAL_set_localEulerAngles"], 1, INSTANCE, move |_, vm, a| set(vm, &[a[0].clone(), a[1].clone(), Value::I32(4)]));
    }
    const R: &str = "UnityEngine.Random";
    alias(vm, e, (R, "Internal_RandomRangeInt", 2, STATIC), (R, "RandomRangeInt", 2, STATIC), same);
    alias(vm, e, (R, "Internal_RangeCustom", 2, STATIC), (R, "Range", 2, STATIC), same);
}

fn preferences(vm: &mut Runtime, e: &Shared) {
    const P: &str = "UnityEngine.PlayerPrefs";
    for (old, new) in [("Internal_GetFloatCustom", "GetFloat"), ("Internal_GetIntCustom", "GetInt"), ("Internal_GetStringCustom", "GetString")] {
        alias(vm, e, (P, old, 2, STATIC), (P, new, 2, STATIC), same);
    }
    for (kind, new) in [("Int", "TrySetInt"), ("Float", "TrySetFloat"), ("String", "TrySetSetString")] {
        let Some(set) = vm.named_callback(P, new, 2, STATIC) else { continue };
        on(vm, e, P, &[&format!("Internal_Set{kind}Custom")], 2, STATIC, move |_, vm, a| {
            set(vm, a)?;
            Ok(None)
        });
    }
}

fn terrain(vm: &mut Runtime, e: &Shared) {
    const TD: &str = "UnityEngine.TerrainData";
    const TREE: &str = "UnityEngine.TreeInstance";
    alias(vm, e, (TD, ".ctor", 0, INSTANCE), (TD, "Internal_Create", 1, STATIC), same);
    for (old, new, arity) in [
        ("GetHeights", "Internal_GetHeights", 4),
        ("GetAlphamaps", "Internal_GetAlphamaps", 4),
        ("get_treeInstances", "Internal_GetTreeInstances", 0),
        ("set_treeInstances", "Internal_SetTreeInstances", 1),
    ] {
        alias(vm, e, (TD, old, arity, INSTANCE), (TD, new, arity, INSTANCE), same);
    }
    alias(vm, e, (TD, "INTERNAL_CALL_GetTreeInstance", 3, STATIC), (TD, "Internal_GetTreeInstance_Injected", 2, INSTANCE), same);
    alias_out(vm, e, (TD, "GetTreeInstance", 1, INSTANCE), (TD, "Internal_GetTreeInstance_Injected", 2, INSTANCE), TREE);
    // The setter later received the patch count its C# caller computed.
    alias(vm, e, (TD, "SetDetailResolution", 2, INSTANCE), (TD, "Internal_SetDetailResolution", 2, INSTANCE), |a| {
        if let (Ok(resolution), Ok(per_patch)) = (a[1].as_i32(), a[2].as_i32()) {
            a[1] = Value::I32(resolution / per_patch.max(1));
        }
    });
    if let Some(trees) = vm.named_callback(TD, "Internal_GetTreeInstances", 0, INSTANCE) {
        on(vm, e, TD, &["HasTreeInstances"], 0, INSTANCE, move |_, vm, a| {
            let all = trees(vm, a)?.unwrap_or(Value::Null);
            Ok(boolean(!all.is_null() && !vm.array_values(&all)?.is_empty()))
        });
    }
    // `BoundaryValueType` gathers these limits under one call from 2017.
    if let Some(limit) = vm.named_callback(TD, "GetBoundaryValue", 1, STATIC) {
        for (name, index) in [
            ("MaximumResolution", 0), ("MinimumDetailResolutionPerPatch", 1), ("MaximumDetailResolutionPerPatch", 2), ("MaximumDetailPatchCount", 3),
            ("MinimumAlphamapResolution", 5), ("MaximumAlphamapResolution", 6), ("MinimumBaseMapResolution", 7), ("MaximumBaseMapResolution", 8),
        ] {
            let limit = limit.clone();
            on(vm, e, TD, &[&format!("Internal_Get{name}")], 0, STATIC, move |_, vm, _| limit(vm, &[Value::I32(index)]));
        }
    }
}

fn objects(vm: &mut Runtime, e: &Shared) {
    const O: &str = "UnityEngine.Object";
    // The 1.x equality operators: a destroyed object equals null.
    on(vm, e, O, &["Internal_CompareBaseObjects"], 2, STATIC, |e, _, a| {
        let w = e.world()?;
        Ok(boolean(w.try_id(&a[0]) == w.try_id(&a[1])))
    });
    const GO: &str = "UnityEngine.GameObject";
    alias(vm, e, (GO, "Internal_GetComponentString", 2, STATIC), (GO, "GetComponentByName", 1, INSTANCE), same);
    // 5.x kept two operands, dropping the search options 4.6 always passes
    // as (element type = search type, not recursive, include inactive).
    const C: &str = "UnityEngine.Component";
    if let Some(list) = vm.named_callback(C, "GetComponentsForListInternal", 2, INSTANCE) {
        on(vm, e, C, &["GetComponentsForListInternal"], 5, INSTANCE, move |_, vm, a| {
            if bool_arg(&a[3])? {
                return Err(crate::native::host("recursive GetComponentsForListInternal"));
            }
            list(vm, &[a[0].clone(), a[1].clone(), a[5].clone()])
        });
    }
    // The element type only names the caller's list; 5.0 replaced it with
    // the array-return flag, false for a list.
    alias(vm, e, (GO, "GetComponentsForListInternal", 6, INSTANCE), (GO, "GetComponentsInternal", 6, INSTANCE), |a| a[2] = Value::I32(0));
    const W: &str = "UnityEngine.WebCamTexture";
    alias(vm, e, (W, "Internal_CreateWebCamTexture", 4, INSTANCE), (W, "Internal_CreateWebCamTexture", 5, STATIC), same);
    const RES: &str = "UnityEngine.Resources";
    let hide = vm.named_callback(O, "set_hideFlags", 1, INSTANCE);
    if let (Some(find), Some(hide)) = (vm.named_callback(RES, "GetBuiltinResource", 2, STATIC), hide) {
        on(vm, e, RES, &["GetBuiltinResource"], 3, STATIC, move |_, vm, a| {
            let found = find(vm, &a[..2])?.unwrap_or(Value::Null);
            if !found.is_null() {
                hide(vm, &[found.clone(), a[2].clone()])?;
            }
            Ok(Some(found))
        });
    }
    // Mesh.CombineMeshes and AnimationInfo.clip keep an instance ID and
    // resolve it on access.
    for (owner, name, class) in [("UnityEngine.CombineInstance", "InternalGetMesh", 43), ("UnityEngine.CombineInstanceHelper", "GetMesh", 43)] {
        let is_static = owner.ends_with("Helper");
        on(vm, e, owner, &[name], 1, is_static, move |e, _, a| {
            let id = a.last().map(Value::as_i32).transpose()?.unwrap_or(0);
            let w = e.world()?;
            let found = w.objects.get(&id).filter(|o| o.class == class).map(|_| id);
            Ok(Some(w.wrapper_opt(found)))
        });
    }
}

fn clips(vm: &mut Runtime, e: &Shared) {
    const A: &str = "UnityEngine.Animator";
    // 5.6 added the transition's own start time after four operands.
    for name in ["CrossFade", "CrossFadeInFixedTime"] {
        alias(vm, e, (A, name, 4, INSTANCE), (A, name, 5, INSTANCE), |a| a.push(Value::F32(0.0)));
    }
    const INFO: &str = "UnityEngine.AnimationInfo";
    alias(vm, e, (INFO, "ClipInstanceToScriptingObject", 1, STATIC), ("UnityEngine.AnimatorClipInfo", "ClipInstanceToScriptingObject", 1, STATIC), same);
}

/// A boxed `uint` the shared call reports its error through.
fn error_slot(vm: &mut Runtime) -> crate::native::R<(Value, crysirror_dotnet::clr::heap::RootedObject)> {
    let uint = TypeHandle::builtin(9);
    let boxed = vm.box_value(Value::I32(0), &uint)?.as_object()?;
    Ok((Value::ByRef(ManagedByRef::Boxed(boxed)), vm.root(boxed)?))
}

fn text(vm: &mut Runtime, e: &Shared) {
    const TG: &str = "UnityEngine.TextGenerator";
    const NAME: &str = "INTERNAL_CALL_Populate_Internal_cpp";
    let Some(populate) = vm.named_callback(TG, NAME, 23, STATIC) else { return };
    // 5.0 has no scale factor, 5.3 appended alignByGeometry, 5.5 the error.
    for arity in [20usize, 21, 22] {
        let populate = populate.clone();
        on(vm, e, TG, &[NAME], arity, STATIC, move |_, vm, a| {
            let mut args = a.to_vec();
            if arity == 20 {
                args.insert(5, Value::F32(1.0));
            }
            if arity < 22 {
                args.push(Value::I32(0));
            }
            let (slot, _root) = error_slot(vm)?;
            args.push(slot);
            populate(vm, &args)
        });
    }
    const H: &str = "UnityEngine.Hash128";
    if let Some(string) = vm.named_callback(H, "Internal_Hash128ToString_Injected", 1, STATIC) {
        // The only release range where this public name is an internal call.
        if super::native_entry(vm, super::engine_module(vm), H, "ToString", 0).is_some() {
            on(vm, e, H, &["ToString"], 0, INSTANCE, move |_, vm, a| string(vm, a));
        }
    }
}

fn graphics(vm: &mut Runtime, e: &Shared) {
    const G: &str = "UnityEngine.Graphics";
    // The last operand leaves the destination active, as the older calls do.
    alias(vm, e, (G, "Internal_BlitMaterial", 4, STATIC), (G, "Internal_BlitMaterial", 5, STATIC), |a| a.push(Value::I32(1)));
    const RT: &str = "UnityEngine.RenderTexture";
    // 2.0 renamed the counterpart of Create.
    alias(vm, e, (RT, "Internal_Destroy", 1, STATIC), (RT, "INTERNAL_CALL_Release", 1, STATIC), same);
}

/// 5.2 to 5.5 pass a QueryTriggerInteraction which 5.6 dropped again.
fn picking(vm: &mut Runtime, e: &Shared) {
    const C: &str = "UnityEngine.Camera";
    let module = super::engine_module(vm);
    if let Some(sig) = super::native_entry(vm, module, C, "INTERNAL_CALL_RaycastTry", 5)
        && matches!(sig.params.get(4), Some(TypeSig::ValueType(_)))
        && !vm.has_any_binding(C, "INTERNAL_CALL_RaycastTry", 5, STATIC)
    {
        on(vm, e, C, &["INTERNAL_CALL_RaycastTry"], 5, STATIC, crate::native::bind::camera::legacy_pick);
    }
}
