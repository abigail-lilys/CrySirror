// SPDX-License-Identifier: MPL-2.0
//! Class 238 managed construction and value properties. The baked geometry is
//! immutable here, while the asset pose is copied on each registration.
use super::{Fields, on};
use crate::{
    managed::Value as Field,
    native::{Engine, R, Shared, bind::material, host, math::put, world::Kind},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec3};

fn empty_data(agent: i32) -> Fields {
    let blank = || Field::Floats(vec![0.; 3]);
    Fields(vec![
        ("m_Position".into(), blank()),
        (
            "m_Rotation".into(),
            Field::Floats(Quat::IDENTITY.to_array().to_vec()),
        ),
        ("m_AgentTypeID".into(), Field::Int(i64::from(agent))),
        ("m_NavMeshTiles".into(), Field::Array(Vec::new())),
        (
            "m_NavMeshBuildSettings".into(),
            Field::Struct(Fields(vec![("agentClimb".into(), Field::Float(0.))])),
        ),
        (
            "m_SourceBounds".into(),
            Field::Struct(Fields(vec![
                ("m_Center".into(), blank()),
                ("m_Extent".into(), blank()),
            ])),
        ),
    ])
}

fn fields<T>(e: &Engine, v: &Value, op: impl FnOnce(&mut Fields) -> R<T>) -> R<T> {
    let mut w = e.world()?;
    let id = w.id(v)?;
    let Kind::Asset(a) = &mut w.obj_mut(id)?.kind else {
        return Err(host("expected NavMeshData"));
    };
    op(a.fields
        .as_mut()
        .ok_or_else(|| host("missing NavMeshData fields"))?)
}

fn vec3(f: &Fields, n: &str) -> R<Vec3> {
    f.components(n)
        .filter(|v| v.len() == 3)
        .map(|v| Vec3::from_slice(&v))
        .ok_or_else(|| host(format!("NavMeshData.{n}")))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const DATA: &str = "UnityEngine.AI.NavMeshData";
    on(vm, e, DATA, &["get_buildSettings_Injected"], 1, false, |e, vm, a| {
        let settings = fields(e, &a[0], |f| f.fields("m_NavMeshBuildSettings").cloned().ok_or_else(|| host("NavMeshData.m_NavMeshBuildSettings")))?;
        let value = super::build_value(e, vm, Some(&settings))?;
        put(vm, &a[1], value)?;
        Ok(None)
    });
    on(vm, e, DATA, &["Internal_Create"], 2, true, |e, vm, a| {
        material::new_asset(
            e,
            vm,
            a[0].as_object()?,
            238,
            "",
            empty_data(a[1].as_i32()?),
        )?;
        Ok(None)
    });
    for (key, get, set) in [
        (
            "m_Position",
            ["get_position_Injected", "INTERNAL_get_position"],
            ["set_position_Injected", "INTERNAL_set_position"],
        ),
        (
            "m_Rotation",
            ["get_rotation_Injected", "INTERNAL_get_rotation"],
            ["set_rotation_Injected", "INTERNAL_set_rotation"],
        ),
    ] {
        on(vm, e, DATA, &get, 1, false, move |e, vm, a| {
            let c = fields(e, &a[0], |f| {
                f.components(key)
                    .ok_or_else(|| host(format!("NavMeshData.{key}")))
            })?;
            match (key, c.len()) {
                ("m_Position", 3) => e.layouts.put_vec3(vm, &a[1], Vec3::from_slice(&c))?,
                ("m_Rotation", 4) => e.layouts.put_quat(vm, &a[1], Quat::from_slice(&c))?,
                _ => return Err(host("invalid NavMeshData transform")),
            }
            Ok(None)
        });
        on(vm, e, DATA, &set, 1, false, move |e, vm, a| {
            let c = if key == "m_Position" {
                e.layouts.vec3(vm, &a[1])?.to_array().to_vec()
            } else {
                e.layouts.quat(vm, &a[1])?.to_array().to_vec()
            };
            fields(e, &a[0], |f| {
                if f.set(key, Field::Floats(c)) {
                    Ok(())
                } else {
                    Err(host(format!("NavMeshData.{key}")))
                }
            })?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        DATA,
        &["get_sourceBounds_Injected", "INTERNAL_get_sourceBounds"],
        1,
        false,
        |e, vm, a| {
            let (center, extent) = fields(e, &a[0], |f| {
                let b = f
                    .fields("m_SourceBounds")
                    .ok_or_else(|| host("NavMeshData.m_SourceBounds"))?;
                Ok((vec3(b, "m_Center")?, vec3(b, "m_Extent")?))
            })?;
            let ty = e.managed_type(vm, "UnityEngine.Bounds")?;
            let Value::Struct(mut s) = vm.default_value(&ty)? else {
                return Err(host("Bounds layout"));
            };
            for field in vm.instance_fields(&ty)? {
                let v = match vm
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .as_str()
                {
                    "m_Center" => center,
                    "m_Extents" => extent,
                    n => return Err(host(format!("Bounds.{n}"))),
                };
                s.fields.insert(field, e.layouts.new_vec3(vm, v)?);
            }
            put(vm, &a[1], Value::Struct(s))?;
            Ok(None)
        },
    );
}
