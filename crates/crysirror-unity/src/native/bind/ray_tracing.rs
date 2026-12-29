// SPDX-License-Identifier: MPL-2.0
//! 2019.4 experimental ray tracing on a device without ray tracing
//! (`SystemInfo.supportsRayTracing` is false here, as on the D3D11 player).
//!
//! - An acceleration structure is created and destroyed as a native
//!   handle (95BE70/95BEC0). Automatic population and `AddInstance` (7CE780)
//!   return before recording anything without device support, so the
//!   structure stays empty: `Build`/`Update` (7D0290/7D9330) do nothing and
//!   `GetSize` (7D4920) is 0.
//! - Shader setters validate their objects and go to a property sheet that
//!   nothing reads back; `Dispatch` (7D3170) returns without device support.
//! - `maxRecursionDepth` is the shader's serialized depth.
use super::{on, props};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};

const AS_EXP: &str = "UnityEngine.Experimental.Rendering.RayTracingAccelerationStructure";
const AS_STD: &str = "UnityEngine.Rendering.RayTracingAccelerationStructure";
const SHADER_EXP: &str = "UnityEngine.Experimental.Rendering.RayTracingShader";
const SHADER_STD: &str = "UnityEngine.Rendering.RayTracingShader";

fn argument_null(name: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.ArgumentNullException".into(),
        message: name.into(),
        stack_trace: Vec::new(),
    }
}

/// The live structure behind `this.m_Ptr` (`_unity_self` when null).
fn structure(e: &Engine, vm: &mut Runtime, this: &Value) -> R<isize> {
    let ptr = vm.get_field(this.as_object()?, "m_Ptr")?.as_native_int()?;
    if ptr == 0 {
        return Err(argument_null("_unity_self"));
    }
    if !e.device_settings()?.acceleration_structures.contains(&ptr) {
        return Err(host("destroyed RayTracingAccelerationStructure"));
    }
    Ok(ptr)
}

fn object(e: &Engine, v: &Value, name: &str) -> R<i32> {
    if v.is_null() {
        return Err(argument_null(name));
    }
    e.world()?.id(v)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    parameters::install_shared(vm,e);
    for as_ty in [AS_EXP, AS_STD] {
        install_as(vm, e, as_ty);
    }
    for shader_ty in [SHADER_EXP, SHADER_STD] {
        install_shader(vm, e, shader_ty);
    }
}

fn install_as(vm: &mut Runtime, e: &Shared, as_ty: &str) {
    for arity in [0usize, 1] {
        on(vm, e, as_ty, &["Create", "Create_Injected"], arity, true, |e, _, _| {
            let mut s = e.device_settings()?;
            s.next_structure = s
                .next_structure
                .checked_add(1)
                .ok_or_else(|| host("acceleration structure handles exhausted"))?;
            let ptr = s.next_structure;
            s.acceleration_structures.insert(ptr);
            Ok(Some(Value::NativeInt(ptr)))
        });
    }
    on(vm, e, as_ty, &["Destroy"], 1, true, |e, vm, a| {
        if !a[0].is_null() {
            let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            e.device_settings()?.acceleration_structures.remove(&ptr);
            e.gfx()?.acceleration_bindings.retain(|_,p|*p!=ptr);
        }
        Ok(None)
    });
    for arity in [0usize, 1] {
        on(
            vm,
            e,
            as_ty,
            &["Build", "Build_Injected", "Update", "Update_Injected"],
            arity,
            false,
            |e, vm, a| {
                structure(e, vm, &a[0])?;
                Ok(None)
            },
        );
    }
    on(vm, e, as_ty, &["GetSize"], 0, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        Ok(Some(Value::I64(0)))
    });
    on(vm, e, as_ty, &["GetInstanceCount"], 0, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, as_ty, &["ClearInstances"], 0, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, as_ty, &["CullInstances", "CullInstances_Injected"], 1, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        if let Some(ty) = e.managed_type_if_loaded(
            vm,
            "UnityEngine.Rendering.RayTracingInstanceCullingResults",
        )? {
            return Ok(Some(vm.default_value(&ty)?));
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, as_ty, &["CullInstances_Injected"], 2, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        if let Some(ty) = e.managed_type_if_loaded(
            vm,
            "UnityEngine.Rendering.RayTracingInstanceCullingResults",
        )? {
            let v = vm.default_value(&ty)?;
            crate::native::math::put(vm, &a[2], v)?;
        }
        Ok(None)
    });
    // The modern AddInstance overloads have real IL with distinct
    // validation. Do not intercept them via the legacy arity catch-all.
    if as_ty == AS_STD && unavailable::install(vm, e) {
        return;
    }
    on(vm, e, as_ty, &["AddInstance"], 6, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        object(e, &a[1], "targetRenderer")?;
        Ok(None)
    });
    for arity in [1usize, 2, 3, 4, 5, 7, 8] {
        on(
            vm,
            e,
            as_ty,
            &[
                "AddInstance",
                "AddInstance_Injected",
                "AddInstance_Renderer",
                "AddInstance_Procedural",
                "AddInstance_Procedural_Injected",
                "AddInstances",
                "AddInstances_Injected",
                "AddVFXInstances",
                "AddVFXInstances_Injected",
            ],
            arity,
            false,
            |e, vm, a| {
                structure(e, vm, &a[0])?;
                Ok(Some(Value::I32(-1)))
            },
        );
    }
    on(
        vm,
        e,
        as_ty,
        &[
            "RemoveInstance",
            "RemoveInstance_Renderer",
            "RemoveInstance_InstanceID",
            "RemoveVFXInstances",
        ],
        1,
        false,
        |e, vm, a| {
            structure(e, vm, &a[0])?;
            Ok(None)
        },
    );
    on(vm, e, as_ty, &["UpdateInstanceTransform"], 1, false, |e, vm, a| {
        structure(e, vm, &a[0])?;
        object(e, &a[1], "renderer")?;
        Ok(None)
    });
    on(
        vm,
        e,
        as_ty,
        &[
            "UpdateInstanceTransform",
            "UpdateInstanceTransform_Injected",
            "UpdateInstanceMask",
            "UpdateInstanceID",
            "UpdateInstancePropertyBlock",
        ],
        2,
        false,
        |e, vm, a| {
            structure(e, vm, &a[0])?;
            Ok(None)
        },
    );
}

fn install_shader(vm: &mut Runtime, e: &Shared, shader_ty: &str) {
    on(vm, e, shader_ty, &["get_maxRecursionDepth"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(props::get_num(e, id, "m_MaxRecursionDepth", 0.)? as f32)))
    });
    parameters::install(vm, e, shader_ty);
    for arity in [5usize, 6] {
        on(vm, e, shader_ty, &["Dispatch"], arity, false, |e, _, a| {
            e.world()?.id(&a[0])?;
            Ok(None)
        });
    }
    for arity in [3usize, 4] {
        on(vm, e, shader_ty, &["DispatchIndirect"], arity, false, |e, _, a| {
            e.world()?.id(&a[0])?;
            Ok(None)
        });
    }
}

mod parameters;
mod unavailable;
