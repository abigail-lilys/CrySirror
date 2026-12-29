// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    managed::{Fields, Value as Field},
    native::{bind, lifecycle, session},
};
use anyhow::Context;
use std::{env, fs, path::PathBuf};

fn fixture(positions: usize, tetrahedra: usize) -> Fields {
    Fields(vec![(
        "m_Data".into(),
        Field::Struct(Fields(vec![
            (
                "m_Positions".into(),
                Field::Array(
                    (0..positions)
                        .map(|i| Field::Floats(vec![i as f32, 1.0, 2.0]))
                        .collect(),
                ),
            ),
            (
                "m_Tetrahedralization".into(),
                Field::Struct(Fields(vec![(
                    "m_Tetrahedra".into(),
                    Field::Array(
                        (0..tetrahedra)
                            .map(|i| {
                                Field::Struct(Fields(vec![("id".into(), Field::Int(i as i64))]))
                            })
                            .collect(),
                    ),
                )])),
            ),
        ])),
    )])
}

#[test]
#[ignore = "requires exact original Linux Mono metadata and wrappers"]
fn original_light_probes_self_counts_read_only_owned_asset_data() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let f = dir.join(name);
        if f.is_file() {
            vm.load_assembly(&fs::read(f)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let wrong = session::empty_engine_for_target(&version, [320, 180], Some(19));
    bind::install(&mut vm, &wrong);
    assert!(!vm.has_any_binding(LP, COUNT, 1, true));
    assert!(!vm.has_any_binding(LP, CELLS, 1, true));

    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, LP)?;
    let get = vm.find_method(asm, LP, "get_countSelf", 0)?;
    let cells = vm.find_method(asm, LP, "get_cellCountSelf", 0)?;
    assert!(vm.assembly(asm)?.method(get.token)?.body.is_some());
    assert!(vm.assembly(asm)?.method(cells.token)?.body.is_some());
    let mut rows = Vec::new();
    for (positions, tets) in [(4, 1), (7, 3), (0, 0)] {
        let o = vm.new_object(&ty)?;
        let id =
            bind::material::new_asset(&e, &mut vm, o, CLASS, "Probes", fixture(positions, tets))?;
        let value = e.world()?.wrapper(id)?;
        rows.push((id, value));
    }
    for ((id, v), (positions, tets)) in rows.iter().zip([(4, 1), (7, 3), (0, 0)]) {
        assert_eq!(
            vm.invoke(get.clone(), std::slice::from_ref(v))?,
            Some(Value::I32(positions))
        );
        assert_eq!(
            vm.invoke(cells.clone(), std::slice::from_ref(v))?,
            Some(Value::I32(tets))
        );
        assert_eq!(e.world()?.id(v)?, *id);
    }
    let native = vm.find_method(asm, LP, COUNT, 1)?;
    let other = vm.find_type(asm, "UnityEngine.Texture2D")?;
    let t = vm.new_object(&other)?;
    let wrong_type = bind::material::new_asset(&e, &mut vm, t, 28, "Not probes", fixture(10, 9))?;
    for bad in [
        Value::NativeInt(0),
        Value::NativeInt(wrong_type as isize),
        Value::I32(rows[0].0),
    ] {
        assert!(vm.invoke(native.clone(), &[bad]).is_err());
    }
    let id = rows[0].0;
    lifecycle::destroy_now(&e, &mut vm, id)?;
    assert!(vm.invoke(native, &[Value::NativeInt(id as isize)]).is_err());
    assert_eq!(vm.invoke(get, &[rows[1].1.clone()])?, Some(Value::I32(7)));
    println!(
        "{version}: original LightProbes self getters read each asset's baked data; unrelated and retired receivers refused"
    );
    Ok(())
}

#[test]
#[ignore = "requires original Mono UnityEngine.CoreModule wrappers"]
fn original_light_probes_position_and_coefficient_edits() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let path = dir.join(name);
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, LP)?;
    let obj = vm.new_object(&ty)?;
    let this = Value::Object(obj);
    let ctor = vm.find_method(asm, LP, ".ctor", 1).ok();
    let empty = vm.find_method(asm, LP, "Internal_Create", 1).is_ok();
    if let Some(ctor) = ctor {
        vm.invoke(ctor, &[this.clone(), Value::I32(2)])?;
    } else if empty {
        let create = vm.find_method(asm, LP, ".ctor", 0)?;
        vm.invoke(create, std::slice::from_ref(&this))?;
        let created = e.world()?.id(&this)?;
        assert_eq!(super::super::probes(&e, created)?.positions.len(), 0);
    } else {
        bind::material::new_asset(&e, &mut vm, obj, CLASS, "Probes", fixture(2, 0))?;
    }
    let id = e.world()?.id(&this)?;
    let make = |vm: &mut Runtime, values: &[f32]| -> anyhow::Result<Value> {
        let v3 = vm.find_type(asm, "UnityEngine.Vector3")?;
        let mut list = Vec::new();
        for &x in values {
            list.push(e.layouts.make(vm, "UnityEngine.Vector3", &[x, 1., -2.])?);
        }
        Ok(Value::Object(vm.new_array(v3, list)?))
    };
    let update = vm.find_method(asm, LP, "SetPositionsSelf", 2)?;
    let good = make(&mut vm, &[0., 0.05])?;
    if let Ok(set) = vm.find_method(asm, LP, "set_positions", 1) {
        vm.invoke(set, &[this.clone(), good.clone()])?;
    }
    for (xs, check, expected) in [
        (&[0., 0.05][..], 1, 1),
        (&[0., 0.049][..], 1, 0),
        (&[1.][..], 0, 0),
        (&[0., 0.][..], 0, 1),
        (&[0., 4.][..], 1, 1),
    ] {
        let before = super::super::probes(&e, id)?.positions;
        let list = make(&mut vm, xs)?;
        assert_eq!(
            vm.invoke(update.clone(), &[this.clone(), list, Value::I32(check)])?,
            Some(Value::I32(expected))
        );
        if expected == 0 {
            assert_eq!(super::super::probes(&e, id)?.positions, before);
        }
    }
    let get = vm.find_method(asm, LP, "GetPositionsSelf", 0)?;
    let got = vm.invoke(get, std::slice::from_ref(&this))?.unwrap();
    let points = vm.array_values(&got)?;
    assert_eq!(
        e.layouts.vec3(&mut vm, &points[1])?.to_array(),
        [4., 1., -2.]
    );
    if let Ok(get) = vm.find_method(asm, LP, "get_boundingBox", 0) {
        let got = vm
            .invoke(get.clone(), std::slice::from_ref(&this))?
            .unwrap();
        assert_eq!(
            e.layouts.read(&mut vm, "UnityEngine.Bounds", &got)?,
            [2., 1., -2., 2., 0., 0.]
        );
        let set = vm.find_method(asm, LP, "set_boundingBox", 1)?;
        let input = [1., 2., 3., 4., 5., 6.];
        let b = e.layouts.make(&mut vm, "UnityEngine.Bounds", &input)?;
        vm.invoke(set, &[this.clone(), b])?;
        let got = vm.invoke(get, std::slice::from_ref(&this))?.unwrap();
        assert_eq!(e.layouts.read(&mut vm, "UnityEngine.Bounds", &got)?, input);
    }
    let sh = super::super::SH;
    let ty = vm.find_type(asm, sh)?;
    let a = e.layouts.make(&mut vm, sh, &[3.; 27])?;
    let b = e.layouts.make(&mut vm, sh, &[7.; 27])?;
    let one = Value::Object(vm.new_array(ty.clone(), vec![a.clone()])?);
    let two = Value::Object(vm.new_array(ty, vec![a, b])?);
    if let Ok(set) = vm.find_method(asm, LP, "SetBakedCoefficients_Internal", 1) {
        vm.invoke(set, &[this.clone(), one.clone()])?;
        assert_eq!(super::super::probes(&e, id)?.coefficients, [[3.; 27]]);
        vm.invoke(
            vm.find_method(asm, LP, "SetBakedCoefficients_Internal", 1)?,
            &[this.clone(), two.clone()],
        )?;
        assert_eq!(
            super::super::probes(&e, id)?.coefficients,
            [[3.; 27], [7.; 27]]
        );
    }
    if let Ok(set) = vm.find_method(asm, LP, "SetSHCoefficientsSelf", 1) {
        assert_eq!(
            vm.invoke(set.clone(), &[this.clone(), two])?,
            Some(Value::I32(1))
        );
        assert_eq!(vm.invoke(set, &[this.clone(), one])?, Some(Value::I32(0)));
        let get = vm.find_method(asm, LP, "GetSHCoefficientsSelf", 0)?;
        let got = vm.invoke(get, &[this])?.unwrap();
        let rows = vm.array_values(&got)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(e.layouts.read(&mut vm, sh, &rows[1])?, [7.; 27]);
    }
    Ok(())
}

#[test]
#[ignore = "requires original Unity 6000.3+ Mono modules"]
fn original_probe_record_arrays_preserve_fixed_buffers_and_sorted_indices() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
    ] {
        let path = dir.join(name);
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, LP)?;
    let obj = vm.new_object(&ty)?;
    let this = Value::Object(obj);
    let id = bind::material::new_asset(&e, &mut vm, obj, CLASS, "Probes", fixture(4, 0))?;
    for (name, ty) in [
        ("hullRays", "UnityEngine.Vector3"),
        ("tetrahedra", "UnityEngine.Tetrahedron"),
        ("bakedLightOcclusion", "UnityEngine.LightProbeOcclusion"),
        ("probeSets", "UnityEngine.ProbeSetIndex"),
        (
            "nonTetrahedralizedProbeSetIndexMap",
            "UnityEngine.LightProbes+Hash128IntPair",
        ),
    ] {
        let set = vm.find_method(asm, LP, &format!("set_{name}"), 1)?;
        let get = vm.find_method(asm, LP, &format!("get_{name}"), 0)?;
        let ty = e.managed_type(&vm, ty)?;
        let n = vm
            .unmanaged_size(&ty)?
            .context("probe row must be blittable")?;
        println!("{version}: {name} {n} bytes");
        let mut bytes = vec![0u8; n];
        let mut images = Vec::new();
        match name {
            "hullRays" => bytes[8..12].copy_from_slice(&(-5.25f32).to_ne_bytes()),
            "tetrahedra" => {
                for i in 0..4usize {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&(i as i32).to_ne_bytes());
                    bytes[16 + i * 4..20 + i * 4].copy_from_slice(&(-1i32).to_ne_bytes());
                }
                for i in 0..12usize {
                    bytes[32 + i * 4..36 + i * 4].copy_from_slice(&(i as f32 + 0.25).to_ne_bytes());
                }
                if n > 80 {
                    bytes[80] = 1;
                }
            }
            "bakedLightOcclusion" => {
                bytes[12..16].copy_from_slice(&789i32.to_ne_bytes());
                bytes[28..32].copy_from_slice(&0.75f32.to_ne_bytes());
                bytes[32..36].copy_from_slice(&[0xff, 0, 2, 3]);
            }
            "probeSets" => {
                bytes[15] = 0xf1;
                bytes[16] = 2;
                bytes[20] = 13;
            }
            _ => {
                for (key, index) in [(4, 2), (1, 3), (4, 7)] {
                    bytes[0] = key;
                    bytes[16] = index;
                    images.push(bytes.clone());
                }
            }
        }
        if images.is_empty() {
            images.push(bytes);
        }
        let mut values = Vec::new();
        for image in &images {
            let val = vm.native_value_from_image(&ty, image)?;
            assert_eq!(vm.native_value_image(&ty, &val)?, *image, "CLR {name}");
            values.push(val);
        }
        let input = Value::Object(vm.new_array(ty.clone(), values)?);
        vm.invoke(set.clone(), &[this.clone(), input])?;
        let result = vm
            .invoke(get.clone(), std::slice::from_ref(&this))?
            .unwrap();
        let output = vm.array_values(&result)?;
        if images.len() == 3 {
            images.remove(0);
        }
        assert_eq!(output.len(), images.len());
        for (v, expected) in output.iter().zip(&images) {
            assert_eq!(vm.native_value_image(&ty, v)?, *expected, "{name}");
        }
        let parsed = super::super::probes(&e, id)?;
        match name {
            "hullRays" => assert_eq!(parsed.rays[0].z, -5.25),
            "tetrahedra" => {
                assert_eq!(parsed.tets[0].indices, [0, 1, 2, 3]);
                assert_eq!(parsed.tets[0].matrix[11], 11.25);
            }
            "bakedLightOcclusion" => assert_eq!(parsed.occlusion[0][3], (0.75, 3)),
            _ => (),
        }
        let empty = Value::Object(vm.new_array(ty, vec![])?);
        vm.invoke(set, &[this.clone(), empty])?;
        let got = vm.invoke(get, std::slice::from_ref(&this))?.unwrap();
        assert!(vm.array_values(&got)?.is_empty());
    }
    Ok(())
}
