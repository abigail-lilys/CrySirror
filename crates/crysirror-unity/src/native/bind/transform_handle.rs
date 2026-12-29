// SPDX-License-Identifier: MPL-2.0
//! Value-type access added by Unity 6.3: `TransformHandle`, the by-ref
//! `Internal_` matrix calls, and span forms of curves and gradients. All of
//! them are other declarations of operations the engine already has.
use super::*;
use super::{entity_ids, extras::put_fields, generated_wrappers::shared, physics::member};
use crate::native::{host, math::{bool_arg, boolean, deref, put}};
use crysirror_dotnet::clr::runtime::HostCallback;

const INSTANCE: bool = false;
const STATIC: bool = true;
const HANDLE: &str = "UnityEngine.TransformHandle";
const T: &str = "UnityEngine.Transform";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(6000, 0) {
        return;
    }
    handles(vm, e);
    matrices(vm, e);
    keys(vm, e);
    lookups(vm, e);
}

/// The Transform behind a handle, `None` once destroyed.
pub(super) fn target(e: &Engine, vm: &mut Runtime, handle: &Value) -> R<Option<i32>> {
    let handle = deref(vm, handle)?;
    let id = member(vm, &handle, "id")?;
    let id = entity_ids::decode(vm, &id)?;
    Ok(e.world()?.generation_from_instance_id(id))
}

fn live(e: &Engine, vm: &mut Runtime, handle: &Value) -> R<i32> {
    target(e, vm, handle)?.ok_or_else(|| host("TransformHandle of a destroyed Transform"))
}

fn handle_value(e: &Engine, vm: &mut Runtime, transform: Option<i32>) -> R<Value> {
    let ty = e.managed_type(vm, HANDLE)?;
    let id = match transform {
        Some(t) => e.world()?.instance_id(t)?,
        None => 0,
    };
    let entity = e.managed_type(vm, "UnityEngine.EntityId")?;
    let entity = entity_ids::encode(vm, &entity, id)?;
    let blank = vm.default_value(&ty)?;
    let boxed = vm.box_value(blank, &ty)?.as_object()?;
    let _root = vm.root(boxed)?;
    let at = crysirror_dotnet::clr::value::ManagedByRef::Boxed(boxed);
    // The pointer is only an identity: every access goes by the id.
    put_fields(vm, &Value::ByRef(at.clone()), &[("pTransformData", Value::NativeInt(id as isize)), ("id", entity)])?;
    vm.read_byref(&at)
}

fn handles(vm: &mut Runtime, e: &Shared) {
    // (call, handler of Transform, operands after the receiver)
    const SAME: &[(&str, &str, usize)] = &[
        ("Internal_GetPosition", "get_position_Injected", 1),
        ("Internal_GetLocalPosition", "get_localPosition_Injected", 1),
        ("Internal_GetRotation", "get_rotation_Injected", 1),
        ("Internal_GetLocalRotation", "get_localRotation_Injected", 1),
        ("Internal_GetLocalScale", "get_localScale_Injected", 1),
        ("Internal_GetWorldScaleLossy", "get_lossyScale_Injected", 1),
        ("Internal_GetLocalToWorldMatrix", "get_localToWorldMatrix_Injected", 1),
        ("Internal_GetWorldToLocalMatrix", "get_worldToLocalMatrix_Injected", 1),
        ("Internal_GetPositionAndRotation", "GetPositionAndRotation", 2),
        ("Internal_GetLocalPositionAndRotation", "GetLocalPositionAndRotation", 2),
        ("Internal_SetPosition_Injected", "set_position_Injected", 1),
        ("Internal_SetLocalPosition_Injected", "set_localPosition_Injected", 1),
        ("Internal_SetRotation_Injected", "set_rotation_Injected", 1),
        ("Internal_SetLocalRotation_Injected", "set_localRotation_Injected", 1),
        ("Internal_SetLocalScale_Injected", "set_localScale_Injected", 1),
        ("Internal_SetPositionAndRotation_Injected", "SetPositionAndRotation_Injected", 2),
        ("Internal_SetLocalPositionAndRotation_Injected", "SetLocalPositionAndRotation_Injected", 2),
        ("Internal_TransformPoint_Injected", "TransformPoint_Injected", 2),
        ("Internal_TransformVector_Injected", "TransformVector_Injected", 2),
        ("Internal_TransformDirection_Injected", "TransformDirection_Injected", 2),
        ("Internal_InverseTransformPoint_Injected", "InverseTransformPoint_Injected", 2),
        ("Internal_InverseTransformVector_Injected", "InverseTransformVector_Injected", 2),
        ("Internal_InverseTransformDirection_Injected", "InverseTransformDirection_Injected", 2),
        ("Internal_TransformPoints", "TransformPointsInternal", 2),
        ("Internal_TransformVectors", "TransformVectorsInternal", 2),
        ("Internal_TransformDirections", "TransformDirectionsInternal", 2),
        ("Internal_InverseTransformPoints", "InverseTransformPointsInternal", 2),
        ("Internal_InverseTransformVectors", "InverseTransformVectorsInternal", 2),
        ("Internal_InverseTransformDirections", "InverseTransformDirectionsInternal", 2),
        ("Internal_LookAt_Injected", "Internal_LookAt_Injected", 2),
        ("Internal_RotateAround_Injected", "RotateAroundInternal_Injected", 2),
        ("Internal_DetachChildren", "DetachChildren", 0),
        ("Internal_GetChildrenCount", "get_childCount", 0),
        ("Internal_GetHierarchyCount", "internal_getHierarchyCount", 0),
        ("Internal_GetHierarchyCapacity", "internal_getHierarchyCapacity", 0),
        ("Internal_SetHierarchyCapacity", "internal_setHierarchyCapacity", 1),
    ];
    for &(name, handler, arity) in SAME {
        let Some(f) = shared(vm, e, T, handler, arity, INSTANCE) else { continue };
        on(vm, e, HANDLE, &[name], arity, INSTANCE, move |e, vm, a| {
            let id = live(e, vm, &a[0])?;
            let mut args = a.to_vec();
            args[0] = e.world()?.wrapper(id)?;
            f(vm, &args)
        });
    }
    on(vm, e, HANDLE, &["Internal_IsValid"], 0, INSTANCE, |e, vm, a| Ok(boolean(target(e, vm, &a[0])?.is_some())));
    on(vm, e, HANDLE, &["Internal_HasParent"], 0, INSTANCE, |e, vm, a| {
        let id = live(e, vm, &a[0])?;
        let parent = e.world()?.tr(id)?.parent;
        Ok(boolean(parent.is_some()))
    });
    on(vm, e, HANDLE, &["Internal_TryGetParent"], 1, INSTANCE, |e, vm, a| {
        let id = live(e, vm, &a[0])?;
        let parent = e.world()?.tr(id)?.parent;
        let v = handle_value(e, vm, parent)?;
        put(vm, &a[1], v)?;
        Ok(boolean(parent.is_some()))
    });
    on(vm, e, HANDLE, &["Internal_GetRoot"], 1, INSTANCE, |e, vm, a| {
        let mut id = live(e, vm, &a[0])?;
        {
            let w = e.world()?;
            while let Some(parent) = w.tr(id)?.parent {
                id = parent;
            }
        }
        let v = handle_value(e, vm, Some(id))?;
        put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["Internal_GetChild"], 2, INSTANCE, |e, vm, a| {
        let id = live(e, vm, &a[0])?;
        let index = a[1].as_i32()?;
        let child = usize::try_from(index).ok().and_then(|i| e.world().ok()?.tr(id).ok()?.children.get(i).copied());
        let child = child.ok_or_else(|| host(format!("TransformHandle child {index} is out of bounds")))?;
        let v = handle_value(e, vm, Some(child))?;
        put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["Internal_IsChildOf_Injected"], 1, INSTANCE, |e, vm, a| {
        let (id, parent) = (live(e, vm, &a[0])?, live(e, vm, &a[1])?);
        let w = e.world()?;
        let mut at = Some(id);
        while let Some(t) = at {
            if t == parent {
                return Ok(boolean(true));
            }
            at = w.tr(t)?.parent;
        }
        Ok(boolean(false))
    });
    if let Some(set) = shared(vm, e, T, "SetParent", 2, INSTANCE) {
        on(vm, e, HANDLE, &["Internal_SetParent_Injected"], 2, INSTANCE, move |e, vm, a| {
            let (id, parent) = (live(e, vm, &a[0])?, target(e, vm, &a[1])?);
            let (id, parent) = {
                let w = e.world()?;
                (w.wrapper(id)?, w.wrapper_opt(parent))
            };
            set(vm, &[id, parent, boolean(bool_arg(&a[2])?).unwrap_or(Value::Null)])
        });
    }
    for owner in ["UnityEngine.GameObject", "UnityEngine.Component"] {
        on(vm, e, owner, &["get_transformHandle_Injected"], 1, INSTANCE, |e, vm, a| {
            let id = {
                let w = e.world()?;
                let id = w.id(&a[0])?;
                w.transform_of(w.owner(id)?)?
            };
            let v = handle_value(e, vm, Some(id))?;
            put(vm, &a[1], v)?;
            Ok(None)
        });
    }
}

fn matrices(vm: &mut Runtime, e: &Shared) {
    const M: &str = "UnityEngine.Matrix4x4";
    for (name, handler, arity) in [("Internal_Inverse3DAffine", "Inverse3DAffine_Injected", 2), ("Internal_CompareApproximately", "CompareApproximately_Injected", 3)] {
        if let Some(f) = shared(vm, e, M, handler, arity, STATIC) {
            on(vm, e, M, &[name], arity, STATIC, move |_, vm, a| f(vm, a));
        }
    }
    if let Some(trs) = shared(vm, e, M, "TRS_Injected", 4, STATIC) {
        on(vm, e, M, &["Internal_SetTRS"], 4, STATIC, move |_, vm, a| trs(vm, &[a[1].clone(), a[2].clone(), a[3].clone(), a[0].clone()]));
    }
}

/// Write the array returned by `get` into the span operand.
fn fill(vm: &mut Runtime, get: &HostCallback, this: &Value, span: &Value) -> R<Option<Value>> {
    let array = get(vm, std::slice::from_ref(this))?.ok_or_else(|| host("key array"))?;
    let mut image = Vec::new();
    for key in vm.array_values(&array)? {
        let Value::Struct(s) = &key else { return Err(host("key layout")) };
        let ty = s.ty.clone();
        image.extend(vm.native_value_image(&ty, &key)?);
    }
    vm.span_assign_image(span, &image)?;
    Ok(None)
}

fn keys(vm: &mut Runtime, e: &Shared) {
    const CURVE: &str = "UnityEngine.AnimationCurve";
    const GRADIENT: &str = "UnityEngine.Gradient";
    if let Some(get) = shared(vm, e, CURVE, "GetKeys", 0, INSTANCE) {
        for name in ["get_keys", "GetKeysArray"] {
            let get = get.clone();
            on(vm, e, CURVE, &[name], 0, INSTANCE, move |_, vm, a| get(vm, a));
        }
        on(vm, e, CURVE, &["GetKeysWithSpan"], 1, INSTANCE, move |_, vm, a| fill(vm, &get, &a[0], &a[1]));
    }
    if let Some(set) = shared(vm, e, CURVE, "SetKeys", 1, INSTANCE) {
        on(vm, e, CURVE, &["set_keys"], 1, INSTANCE, move |_, vm, a| set(vm, a));
    }
    for (get, fills, count, set, setter) in [
        ("get_colorKeys", "GetColorKeysWithSpan", "get_colorKeyCount", "set_colorKeys", "SetColorKeys"),
        ("get_alphaKeys", "GetAlphaKeysWithSpan", "get_alphaKeyCount", "set_alphaKeys", "SetAlphaKeys"),
    ] {
        if let Some(get) = shared(vm, e, GRADIENT, get, 0, INSTANCE) {
            let keys = get.clone();
            on(vm, e, GRADIENT, &[count], 0, INSTANCE, move |_, vm, a| {
                let array = keys(vm, a)?.ok_or_else(|| host("gradient keys"))?;
                Ok(Some(Value::I32(vm.array_values(&array)?.len() as i32)))
            });
            on(vm, e, GRADIENT, &[fills], 1, INSTANCE, move |_, vm, a| fill(vm, &get, &a[0], &a[1]));
        }
        if let Some(set) = shared(vm, e, GRADIENT, set, 1, INSTANCE) {
            on(vm, e, GRADIENT, &[setter], 1, INSTANCE, move |_, vm, a| set(vm, a));
        }
    }
}

fn lookups(vm: &mut Runtime, e: &Shared) {
    const RESOURCES: &str = "UnityEngine.Resources";
    on(vm, e, RESOURCES, &["EntityIdToObject"], 1, STATIC, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.generation_from_instance_id(id))))
    });
    on(vm, e, RESOURCES, &["EntityIdIsValid", "IsObjectLoaded"], 1, STATIC, |e, _, a| {
        let id = a[0].as_i32()?;
        Ok(boolean(e.world()?.generation_from_instance_id(id).is_some()))
    });
    on(vm, e, RESOURCES, &["EntityIdsToObjectList"], 3, STATIC, |e, vm, a| {
        let count = usize::try_from(a[1].as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("entity id count"))?;
        let stride = entity_ids::stride(e, vm)?;
        let bytes = if count == 0 { Vec::new() } else { vm.read_native(a[0].as_native_int()? as usize, count * stride)? };
        let objects = {
            let w = e.world()?;
            bytes.chunks_exact(stride).map(|b| w.wrapper_opt(w.generation_from_instance_id(i32::from_le_bytes([b[0], b[1], b[2], b[3]])))).collect()
        };
        vm.list_assign(a[2].as_object()?, objects)?;
        Ok(None)
    });
    for (name, arity) in [("get_systemCopyBuffer", 0), ("set_systemCopyBuffer", 1)] {
        if let Some(f) = shared(vm, e, "UnityEngine.GUIUtility", name, arity, STATIC) {
            on(vm, e, "UnityEngine.StytemCopyBuffer", &[name], arity, STATIC, move |_, vm, a| f(vm, a));
        }
    }
    for owner in ["MeshRenderer", "SkinnedMeshRenderer", "Tilemaps.TilemapRenderer", "U2D.SpriteShapeRenderer", "SpriteRenderer"] {
        let owner = format!("UnityEngine.{owner}");
        on(vm, e, &owner, &["Internal_GetShaderUserValueUInt"], 0, INSTANCE, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(props::get_num(e, id, "m_ShaderUserValue", 0.)? as u32 as i32)))
        });
        on(vm, e, &owner, &["Internal_SetShaderUserValueUInt"], 1, INSTANCE, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let value = crate::managed::Value::Int(i64::from(a[1].as_i32()? as u32));
            props::update_fields(e, id, |f| props::set_field(f, "m_ShaderUserValue", value))?;
            Ok(None)
        });
    }
    const INFO: &str = "UnityEngine.SystemInfo";
    for name in ["HasTiledGPU", "SupportsMachineLearning", "SupportsMemorylessTextures", "SupportsMultisampledShaderResolve", "SupportsVariableRateShading"] {
        on(vm, e, INFO, &[name], 0, STATIC, |_, _, _| Ok(boolean(false)));
    }
    on(vm, e, INFO, &["SupportsRendering"], 0, STATIC, |_, _, _| Ok(boolean(true)));
}
