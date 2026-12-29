// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::Context;
use glam::{Mat4, Vec3};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires exact original standalone Unity Mono modules"]
fn original_mesh_skin_readback_preserves_record_width_and_releases_native_copy()
-> anyhow::Result<()> {
    let v = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(name).is_file() {
            vm.load_assembly(&fs::read(dir.join(name))?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&v, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    let mesh_ty = vm.find_type(asm, MESH)?;
    let obj = Value::Object(vm.new_object(&mesh_ty)?);
    let _obj = vm.root(obj.as_object()?)?;
    let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&obj))?;
    let p = vm.find_type(asm, "UnityEngine.Vector3")?;
    let data = [Vec3::ZERO, Vec3::Y]
        .iter()
        .map(|x| e.layouts.new_vec3(&mut vm, *x))
        .collect::<R<_>>()?;
    let verts = Value::Object(vm.new_array(p, data)?);
    let write_vertices = vm.find_method(asm, MESH, "set_vertices", 1)?;
    vm.invoke(write_vertices, &[obj.clone(), verts])?;

    let get_pose = vm.find_method(asm, MESH, "get_bindposes", 0)?;
    let get_weights = vm.find_method(asm, MESH, "get_boneWeights", 0)?;
    let set_pose = vm.find_method(asm, MESH, "set_bindposes", 1)?;
    let set_weights = vm.find_method(asm, MESH, "set_boneWeights", 1)?;
    for h in [&get_pose, &get_weights, &set_pose, &set_weights] {
        assert!(vm.assembly(asm)?.method(h.token)?.body.is_some());
    }
    let mt = vm.find_type(asm, MATRIX)?;
    let wt = vm.find_type(asm, WEIGHT)?;
    let mat_rows = [
        Mat4::from_translation(Vec3::new(13., 3., -7.)).to_cols_array(),
        Mat4::from_scale(Vec3::new(0.25, 0.5, 2.)).to_cols_array(),
        Mat4::from_translation(Vec3::new(-2., 0., 1.)).to_cols_array(),
        Mat4::from_scale(Vec3::new(2., 3., 4.)).to_cols_array(),
    ];
    let weights = [
        [0.75, 0.25, 0., 0., 1., 3., 0., 0.],
        [0.5, 0.3125, 0.125, 0.0625, 3., 2., 1., 0.],
    ];
    let read = |vm: &mut Runtime, h: &crysirror_dotnet::clr::MethodHandle| {
        vm.invoke(h.clone(), std::slice::from_ref(&obj))?
            .context("original typed Mesh array result")
    };
    for getter in [&get_pose, &get_weights] {
        let empty = read(&mut vm, getter)?;
        assert!(vm.array_values(&empty)?.is_empty());
    }
    let make_array =
        |vm: &mut Runtime, ty: &TypeHandle, label: &str, rows: Vec<&[f32]>| -> R<Value> {
            let values = rows
                .iter()
                .map(|row| e.layouts.make(vm, label, row))
                .collect::<R<_>>()?;
            Ok(Value::Object(vm.new_array(ty.clone(), values)?))
        };
    let pa = make_array(
        &mut vm,
        &mt,
        MATRIX,
        mat_rows.iter().map(|r| r.as_slice()).collect(),
    )?;
    vm.invoke(set_pose.clone(), &[obj.clone(), pa])?;
    let wa = make_array(
        &mut vm,
        &wt,
        WEIGHT,
        weights.iter().map(|r| r.as_slice()).collect(),
    )?;
    vm.invoke(set_weights.clone(), &[obj.clone(), wa])?;
    let matrices = read(&mut vm, &get_pose)?;
    let _matrices = vm.root(matrices.as_object()?)?;
    let influences = read(&mut vm, &get_weights)?;
    let _influences = vm.root(influences.as_object()?)?;
    let assert_read = |vm: &mut Runtime,
                       item: &Value,
                       label: &str,
                       reference: Vec<&[f32]>|
     -> anyhow::Result<()> {
        let rows = vm.array_values(item)?;
        assert_eq!(rows.len(), reference.len(), "count is records, not words");
        for (v, expected) in rows.iter().zip(reference) {
            assert_eq!(
                e.layouts.read(vm, label, v)?.as_slice(),
                expected,
                "{label}"
            );
        }
        Ok(())
    };
    // Exercise the original NativeArray overload, including both sides
    // of the managed IsCreated guard and lifetime of the native copy.
    {
        use crysirror_dotnet::clr::value::ManagedByRef;
        let mut array = e.managed_type(&vm, "Unity.Collections.NativeArray`1")?;
        array.generic_args = vec![mt.clone()].into();
        let int = vm.builtin("System.Int32");
        let allocator = e.managed_type(&vm, "Unity.Collections.Allocator")?;
        let options = e.managed_type(&vm, "Unity.Collections.NativeArrayOptions")?;
        let ctor =
            vm.find_method_by_signature(&array, ".ctor", &[int.clone(), allocator, options])?;
        let write = vm.find_method_by_signature(&array, "set_Item", &[int, mt.clone()])?;
        let dispose = vm.find_method_by_signature(&array, "Dispose", &[])?;
        let send =
            vm.find_method_by_signature(&mesh_ty, "SetBindposes", std::slice::from_ref(&array))?;
        let initial = vm.default_value(&array)?;
        let carrier = vm.new_array(array, vec![initial.clone()])?;
        let _root = vm.root(carrier)?;
        let slot = ManagedByRef::ArrayElement {
            array: carrier,
            index: 0,
        };
        let reference = Value::ByRef(slot.clone());
        let fail = vm
            .invoke(send.clone(), &[obj.clone(), initial])
            .unwrap_err();
        assert!(fail.to_string().contains("ArgumentException"), "{fail}");
        vm.invoke(
            ctor,
            &[
                reference.clone(),
                Value::I32(2),
                Value::I32(3),
                Value::I32(1),
            ],
        )?;
        for (index, row) in [3, 0].into_iter().enumerate() {
            let item = e.layouts.make(&mut vm, MATRIX, &mat_rows[row])?;
            vm.invoke(
                write.clone(),
                &[reference.clone(), Value::I32(index as i32), item],
            )?;
        }
        let poses = vm.read_byref(&slot)?;
        vm.invoke(send.clone(), &[obj.clone(), poses.clone()])?;
        vm.invoke(dispose, &[reference])?;
        assert!(vm.invoke(send, &[obj.clone(), poses]).is_err());
        let copy = read(&mut vm, &get_pose)?;
        assert_read(&mut vm, &copy, MATRIX, vec![&mat_rows[3], &mat_rows[0]])?;
        vm.invoke(set_pose.clone(), &[obj.clone(), matrices.clone()])?;
    }
    let native_baseline = vm.resource_usage()?.native_buffer_bytes;
    for _ in 0..8 {
        assert_read(
            &mut vm,
            &matrices,
            MATRIX,
            mat_rows.iter().map(|r| r.as_slice()).collect(),
        )?;
        let again = read(&mut vm, &get_pose)?;
        assert_ne!(again, matrices);
        assert_read(
            &mut vm,
            &again,
            MATRIX,
            mat_rows.iter().map(|r| r.as_slice()).collect(),
        )?;
        let again = read(&mut vm, &get_weights)?;
        assert_ne!(again, influences);
        assert_read(
            &mut vm,
            &again,
            WEIGHT,
            weights.iter().map(|r| r.as_slice()).collect(),
        )?;
        assert_eq!(vm.resource_usage()?.native_buffer_bytes, native_baseline);
    }
    vm.invoke(set_pose, &[obj.clone(), Value::Null])?;
    vm.invoke(set_weights, &[obj.clone(), Value::Null])?;
    vm.collect_garbage()?;
    for getter in [&get_pose, &get_weights] {
        let empty = read(&mut vm, getter)?;
        assert!(vm.array_values(&empty)?.is_empty());
    }
    assert_read(
        &mut vm,
        &matrices,
        MATRIX,
        mat_rows.iter().map(|r| r.as_slice()).collect(),
    )?;
    assert_read(
        &mut vm,
        &influences,
        WEIGHT,
        weights.iter().map(|r| r.as_slice()).collect(),
    )?;
    println!(
        "{v}: original Mesh skin CIL copies typed matrix and weight records, restores native ownership budget and retains old arrays after clear"
    );
    Ok(())
}

#[test]
#[ignore = "requires exact original standalone Unity Mono modules"]
fn original_mesh_skin_nonalloc_keeps_owned_array_and_list_backing() -> anyhow::Result<()> {
    let v = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(name).is_file() {
            vm.load_assembly(&fs::read(dir.join(name))?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&v, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    let mesh_ty = vm.find_type(asm, MESH)?;
    let obj = Value::Object(vm.new_object(&mesh_ty)?);
    let _obj = vm.root(obj.as_object()?)?;
    let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&obj))?;
    let vec3_ty = vm.find_type(asm, "UnityEngine.Vector3")?;
    let data = [Vec3::Z, Vec3::Y]
        .iter()
        .map(|x| e.layouts.new_vec3(&mut vm, *x))
        .collect::<R<_>>()?;
    let verts = Value::Object(vm.new_array(vec3_ty, data)?);
    let write_vertices = vm.find_method(asm, MESH, "set_vertices", 1)?;
    vm.invoke(write_vertices, &[obj.clone(), verts])?;

    let matrices = [
        Mat4::from_translation(Vec3::new(9., 3., -1.)).to_cols_array(),
        Mat4::from_scale(Vec3::new(0.25, 2., 0.5)).to_cols_array(),
    ];
    let weights = [
        [0.75, 0.25, 0., 0., 0., 1., 0., 0.],
        [0.5, 0.5, 0., 0., 1., 0., 0., 0.],
    ];
    for (element, original_setter, private_cil, public_list, expected) in [
        (
            MATRIX,
            "set_bindposes",
            "GetBindposesNonAllocImpl",
            "GetBindposes",
            matrices.iter().map(|r| r.as_slice()).collect::<Vec<_>>(),
        ),
        (
            WEIGHT,
            "set_boneWeights",
            "GetBoneWeightsNonAllocImpl",
            "GetBoneWeights",
            weights.iter().map(|r| r.as_slice()).collect::<Vec<_>>(),
        ),
    ] {
        let element_ty = vm.find_type(asm, element)?;
        let seed = expected
            .iter()
            .map(|r| e.layouts.make(&mut vm, element, r))
            .collect::<R<Vec<_>>>()?;
        let source = Value::Object(vm.new_array(element_ty.clone(), seed)?);
        let set = vm.find_method(asm, MESH, original_setter, 1)?;
        vm.invoke(set, &[obj.clone(), source])?;

        let filler = vm.default_value(&element_ty)?;
        let direct = Value::Object(vm.new_array(element_ty.clone(), vec![filler.clone(); 4])?);
        let _direct = vm.root(direct.as_object()?)?;
        let array_method = vm.find_method(asm, MESH, private_cil, 1)?;
        assert!(vm.assembly(asm)?.method(array_method.token)?.body.is_some());
        let native_bytes = vm.resource_usage()?.native_buffer_bytes;
        vm.invoke(array_method.clone(), &[obj.clone(), direct.clone()])?;
        let rows = vm.array_values(&direct)?;
        assert_eq!(&rows[2..], [filler.clone(), filler.clone()]);
        for (actual, want) in rows.iter().take(2).zip(&expected) {
            assert_eq!(e.layouts.read(&mut vm, element, actual)?.as_slice(), *want);
        }
        assert_eq!(vm.resource_usage()?.native_buffer_bytes, native_bytes);
        let short = Value::Object(vm.new_array(element_ty.clone(), vec![filler.clone()])?);
        let _short = vm.root(short.as_object()?)?;
        assert!(
            vm.invoke(array_method, &[obj.clone(), short.clone()])
                .is_err()
        );
        assert_eq!(vm.array_values(&short)?, [filler.clone()]);

        let mut list_ty = vm.builtin("System.Collections.Generic.List`1");
        list_ty.generic_args = vec![element_ty].into();
        let list = vm.new_list(&list_ty, vec![filler; 8])?;
        let _list = vm.root(list)?;
        let (old_back, _) = vm.list_backing(list)?;
        let _back = vm.root(old_back)?;
        let get = vm.find_method_by_signature(&mesh_ty, public_list, &[list_ty])?;
        assert!(vm.assembly(asm)?.method(get.token)?.body.is_some());
        vm.invoke(get, &[obj.clone(), Value::Object(list)])?;
        let (backing, n) = vm.list_backing(list)?;
        assert_eq!(n, 2);
        assert_eq!(
            backing, old_back,
            "preallocated List backing must be reused"
        );
        let rows = vm.array_values(&Value::Object(backing))?;
        for (actual, want) in rows.iter().take(n).zip(&expected) {
            assert_eq!(e.layouts.read(&mut vm, element, actual)?.as_slice(), *want);
        }
        assert_eq!(vm.resource_usage()?.native_buffer_bytes, native_bytes);
    }
    println!(
        "{v}: original Mesh skin nonalloc APIs reuse List backing, copy records into pinned arrays and preserve tail on verified inputs"
    );
    Ok(())
}
