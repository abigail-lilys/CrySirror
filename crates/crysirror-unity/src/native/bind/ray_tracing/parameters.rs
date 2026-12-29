// SPDX-License-Identifier: MPL-2.0
//! Ray tracing has a single resource table per shader (no kernel index).
use super::*;
use crate::{
    managed::Value as Param,
    native::{
        bind::{compute, physics::member},
        math::{bool_arg, deref},
    },
};

pub(super) fn install(vm: &mut Runtime, e: &Shared, ty: &str) {
    compute::install_parameters(vm, e, ty);
    on(vm, e, ty, &["SetBool"], 2, false, |e, _, a| {
        compute::param(
            e,
            &a[0],
            a[1].as_i32()?.to_string(),
            Param::Int(i64::from(bool_arg(&a[2])?)),
        )?;
        Ok(None)
    });
    for name in ["SetMatrix", "SetVector"] {
        on(vm, e, ty, &[name], 2, false, move |e, vm, a| {
            let data = if name == "SetMatrix" {
                e.layouts.mat4(vm, &a[2])?.to_cols_array().to_vec()
            } else {
                e.layouts.vec4(vm, &a[2])?.to_array().to_vec()
            };
            compute::param(e, &a[0], a[1].as_i32()?.to_string(), Param::Floats(data))?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        ty,
        &[
            "SetConstantBuffer",
            "SetConstantComputeBuffer",
            "SetConstantGraphicsBuffer",
        ],
        4,
        false,
        compute::bind_constant,
    );
    on(
        vm,
        e,
        ty,
        &["SetBuffer", "SetGraphicsBuffer", "SetGraphicsBufferHandle"],
        2,
        false,
        |e, vm, a| {
            if a[2].is_null() {
                return Err(argument_null("buffer"));
            }
            let value = deref(vm, &a[2])?;
            let id = if matches!(value, Value::Struct(_)) {
                let raw = member(vm, &value, "value")?.as_i32()? as u32;
                compute::live_handle(e, raw)?
            } else {
                compute::binding_id(e, vm, &value)?
            };
            compute::param(
                e,
                &a[0],
                format!("buffer.{}", a[1].as_i32()?),
                Param::Int(id as i64),
            )?;
            Ok(None)
        },
    );
    on(vm, e, ty, &["SetTexture"], 2, false, |e, _, a| {
        let id = object(e, &a[2], "texture")?;
        compute::textures::set(e, &[a[0].clone(), Value::I32(0), a[1].clone()], Some(id))?;
        Ok(None)
    });
    on(vm, e, ty, &["SetTextureFromGlobal"], 2, false, |e, _, a| {
        compute::textures::set_global(
            e,
            &[a[0].clone(), Value::I32(0), a[1].clone(), a[2].clone()],
        )?;
        Ok(None)
    });
    on(
        vm,
        e,
        ty,
        &["SetAccelerationStructure"],
        2,
        false,
        |e, vm, a| {
            if a[2].is_null() {
                return Err(argument_null("accelerationStrucure"));
            }
            let shader = e.world()?.id(&a[0])?;
            bind_structure(e, vm, Some((shader, 0)), a[1].as_i32()?, &a[2])
        },
    );
    on(vm, e, ty, &["SetShaderPass"], 1, false, |e, vm, a| {
        let pass = if a[1].is_null() {
            String::new()
        } else {
            text(vm, &a[1])?
        };
        compute::param(e, &a[0], "pass".into(), Param::String(pass))?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests;

fn bind_structure(
    e: &Engine,
    vm: &mut Runtime,
    scope: Option<(i32, i32)>,
    property: i32,
    arg: &Value,
) -> R<Option<Value>> {
    if arg.is_null() {
        return Err(argument_null("accelerationStructure"));
    }
    let p = structure(e, vm, arg)?;
    e.gfx()?.acceleration_bindings.insert((scope, property), p);
    Ok(None)
}

pub(super) fn install_shared(vm: &mut Runtime, e: &Shared) {
    if e.since(2023, 1) {
        on(
            vm,
            e,
            "UnityEngine.ComputeShader",
            &["Internal_SetRayTracingAccelerationStructure"],
            3,
            false,
            |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                bind_structure(e, vm, Some((id, a[1].as_i32()?)), a[2].as_i32()?, &a[3])
            },
        );
    }
    if e.since(2023, 2) {
        on(
            vm,
            e,
            "UnityEngine.Shader",
            &["SetGlobalRayTracingAccelerationStructureImpl"],
            2,
            true,
            |e, vm, a| bind_structure(e, vm, None, a[0].as_i32()?, &a[1]),
        );
    }
    if e.since(6000, 0) {
        // Linux 6000.7 2d7f230 scans all passes. Only passes with an
        // instancing variant (2812b34) require the material's switch.
        on(
            vm,
            e,
            AS_STD,
            &["CheckMaterialEnablesInstancing"],
            1,
            true,
            |e, vm, a| {
                let id = object(e, &a[0], "material")?;
                let m = crate::native::bind::material::material(e, vm, id)?;
                let required = if let Some(shader) = m.shader {
                    props::with_fields(e, shader, |fields, _| {
                        fields.fields("m_ParsedForm").and_then(|f|f.array("m_SubShaders")).unwrap_or_default().iter().any(|s|{
                        let Param::Struct(s)=s else{return false};
                        s.array("m_Passes").unwrap_or_default().iter().any(|p|matches!(p,Param::Struct(p) if p.bool("m_HasInstancingVariant")==Some(true)))
                    })
                    })?
                } else {
                    false
                };
                Ok(crate::native::math::boolean(!required || m.instancing))
            },
        );
    }
}
