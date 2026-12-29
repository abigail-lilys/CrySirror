// SPDX-License-Identifier: MPL-2.0
use super::super::{LP, SH, auto, props};
use crate::{
    managed::{Fields, Value as Field},
    native::{bind, session::empty_engine_for_target},
};
use anyhow::Context;
use crysirror_dotnet::clr::{Error, MethodHandle, Runtime, Value};
use glam::Vec3;
use std::{env, fs, path::PathBuf};

fn unit_cell() -> Fields {
    let mut fields = Fields::default();
    let mut cell = Fields::default();
    for i in 0..4 {
        cell.0.push((format!("indices[{i}]"), Field::Int(i)));
    }
    props::set_field(
        &mut cell,
        "matrix",
        Field::Floats(vec![1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]),
    );
    props::set_field(
        &mut fields,
        "m_Data.m_Tetrahedralization.m_Tetrahedra",
        Field::Array(vec![Field::Struct(cell)]),
    );
    props::set_field(
        &mut fields,
        "m_Data.m_Positions",
        Field::Array(
            [Vec3::X, Vec3::Y, Vec3::Z, Vec3::ZERO]
                .into_iter()
                .map(|p| Field::Floats(p.to_array().to_vec()))
                .collect(),
        ),
    );
    props::set_field(
        &mut fields,
        "m_BakedCoefficients",
        Field::Array(
            (0..4)
                .map(|i| Field::Floats((0..27).map(|j| (i * 4 + j) as f32).collect()))
                .collect(),
        ),
    );
    props::set_field(
        &mut fields,
        "m_BakedLightOcclusion",
        Field::Array(
            (0..4)
                .map(|i| {
                    Field::Struct(Fields(vec![
                        (
                            "m_Occlusion".into(),
                            Field::Array(vec![Field::Float(i as f64 * 0.25)]),
                        ),
                        (
                            "m_OcclusionMaskChannel".into(),
                            Field::Array(vec![Field::Int(2)]),
                        ),
                    ]))
                })
                .collect(),
        ),
    );
    fields
}

#[test]
#[ignore = "UNITY_FRAMEWORK_DIR with Unity 2018.1.9f2 Win64 CoreModule"]
fn original_181_probe_batch_samples_baked_sh_and_mask() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let corlib = env::var_os("UNITY_PROBE_MSCORLIB")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("mscorlib.dll"));
    if corlib.is_file() {
        vm.load_assembly(&fs::read(corlib)?)?;
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = empty_engine_for_target("2018.1.9f2", [64, 64], Some(19));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Probes", "Probes.unity", 0);
    e.world()?.active_scene = scene;
    let public = MethodHandle::new(asm, 0x0600_047b);
    let native = vm.find_method(
        asm,
        LP,
        "Internal_CalculateInterpolatedLightAndOcclusionProbes",
        4,
    )?;
    assert_eq!(native.token, 0x0600_047d);
    assert!(vm.assembly(asm)?.method(public.token)?.body.is_some());
    let obj = vm.new_object(&vm.find_type(asm, LP)?)?;
    let id = bind::material::new_asset(&e, &mut vm, obj, 258, "Cell", unit_cell())?;
    auto::store(
        &e,
        "UnityEngine.LightmapSettings",
        None,
        "m_LightProbes",
        Field::PPtr(crate::PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: i64::from(id),
        }),
    )?;
    let mut array = |name: &str, rows: &[&[f32]]| -> anyhow::Result<Value> {
        let ty = vm.find_type(asm, name)?;
        let values = rows
            .iter()
            .map(|row| e.layouts.make(&mut vm, name, row))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Value::Object(vm.new_array(ty, values)?))
    };
    let p = array("UnityEngine.Vector3", &[&[0.25; 3], &[0., 1., 0.]])?;
    let light = array(SH, &[&[-1.; 27][..]; 3])?;
    let mask = array("UnityEngine.Vector4", &[&[-2.; 4][..]; 3])?;
    let short = array("UnityEngine.Vector4", &[&[-3.; 4]])?;
    let read = |vm: &mut Runtime, value: &Value, ty: &str, i: usize| {
        let v = vm.array_values(value)?;
        e.layouts.read(vm, ty, &v[i])
    };
    for (n, l, m) in [
        (2, light.clone(), short.clone()),
        (2, Value::Null, Value::Null),
        (-1, light.clone(), mask.clone()),
        (3, light.clone(), mask.clone()),
    ] {
        let err = vm
            .invoke(native.clone(), &[p.clone(), Value::I32(n), l, m])
            .unwrap_err();
        assert!(
            matches!(err, Error::Managed{ref type_name,..} if type_name == "System.ArgumentException"),
            "{err}"
        );
    }
    assert_eq!(read(&mut vm, &light, SH, 0)?, [-1.; 27]);
    assert_eq!(read(&mut vm, &short, "UnityEngine.Vector4", 0)?, [-3.; 4]);
    vm.invoke(
        native.clone(),
        &[p.clone(), Value::I32(1), light.clone(), Value::Null],
    )?;
    assert_eq!(
        read(&mut vm, &light, SH, 0)?,
        (6..33).map(|i| i as f32).collect::<Vec<_>>()
    );
    assert_eq!(read(&mut vm, &light, SH, 1)?, [-1.; 27]);
    vm.invoke(
        native,
        &[p.clone(), Value::I32(1), Value::Null, mask.clone()],
    )?;
    assert_eq!(
        read(&mut vm, &mask, "UnityEngine.Vector4", 0)?,
        [1., 1., 0.375, 1.]
    );
    assert_eq!(read(&mut vm, &mask, "UnityEngine.Vector4", 1)?, [-2.; 4]);
    // An attempted authoring edit must not alter this scene's baked
    // samples or expose serialized editor data to a standalone Player.
    let go = bind::core::create_game_object(&e, &mut vm, None, "Probe group", false)?;
    let group_ty = vm.find_type(asm, "UnityEngine.LightProbeGroup")?;
    let group_id = bind::core::add_component(&e, &mut vm, go, &group_ty)?;
    let group = e.world()?.wrapper(group_id)?;
    props::update_fields(&e, group_id, |f| {
        props::set_field(
            f,
            "m_SourcePositions",
            Field::Array(vec![Field::Floats(vec![7., 8., 9.])]),
        );
    })?;
    let get = MethodHandle::new(asm, 0x0600_05c0);
    let set = MethodHandle::new(asm, 0x0600_05c1);
    let first = vm
        .invoke(get.clone(), std::slice::from_ref(&group))?
        .context("group getter")?;
    assert!(vm.array_values(&first)?.is_empty());
    for edit in [p.clone(), first.clone(), Value::Null] {
        vm.invoke(set.clone(), &[group.clone(), edit])?;
        let got = vm
            .invoke(get.clone(), std::slice::from_ref(&group))?
            .context("edited group")?;
        assert!(vm.array_values(&got)?.is_empty());
        assert_ne!(first, got);
    }
    let (fields, _) = props::component_fields(&e, group_id)?;
    let source = fields
        .array("m_SourcePositions")
        .context("authoring positions")?;
    assert_eq!(source.len(), 1);
    assert_eq!(props::floats(source.first(), 3).unwrap(), [7., 8., 9.]);
    vm.invoke(public, &[p, light.clone(), mask.clone()])?;
    assert_eq!(
        read(&mut vm, &light, SH, 1)?,
        (4..31).map(|i| i as f32).collect::<Vec<_>>()
    );
    assert_eq!(
        read(&mut vm, &mask, "UnityEngine.Vector4", 1)?,
        [1., 1., 0.25, 1.]
    );
    assert_eq!(read(&mut vm, &light, SH, 2)?, [-1.; 27]);
    assert_eq!(read(&mut vm, &mask, "UnityEngine.Vector4", 2)?, [-2.; 4]);
    Ok(())
}

#[test]
fn batch_validates_nulls_before_zero_length_return() -> anyhow::Result<()> {
    let e = empty_engine_for_target("2018.1.9f2", [64, 64], Some(19));
    let mut vm = Runtime::with_game_config(Default::default());
    // No elements are accessed in the zero-length path. It must not need
    // a loaded scene, a probe asset or any Unity type layouts.
    let empty =
        Value::Object(vm.new_array(crysirror_dotnet::clr::TypeHandle::builtin(12), vec![])?);
    for (p, light, kind) in [
        (Value::Null, Value::Null, "System.ArgumentNullException"),
        (empty.clone(), Value::Null, "System.ArgumentException"),
    ] {
        let err =
            super::calculate(&e, &mut vm, &[p, Value::I32(0), light, Value::Null]).unwrap_err();
        assert!(matches!(err, Error::Managed { ref type_name, .. } if type_name == kind));
    }
    assert_eq!(
        super::calculate(
            &e,
            &mut vm,
            &[empty.clone(), Value::I32(0), empty, Value::Null]
        )?,
        None
    );
    Ok(())
}
