// SPDX-License-Identifier: MPL-2.0
//! Per-asset probe data. The raw setters used while building a probe set
//! resize individual arrays. The public Self edits preserve its topology.
use super::*;
use crate::managed::Value as Field;
use crate::native::bind::material;

const POS: &str = "m_Data.m_Positions";
const BOUNDS: &str = "m_Data.m_BoundingBox";
const COEFF: &str = "m_BakedCoefficients";

fn bounds(fields: &Fields, points: &[Vec3]) -> Vec<f32> {
    let cells = array(fields, "m_Data.m_Tetrahedralization.m_Tetrahedra");
    let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    let mut extend = |p: Vec3| {
        min = min.min(p);
        max = max.max(p);
    };
    if cells.is_empty() {
        for &p in points {
            extend(p);
        }
    } else {
        for cell in cells {
            if let Field::Struct(f) = cell {
                for i in ints(f, "indices") {
                    if let Some(&p) = points.get(i as usize) {
                        extend(p);
                    }
                }
            }
        }
    }
    if min.x == f32::INFINITY {
        return [min.to_array(), max.to_array()].concat();
    }
    [
        ((min + max) * 0.5).to_array(),
        ((max - min) * 0.5).to_array(),
    ]
    .concat()
}

fn write_positions(e: &Engine, vm: &mut Runtime, args: &[Value], edit: bool) -> R<Option<Value>> {
    let id = e.world()?.id(&args[0])?;
    let values = if args[1].is_null() {
        Vec::new()
    } else {
        vm.array_values(&args[1])?
    };
    let mut points: Vec<Vec3> = Vec::with_capacity(values.len());
    let check = edit && args[2].as_i32()? != 0;
    for value in &values {
        let p = e.layouts.vec3(vm, value)?;
        // Player compares the squared separation, strictly below 5 cm.
        if check
            && points.iter().any(|q| {
                let d = *q - p;
                (d.x * d.x + d.y * d.y) + d.z * d.z < 0.05f32 * 0.05f32
            })
        {
            e.warn("LightProbes.SetPositionsSelf: duplicate positions".to_owned());
            return Ok(boolean(false));
        }
        points.push(p);
    }
    if edit && props::with_fields(e, id, |f, _| array(f, POS).len())? != points.len() {
        e.warn("LightProbes.SetPositionsSelf: position count mismatch".to_owned());
        return Ok(boolean(false));
    }
    props::update_fields(e, id, |f| {
        if edit {
            let b = bounds(f, &points);
            props::set_field(f, BOUNDS, Field::Floats(b));
        }
        props::set_field(
            f,
            POS,
            Field::Array(
                points
                    .into_iter()
                    .map(|p| Field::Floats(p.to_array().to_vec()))
                    .collect(),
            ),
        );
    })?;
    Ok(if edit { boolean(true) } else { None })
}

fn write_sh(e: &Engine, vm: &mut Runtime, args: &[Value], edit: bool) -> R<Option<Value>> {
    let id = e.world()?.id(&args[0])?;
    let items = if args[1].is_null() {
        Vec::new()
    } else {
        vm.array_values(&args[1])?
    };
    if edit && props::with_fields(e, id, |f, _| array(f, POS).len())? != items.len() {
        e.warn("LightProbes.SetSHCoefficientsSelf: coefficient count mismatch".to_owned());
        return Ok(boolean(false));
    }
    let rows = items
        .iter()
        .map(|v| e.layouts.read(vm, SH, v).map(Field::Floats))
        .collect::<R<Vec<_>>>()?;
    props::update_fields(e, id, |f| props::set_field(f, COEFF, Field::Array(rows)))?;
    Ok(if edit { boolean(true) } else { None })
}

fn create(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<Option<Value>> {
    let n = args
        .get(1)
        .map(Value::as_i32)
        .transpose()?
        .unwrap_or(0)
        .max(0) as usize;
    // Guard the native storage as well as the managed input. Each probe
    // expands into several arrays and a record with three independent lists.
    if n > 1 << 20 {
        return Err(host("LightProbes allocation exceeds host asset budget"));
    }
    let mut fields = Fields::default();
    if n > 0 {
        props::set_field(
            &mut fields,
            POS,
            Field::Array(vec![Field::Floats(vec![0.; 3]); n]),
        );
        props::set_field(&mut fields, BOUNDS, Field::Floats(vec![0.; 6]));
        props::set_field(
            &mut fields,
            COEFF,
            Field::Array(vec![Field::Floats(vec![0.; 27]); n]),
        );
        let occlusion = Field::Struct(Fields(vec![
            (
                "m_ProbeOcclusionLightIndex".into(),
                Field::Array(vec![Field::Int(-1); 4]),
            ),
            (
                "m_Occlusion".into(),
                Field::Array(vec![Field::Float(1.); 4]),
            ),
            (
                "m_OcclusionMaskChannel".into(),
                Field::Array(vec![Field::Int(-1); 4]),
            ),
        ]));
        props::set_field(
            &mut fields,
            "m_BakedLightOcclusion",
            Field::Array(vec![occlusion; n]),
        );
        let hash = Fields(
            (0..16)
                .map(|i| (format!("bytes[{i}]"), Field::Int(0)))
                .collect(),
        );
        let set = Field::Struct(Fields(vec![
            ("m_Hash".into(), Field::Struct(hash)),
            ("m_Offset".into(), Field::Int(0)),
            ("m_Size".into(), Field::Int(n as i64)),
        ]));
        props::set_field(&mut fields, "m_Data.m_ProbeSets", Field::Array(vec![set]));
    }
    material::new_asset(e, vm, args[0].as_object()?, 258, "", fields)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let version = crate::native::bind::generated_wrappers::release(&e.unity_version);
    if version < 2023 {
        return;
    }
    on(vm, e, LP, &["SetPositionsSelf"], 2, false, |e, vm, a| {
        write_positions(e, vm, a, true)
    });
    if version < 6000 {
        return;
    }
    super::arrays::install(vm, e);
    for arity in [1, 2] {
        on(vm, e, LP, &["Internal_Create"], arity, true, create);
    }
    on(vm, e, LP, &["set_positions"], 1, false, |e, vm, a| {
        write_positions(e, vm, a, false)
    });
    on(
        vm,
        e,
        LP,
        &["SetSHCoefficientsSelf"],
        1,
        false,
        |e, vm, a| write_sh(e, vm, a, true),
    );
    on(
        vm,
        e,
        LP,
        &["SetBakedCoefficients_Internal"],
        1,
        false,
        |e, vm, a| write_sh(e, vm, a, false),
    );
    on(vm, e, LP, &["get_boundingBox"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let b = props::with_fields(e, id, |f, _| {
            props::floats(props::field(f, BOUNDS), 6).unwrap_or_else(|| {
                let positions = array(f, POS).iter().map(vec3).collect::<Vec<_>>();
                bounds(f, &positions)
            })
        })?;
        Ok(Some(e.layouts.make(vm, "UnityEngine.Bounds", &b)?))
    });
    on(vm, e, LP, &["set_boundingBox"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let b = e.layouts.read(vm, "UnityEngine.Bounds", &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, BOUNDS, Field::Floats(b)))?;
        Ok(None)
    });
}
