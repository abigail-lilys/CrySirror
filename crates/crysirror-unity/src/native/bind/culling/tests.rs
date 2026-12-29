// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
fn frustum_and_last_distance_both_control_visibility() {
    let planes = frustum_planes(Mat4::IDENTITY);
    let check = |x, r, limits: &[f32]| classify(Some(&planes), Vec3::ZERO, limits, Vec3::X * x, r);
    assert_eq!(check(0.8, 0.1, &[0.5]), 1);
    assert_eq!(check(0.8, 0.4, &[0.5]), VISIBLE);
    assert_eq!(check(0.8, 0.1, &[0.5, f32::INFINITY]), VISIBLE | 1);
    assert_eq!(check(1.4, 0.1, &[]), 0);
    assert_eq!(check(1.1, 0.2, &[]), VISIBLE);
}

#[test]
#[ignore = "original UnityEngine.CoreModule and runtime libraries"]
fn original_culling_group() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["mscorlib", "netstandard", "UnityEngine.ScriptingModule"] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, CG)?;
    let obj = vm.new_object(&ty)?;
    let _hold = vm.root(obj)?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, CG, name, args.len())?;
        let mut a = vec![Value::Object(obj)];
        a.extend_from_slice(args);
        vm.invoke(m, &a)
    };
    call(&mut vm, ".ctor", &[])?;
    assert_eq!(call(&mut vm, "get_enabled", &[])?, Some(Value::I32(1)));
    let sphere = vm.find_type(asm, "UnityEngine.BoundingSphere")?;
    let make = |vm: &mut Runtime, x: f32| -> R<Value> {
        let default = vm.default_value(&sphere)?;
        let key = ManagedByRef::Boxed(vm.box_value(default, &sphere)?.as_object()?);
        let pos = e.layouts.new_vec3(vm, Vec3::X * x)?;
        let m = vm.find_method(asm, "UnityEngine.BoundingSphere", ".ctor", 2)?;
        vm.invoke(m, &[Value::ByRef(key.clone()), pos, Value::F32(1.)])?;
        vm.read_byref(&key)
    };
    let values = [2., 5., 12.]
        .into_iter()
        .map(|x| make(&mut vm, x))
        .collect::<R<Vec<_>>>()?;
    let array = vm.new_array(sphere.clone(), values)?;
    call(&mut vm, "SetBoundingSpheres", &[Value::Object(array)])?;
    call(&mut vm, "SetBoundingSphereCount", &[Value::I32(3)])?;
    let float = vm.builtin("System.Single");
    let distances = vm.new_array(float, vec![Value::F32(3.), Value::F32(8.)])?;
    call(&mut vm, "SetBoundingDistances", &[Value::Object(distances)])?;
    let bands = |vm: &mut Runtime| -> anyhow::Result<_> {
        frame(&e, vm)?;
        let mut out = vec![];
        for i in 0..3 {
            out.push(
                call(vm, "GetDistance", &[Value::I32(i)])?
                    .unwrap()
                    .as_i32()?,
            );
        }
        Ok(out)
    };
    assert_eq!(bands(&mut vm)?, [0, 1, 2]);
    let other = session::empty_engine_for_target(&version, [320, 180], Some(24));
    assert!(groups(&other)?.0.is_empty());
    call(&mut vm, "set_enabled", &[Value::I32(0)])?;
    let moved = make(&mut vm, 1.)?;
    vm.write_byref(&ManagedByRef::ArrayElement { array, index: 1 }, moved)?;
    assert_eq!(bands(&mut vm)?, [0, 1, 2]);
    call(&mut vm, "set_enabled", &[Value::I32(1)])?;
    assert_eq!(bands(&mut vm)?, [0, 0, 2]);
    let int = vm.builtin("System.Int32");
    let result = Value::Object(vm.new_array(int, vec![Value::I32(-1); 2])?);
    assert_eq!(
        call(
            &mut vm,
            "QueryIndices",
            &[Value::I32(0), Value::I32(0), result.clone(), Value::I32(1)]
        )?,
        Some(Value::I32(1))
    );
    assert_eq!(vm.array_values(&result)?, [Value::I32(1), Value::I32(-1)]);
    call(&mut vm, "Dispose", &[])?;
    assert!(groups(&e)?.0.is_empty());
    Ok(())
}
