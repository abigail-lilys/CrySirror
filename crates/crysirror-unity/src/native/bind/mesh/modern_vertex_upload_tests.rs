// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::Context;
use crysirror_dotnet::clr::{MethodHandle, value::ManagedByRef};
use glam::Vec3;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires exact original standalone Unity Mono assemblies"]
fn original_mesh_vertex_upload_changes_real_stream_bytes_and_positions() -> anyhow::Result<()> {
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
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
    let original = fs::read(dir.join("UnityEngine.CoreModule.dll"))?;
    let asm = vm.load_assembly(&original)?;
    let wrong = session::empty_engine_for_target(&version, [640, 480], Some(19));
    install(&mut vm, &wrong);
    assert!(!vm.has_any_binding(MESH, SET, 8, true));
    if matches!(version.as_str(), "6000.6.12f1" | "6000.7.0f1") {
        let mut no_companion = Runtime::with_game_config(Default::default());
        no_companion.load_assembly(&original)?;
        install(
            &mut no_companion,
            &session::empty_engine_for_target(&version, [640, 480], Some(24)),
        );
        assert!(!no_companion.has_any_binding(MESH, SET, 8, true));
    }
    let e = session::empty_engine_for_target(&version, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    assert!(vm.has_any_binding(MESH, SET, 8, true));
    let owner = vm.find_type(asm, MESH)?;
    let m = Value::Object(vm.new_object(&owner)?);
    let _m = vm.root(m.as_object()?)?;
    let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&m))?;
    let id = e.world()?.id(&m)?;
    let setter = {
        let module = vm.assembly(asm)?;
        module.type_def(owner.token)?.methods.iter().copied().find(|&m| {
            module.method(m).is_ok_and(|d| {
                d.name == "SetVertexBufferData"
                    && d.signature.generic_arity == 1
                    && d.signature.params.len() == 6
                    && matches!(d.signature.params.first(), Some(TypeSig::SzArray(a)) if **a == TypeSig::MVar(0))
                    && d.body.is_some()
            })
        }).context("original public Mesh.SetVertexBufferData<T>(T[])")?
    };
    let cfg = "UnityEngine.Rendering.VertexAttributeDescriptor";
    let ty = vm.find_type(asm, cfg)?;
    let arg = vm.signature_type(
        asm,
        &TypeSig::SzArray(Box::new(TypeSig::ValueType(ty.token))),
        &[],
        &[],
    )?;
    let int = vm.builtin("System.Int32");
    let configure = vm.find_method_by_signature(&owner, "SetVertexBufferParams", &[int, arg])?;
    let desc = [[0.0, 0.0, 3.0, 0.0], [3.0, 2.0, 4.0, 1.0]];
    let vals = desc
        .iter()
        .map(|r| e.layouts.make(&mut vm, cfg, r))
        .collect::<R<Vec<_>>>()?;
    let layout = Value::Object(vm.new_array(ty, vals)?);
    vm.invoke(configure, &[m.clone(), Value::I32(3), layout])?;
    let write =
        |t: TypeHandle, vm: &mut Runtime, data: Value, range: [i32; 5]| -> R<Option<Value>> {
            let mut method = MethodHandle::new(asm, setter);
            method.method_args = vec![t].into();
            let mut args = vec![m.clone(), data];
            args.extend(range.into_iter().map(Value::I32));
            vm.invoke(method, &args)
        };
    let vector = vm.find_type(asm, "UnityEngine.Vector3")?;
    let values = [
        [-99.0, -99.0, -99.0],
        [1.0, 2.0, 3.0],
        [4.0, 5.0, 6.0],
        [7.0, 8.0, 9.0],
    ]
    .iter()
    .map(|r| e.layouts.make(&mut vm, "UnityEngine.Vector3", r))
    .collect::<R<Vec<_>>>()?;
    let data = Value::Object(vm.new_array(vector.clone(), values)?);
    let _data = vm.root(data.as_object()?)?;
    write(vector, &mut vm, data.clone(), [1, 0, 3, 0, 0]).context("original Vector3[] upload")?;
    let before = super::super::mesh(&e, id)?;
    assert_eq!(
        before.positions,
        [
            Vec3::new(1., 2., 3.),
            Vec3::new(4., 5., 6.),
            Vec3::new(7., 8., 9.)
        ]
    );
    let before_revision = before.revision;
    drop(before);

    let float = vm.builtin("System.Single");
    let values = Value::Object(vm.new_array(
        float.clone(),
        [99., 42., -24.].into_iter().map(Value::F32).collect(),
    )?);
    let _float = vm.root(values.as_object()?)?;
    // Two scalar elements straddle a boundary between 12-byte positions.
    write(float.clone(), &mut vm, values.clone(), [1, 2, 2, 0, 0])
        .context("original float[] byte window")?;
    let after = super::super::mesh(&e, id)?;
    assert!(after.revision > before_revision);
    let expected = [
        Vec3::new(1., 2., 42.),
        Vec3::new(-24., 5., 6.),
        Vec3::new(7., 8., 9.),
    ];
    assert_eq!(after.positions, expected);
    drop(after);

    let color = vm.find_type(asm, "UnityEngine.Color32")?;
    let rows = [
        [99., 99., 99., 99.],
        [1., 2., 3., 4.],
        [5., 6., 7., 8.],
        [9., 10., 11., 12.],
    ];
    let rows = rows
        .iter()
        .map(|r| e.layouts.make(&mut vm, "UnityEngine.Color32", r))
        .collect::<R<Vec<_>>>()?;
    let rgba = Value::Object(vm.new_array(color.clone(), rows)?);
    write(color, &mut vm, rgba, [1, 0, 3, 1, 0])
        .context("original Color32[] upload to stream 1")?;
    let byte = vm.builtin("System.Byte");
    let bytes = Value::Object(vm.new_array(
        byte.clone(),
        [200, 17, 19].into_iter().map(Value::I32).collect(),
    )?);
    write(byte, &mut vm, bytes, [1, 5, 2, 1, 0]).context("original byte[] packed stream write")?;
    let image = buffers::vertex_image(&e, id)?;
    assert_eq!(image.stride, 12);
    assert_eq!(
        &image.bytes[48..],
        &[1, 2, 3, 4, 5, 17, 19, 8, 9, 10, 11, 12]
    );
    assert_eq!(super::super::mesh(&e, id)?.positions, expected);
    let get = vm.find_method(asm, MESH, "get_vertices", 0)?;
    let result = vm
        .invoke(get, std::slice::from_ref(&m))?
        .context("original Mesh.vertices getter")?;
    let xyz = vm.array_values(&result)?;
    for (value, vec) in xyz.iter().zip(expected) {
        assert_eq!(
            e.layouts.read(&mut vm, "UnityEngine.Vector3", value)?,
            vec.to_array()
        );
    }

    let stable = super::super::mesh(&e, id)?.revision;
    // Managed source bounds, raw destination bounds, flag gate, bad stream.
    for bad in [
        [2, 0, 2, 0, 0],
        [0, 8, 2, 0, 0],
        [0, 0, 1, 0, 1],
        [0, 0, 1, 4, 0],
    ] {
        assert!(
            write(float.clone(), &mut vm, values.clone(), bad).is_err(),
            "{bad:?}"
        );
    }
    let nan = Value::Object(vm.new_array(float.clone(), vec![Value::F32(f32::NAN)])?);
    assert!(write(float.clone(), &mut vm, nan, [0, 0, 1, 0, 0]).is_err());
    write(float.clone(), &mut vm, values.clone(), [3, 900, 0, 9, 0])?;
    assert_eq!(super::super::mesh(&e, id)?.revision, stable);
    assert_eq!(buffers::vertex_image(&e, id)?.bytes, image.bytes);

    let direct = vm.find_method(asm, MESH, SET, 8)?;
    let sig = vm.assembly(asm)?.method(direct.token)?.signature.params[2].clone();
    if let Some((_, span)) = managed_utf16::parameter(&mut vm, asm, &sig) {
        let blank = vm.default_value(&span)?;
        let storage = vm.new_array(span, vec![blank])?;
        let _storage = vm.root(storage)?;
        let reference = Value::ByRef(ManagedByRef::ArrayElement {
            array: storage,
            index: 0,
        });
        let short = vm.allocate_domain_storage(4, 4)?;
        for (begin, length) in [(1isize, 12), (short as isize, 12), (short as isize, 3)] {
            crate::native::bind::extras::put_fields(
                &mut vm,
                &reference,
                &[
                    ("begin", Value::NativeInt(begin)),
                    ("length", Value::I32(length)),
                ],
            )?;
            assert!(
                vm.invoke(
                    direct.clone(),
                    &[
                        Value::NativeInt(id as isize),
                        Value::I32(0),
                        reference.clone(),
                        Value::I32(0),
                        Value::I32(0),
                        Value::I32(1),
                        Value::I32(12),
                        Value::I32(0),
                    ]
                )
                .is_err(),
                "foreign/short/unaligned managed byte range accepted"
            );
        }
        assert_eq!(super::super::mesh(&e, id)?.revision, stable);
    }
    let seal = vm.find_method(asm, MESH, "UploadMeshData", 1)?;
    vm.invoke(seal, &[m.clone(), Value::I32(1)])?;
    assert!(write(float, &mut vm, values, [0, 0, 1, 0, 0]).is_err());
    assert_eq!(super::super::mesh(&e, id)?.positions, expected);
    let colors = vm.find_type(asm, "UnityEngine.Color32")?;
    let raw = vec![99, 99, 99, 99, 1, 0, 3, 255, 5, 6, 128, 8, 9, 10, 11, 12];
    let rgba = Value::Object(vm.array_from_native_image(&colors, &[4], raw)?);
    super::super::set_channel(&e, &mut vm, id, 3, &rgba, 2, 1)?;
    let scale = 1.0f32 / 255.;
    assert_eq!(super::super::mesh(&e, id)?.colors, vec![
        [scale, 0., 3. * scale, 1.],
        [5. * scale, 6. * scale, 128. * scale, 8. * scale],
    ]);
    println!(
        "{version}: original Mesh CIL writes live byte windows across position records and packed color stream; rejected input leaves existing revision unchanged"
    );
    Ok(())
}

#[test]
#[ignore = "requires original standalone Unity Mono managed modules"]
fn original_native_array_mesh_upload_uses_tracked_memory_until_dispose() -> anyhow::Result<()> {
    const UTIL: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var_os("UNITY_FRAMEWORK_DIR").context("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let mut kernel = None;
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(name).is_file() {
            let asm = vm.load_assembly(&fs::read(dir.join(name))?)?;
            if name == "UnityEngine.ManagedKernelModule.dll" {
                kernel = Some(asm);
            }
        }
    }
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let imports = if version == "6000.7.0f1" {
        kernel.context("exact .7 ManagedKernelModule")?
    } else {
        core
    };
    let wrong = session::empty_engine_for_target(&version, [640, 480], Some(19));
    bind::install(&mut vm, &wrong);
    assert!(!vm.has_any_binding(UTIL, "FreeTracked", 2, true));
    assert!(!vm.has_any_binding(MESH, SET_TRACKED, 8, true));

    let owner = session::empty_engine_for_target(&version, [640, 480], Some(24));
    bind::install(&mut vm, &owner);
    assert!(vm.has_any_binding(UTIL, "FreeTracked", 2, true));
    assert!(vm.has_any_binding(MESH, SET_TRACKED, 8, true));
    let vector = vm.find_type(core, "UnityEngine.Vector3")?;
    let mut native = vm.find_type(imports, "Unity.Collections.NativeArray`1")?;
    native.generic_args = vec![vector.clone()].into();
    let allocator = vm.find_type(imports, "Unity.Collections.Allocator")?;
    let options = vm.find_type(imports, "Unity.Collections.NativeArrayOptions")?;
    let i32t = vm.builtin("System.Int32");
    let new = vm.find_method_by_signature(&native, ".ctor", &[i32t.clone(), allocator, options])?;
    let set_item =
        vm.find_method_by_signature(&native, "set_Item", &[i32t.clone(), vector.clone()])?;
    let dispose = vm.find_method_by_signature(&native, "Dispose", &[])?;
    for m in [&new, &set_item, &dispose] {
        assert!(vm.assembly(imports)?.method(m.token)?.body.is_some());
    }
    let initial = vm.default_value(&native)?;
    let carrier = vm.new_array(native.clone(), vec![initial])?;
    let _carrier = vm.root(carrier)?;
    let b = ManagedByRef::ArrayElement {
        array: carrier,
        index: 0,
    };
    let narray = Value::ByRef(b.clone());
    vm.invoke(
        new,
        &[narray.clone(), Value::I32(3), Value::I32(4), Value::I32(1)],
    )
    .context("original Persistent NativeArray<Vector3> constructor")?;
    let allocation = vm.read_byref(&b)?;
    let raw = get_field(&mut vm, &allocation, "m_Buffer")?;
    let begin = raw.as_native_int()? as usize;
    assert_ne!(begin, 0);
    assert_eq!(vm.read_native(begin, 36)?, [0; 36]);

    let initial = [[-9., -9., -9.], [1., 2., 3.], [4., 5., 6.]];
    for (i, a) in initial.iter().enumerate() {
        let value = owner.layouts.make(&mut vm, "UnityEngine.Vector3", a)?;
        vm.invoke(
            set_item.clone(),
            &[narray.clone(), Value::I32(i as i32), value],
        )?;
    }

    let mesh_ty = vm.find_type(core, MESH)?;
    let mesh = Value::Object(vm.new_object(&mesh_ty)?);
    let _mesh = vm.root(mesh.as_object()?)?;
    let construct = vm.find_method(core, MESH, ".ctor", 0)?;
    vm.invoke(construct, std::slice::from_ref(&mesh))?;
    let id = owner.world()?.id(&mesh)?;
    let layout = "UnityEngine.Rendering.VertexAttributeDescriptor";
    let desc = vm.find_type(core, layout)?;
    let arr = vm.sz_array_type(&desc)?;
    let configure = vm.find_method_by_signature(&mesh_ty, "SetVertexBufferParams", &[i32t, arr])?;
    let position = owner.layouts.make(&mut vm, layout, &[0., 0., 3., 0.])?;
    let arg = Value::Object(vm.new_array(desc, vec![position])?);
    vm.invoke(configure, &[mesh.clone(), Value::I32(3), arg])?;
    let upload = {
        let m = vm.assembly(core)?;
        let token = m
            .type_def(mesh_ty.token)?
            .methods
            .iter()
            .copied()
            .find(|&t| {
                m.method(t).is_ok_and(|d| {
                    d.name == "SetVertexBufferData"
                        && d.signature.generic_arity == 1
                        && d.body.is_some()
                        && matches!(
                            d.signature.params.first(),
                            Some(TypeSig::GenericInst {
                                is_value_type: true,
                                ..
                            })
                        )
                })
            })
            .context("original SetVertexBufferData(NativeArray<T>)")?;
        let mut h = MethodHandle::new(core, token);
        h.method_args = vec![vector].into();
        h
    };
    let owned_source = vm.read_byref(&b)?;
    vm.invoke(
        upload,
        &[
            mesh.clone(),
            owned_source,
            Value::I32(1),
            Value::I32(1),
            Value::I32(2),
            Value::I32(0),
            Value::I32(0),
        ],
    )
    .context("original public NativeArray vertex write")?;
    let expected = [Vec3::ZERO, Vec3::new(1., 2., 3.), Vec3::new(4., 5., 6.)];
    let snapshot = super::super::mesh(&owner, id)?;
    assert_eq!(snapshot.positions, expected);
    let revision = snapshot.revision;
    drop(snapshot);

    let private = vm.find_method(core, MESH, SET_TRACKED, 8)?;
    let unchecked = vm.allocate_domain_storage(32, 16)?;
    for (from, start, count) in [
        (1isize, 0, 1),
        (unchecked as isize, 0, 1),
        (begin as isize, 2, 2),
    ] {
        assert!(
            vm.invoke(
                private.clone(),
                &[
                    Value::NativeInt(id as isize),
                    Value::I32(0),
                    Value::NativeInt(from),
                    Value::I32(start),
                    Value::I32(0),
                    Value::I32(count),
                    Value::I32(12),
                    Value::I32(0),
                ]
            )
            .is_err(),
            "unowned or out-of-range NativeArray accepted"
        );
    }
    let utility = vm.find_type(imports, UTIL)?;
    let void_ptr = vm.signature_type(
        imports,
        &TypeSig::Ptr(Box::new(TypeSig::Void)),
        &[],
        &[],
    )?;
    let allocator = vm.find_type(imports, "Unity.Collections.Allocator")?;
    let free = vm.find_method_by_signature(&utility, "FreeTracked", &[void_ptr, allocator])?;
    assert!(vm.assembly(imports)?.method(free.token)?.body.is_none());
    assert!(vm.invoke(free, &[raw.clone(), Value::I32(2)]).is_err());
    assert!(vm.check_owned_guest_range(begin, 36).is_ok());
    vm.invoke(dispose, &[narray])
        .context("original NativeArray.Dispose")?;
    assert!(vm.check_owned_guest_range(begin, 36).is_err());
    assert!(
        vm.invoke(
            private,
            &[
                Value::NativeInt(id as isize),
                Value::I32(0),
                raw,
                Value::I32(0),
                Value::I32(0),
                Value::I32(1),
                Value::I32(12),
                Value::I32(0),
            ]
        )
        .is_err()
    );
    assert_eq!(super::super::mesh(&owner, id)?.revision, revision);
    assert_eq!(super::super::mesh(&owner, id)?.positions, expected);
    println!(
        "{version}: original Persistent NativeArray allocation, actual Mesh byte write, explicit disposal and ownership failures verified"
    );
    Ok(())
}
