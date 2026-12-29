// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::Context;
use crysirror_dotnet::clr::{
    MethodHandle,
    value::{ManagedByRef, ObjectRef},
};
use glam::Vec3;
use std::{env, fs, path::PathBuf};

fn original_generic(
    vm: &Runtime,
    asm: usize,
    owner: &TypeHandle,
    name: &str,
    arity: usize,
    element: TypeHandle,
) -> anyhow::Result<MethodHandle> {
    let module = vm.assembly(asm)?;
    let hits =
        module
            .type_def(owner.token)?
            .methods
            .iter()
            .copied()
            .filter(|t| {
                module.method(*t).is_ok_and(|m| {
            m.name == name && m.body.is_some() && m.signature.generic_arity == 1
                && m.signature.params.len() == arity
                && matches!(m.signature.params.first(), Some(TypeSig::GenericInst { args, .. })
                    if args.as_slice() == [TypeSig::MVar(0)])
        })
            })
            .collect::<Vec<_>>();
    let [token] = hits.as_slice() else {
        anyhow::bail!("missing exact CIL Mesh::{name}/{arity}, candidates={hits:?}");
    };
    let mut h = MethodHandle::new(asm, *token);
    h.method_args = vec![element].into();
    Ok(h)
}

fn tracked(
    vm: &mut Runtime,
    imports: usize,
    ty: TypeHandle,
    values: Vec<Value>,
) -> anyhow::Result<(ObjectRef, ManagedByRef, MethodHandle)> {
    let mut array = vm.find_type(imports, "Unity.Collections.NativeArray`1")?;
    array.generic_args = vec![ty.clone()].into();
    let allocator = vm.find_type(imports, "Unity.Collections.Allocator")?;
    let options = vm.find_type(imports, "Unity.Collections.NativeArrayOptions")?;
    let int = vm.builtin(INT);
    let ctor = vm.find_method_by_signature(&array, ".ctor", &[int.clone(), allocator, options])?;
    let setter = vm.find_method_by_signature(&array, "set_Item", &[int, ty])?;
    let dispose = vm.find_method_by_signature(&array, "Dispose", &[])?;
    let init = vm.default_value(&array)?;
    let cell = vm.new_array(array, vec![init])?;
    let _cell = vm.root(cell)?;
    let r = ManagedByRef::ArrayElement {
        array: cell,
        index: 0,
    };
    let ar = Value::ByRef(r.clone());
    vm.invoke(
        ctor,
        &[
            ar.clone(),
            Value::I32(values.len() as i32),
            Value::I32(4),
            Value::I32(1),
        ],
    )?;
    for (i, v) in values.into_iter().enumerate() {
        vm.invoke(setter.clone(), &[ar.clone(), Value::I32(i as i32), v])?;
    }
    Ok((cell, r, dispose))
}

#[test]
#[ignore = "requires exact recent original Unity Linux Mono assemblies"]
fn original_native_array_geometry_upload_preserves_submeshes_and_owned_bytes() -> anyhow::Result<()>
{
    let v = env::var("UNITY_FRAMEWORK_VERSION")?;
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
            let index = vm.load_assembly(&fs::read(dir.join(name))?)?;
            if name == "UnityEngine.ManagedKernelModule.dll" {
                kernel = Some(index);
            }
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let imports = if v == "6000.7.0f1" {
        kernel.context("official ManagedKernelModule")?
    } else {
        asm
    };
    let late = !matches!(
        v.as_str(),
        "2023.1.22f1" | "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1"
    );
    let index_arity = if late { 10 } else { 9 };
    let foreign_target = session::empty_engine_for_target(&v, [640, 480], Some(19));
    bind::install(&mut vm, &foreign_target);
    assert!(!vm.has_any_binding(MESH, SET_VERTEX, 9, true));
    assert!(!vm.has_any_binding(MESH, SET_INDICES, index_arity, true));
    let e = session::empty_engine_for_target(&v, [640, 480], Some(24));
    bind::install(&mut vm, &e);
    assert!(vm.has_any_binding(MESH, SET_VERTEX, 9, true));
    assert!(vm.has_any_binding(MESH, SET_INDICES, index_arity, true));
    let ty = vm.find_type(asm, MESH)?;
    let obj = Value::Object(vm.new_object(&ty)?);
    let _obj = vm.root(obj.as_object()?)?;
    let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&obj))?;
    let id = e.world()?.id(&obj)?;
    let raw = vm.get_field(obj.as_object()?, "m_CachedPtr")?;
    if late {
        let get_lod = vm.find_method(asm, MESH, "get_lodCount", 0)?;
        assert_eq!(
            vm.invoke(get_lod.clone(), &[obj.clone()])?,
            Some(Value::I32(1))
        );
        // A wrapper over data without constructor/staging provenance must
        // still reject instead of treating an unknown asset as one LOD.
        let fresh = mesh(&e, id)?.as_ref().clone();
        let mut unverified = fresh.clone();
        unverified.verified_procedural_lod = false;
        e.gfx()?.store_mesh(id, unverified);
        assert!(vm.invoke(get_lod, &[obj.clone()]).is_err());
        e.gfx()?.store_mesh(id, fresh);
    }
    let vec = vm.find_type(asm, "UnityEngine.Vector3")?;
    let expected = [
        Vec3::ZERO,
        Vec3::X,
        Vec3::Y,
        Vec3::Z,
        Vec3::X + Vec3::Z,
        Vec3::Y + Vec3::Z,
    ];
    let pts = std::iter::once(Vec3::splat(99.))
        .chain(expected)
        .chain(std::iter::once(Vec3::splat(-42.)))
        .map(|p| e.layouts.new_vec3(&mut vm, p))
        .collect::<R<Vec<_>>>()?;
    let (p, r, finish) = tracked(&mut vm, imports, vec.clone(), pts)?;
    let _p = vm.root(p)?;
    let vis = vm.read_byref(&r)?;
    let ptr = bind::extras::get_field(&mut vm, &vis, "m_Buffer")?;
    let upload = original_generic(&vm, asm, &ty, "SetVertices", 4, vec)?;
    vm.invoke(
        upload,
        &[
            obj.clone(),
            vis,
            Value::I32(1),
            Value::I32(6),
            Value::I32(0),
        ],
    )
    .context("original NativeArray vertex slice")?;
    assert_eq!(mesh(&e, id)?.positions.as_slice(), expected);
    let leaf = vm.find_method(asm, MESH, SET_VERTEX, 9)?;
    let rev = mesh(&e, id)?.revision;
    // The requested six vertices would fit, but the declared nine do not.
    let vertex = |p: Value, declared| {
        vec![
            raw.clone(),
            Value::I32(0),
            Value::I32(0),
            Value::I32(3),
            p,
            Value::I32(declared),
            Value::I32(1),
            Value::I32(6),
            Value::I32(0),
        ]
    };
    assert!(vm.invoke(leaf.clone(), &vertex(ptr.clone(), 9)).is_err());
    let foreign = vm.allocate_domain_storage(8 * 12, 16)?;
    assert!(
        vm.invoke(leaf.clone(), &vertex(Value::NativeInt(foreign as isize), 8))
            .is_err()
    );
    vm.release_domain_storage(foreign)?;
    vm.invoke(finish, &[Value::ByRef(r)])?;
    assert!(vm.invoke(leaf, &vertex(ptr, 8)).is_err());
    assert_eq!(mesh(&e, id)?.revision, rev);

    let count = vm.find_method(asm, MESH, "set_subMeshCount", 1)?;
    vm.invoke(count, &[obj.clone(), Value::I32(2)])?;
    for (sub, name, bias, rows) in [
        (0, "System.UInt16", 0, [98, 0, 1, 2, 77]),
        (1, "System.Int32", 3, [97, 2, 1, 0, 70]),
    ] {
        let elem = vm.builtin(name);
        let (arr, r, dispose) = tracked(
            &mut vm,
            imports,
            elem.clone(),
            rows.into_iter().map(Value::I32).collect(),
        )?;
        let _arr = vm.root(arr)?;
        let value = vm.read_byref(&r)?;
        let ptr = bind::extras::get_field(&mut vm, &value, "m_Buffer")?;
        let format = i32::from(name == "System.Int32");
        let original = original_generic(&vm, asm, &ty, "SetIndices", 7, elem)?;
        vm.invoke(
            original,
            &[
                obj.clone(),
                value,
                Value::I32(1),
                Value::I32(3),
                Value::I32(0),
                Value::I32(sub),
                Value::I32(1),
                Value::I32(bias),
            ],
        )
        .with_context(|| format!("original NativeArray index slice: {name}"))?;
        let leaf = vm.find_method(asm, MESH, SET_INDICES, index_arity)?;
        let args = |pointer: Value, start: i32, base: i32, lod: i32| {
            let mut a = vec![
                raw.clone(),
                Value::I32(sub),
                Value::I32(0),
                Value::I32(format),
                pointer,
                Value::I32(start),
                Value::I32(3),
                Value::I32(1),
                Value::I32(base),
            ];
            if late {
                a.push(Value::I32(lod));
            }
            a
        };
        let prior = mesh(&e, id)?.revision;
        assert!(
            vm.invoke(leaf.clone(), &args(ptr.clone(), 99, bias, 0))
                .is_err()
        );
        assert!(
            vm.invoke(leaf.clone(), &args(ptr.clone(), 1, 99, 0))
                .is_err()
        );
        if late {
            assert!(
                vm.invoke(leaf.clone(), &args(ptr.clone(), 1, bias, 1))
                    .is_err()
            );
        }
        vm.invoke(dispose, &[Value::ByRef(r)])?;
        assert!(vm.invoke(leaf, &args(ptr, 1, bias, 0)).is_err());
        assert_eq!(mesh(&e, id)?.revision, prior);
    }

    let int = vm.builtin(INT);
    let boolean = vm.builtin("System.Boolean");
    let get = vm.find_method_by_signature(&ty, "GetIndices", &[int, boolean])?;
    for (sub, expected) in [(0, [0, 1, 2]), (1, [5, 4, 3])] {
        let out = vm
            .invoke(get.clone(), &[obj.clone(), Value::I32(sub), Value::I32(1)])?
            .context("original Mesh index readback after NativeArray.Dispose")?;
        assert_eq!(vm.array_values(&out)?, expected.map(Value::I32));
    }
    let actual = mesh(&e, id)?;
    assert_eq!(actual.positions.as_slice(), expected);
    assert_eq!(actual.bounds, (Vec3::splat(0.5), Vec3::splat(0.5)));
    if late {
        check_lods(&mut vm, &e, asm, imports, &obj, id)?;
    }
    let get_positions = vm.find_method(asm, MESH, "get_vertices", 0)?;
    let positions = vm
        .invoke(get_positions, &[obj])?
        .context("owned positions after NativeArray.Dispose")?;
    let values = vm.array_values(&positions)?;
    assert_eq!(values.len(), expected.len());
    for (found, point) in values.iter().zip(expected) {
        assert_eq!(
            e.layouts.read(&mut vm, "UnityEngine.Vector3", found)?,
            point.to_array()
        );
    }
    println!(
        "{v}: original tracked vertex and UInt16/Int32 index slice uploads own their bytes across Dispose; both CPU submeshes persist and invalid inputs do not publish"
    );
    Ok(())
}

fn check_lods(
    vm: &mut Runtime,
    e: &crate::native::Shared,
    asm: usize,
    imports: usize,
    obj: &Value,
    id: i32,
) -> anyhow::Result<()> {
    use super::super::modern_triangle_readback::edit_struct;
    use bind::extras::get_field;
    let ty = vm.find_type(asm, MESH)?;
    let range = vm.find_type(asm, "UnityEngine.MeshLodRange")?;
    let curve = vm.find_type(asm, "UnityEngine.Mesh+LodSelectionCurve")?;
    let flags = vm.find_type(asm, "UnityEngine.Rendering.MeshUpdateFlags")?;
    let z = Value::I32(0);
    let one = Value::I32(1);
    let make = |vm: &mut Runtime, start, count| {
        let mut entry = vm.default_value(&range)?;
        edit_struct(
            vm,
            &mut entry,
            &[
                ("m_IndexStart", Value::I32(start)),
                ("m_IndexCount", Value::I32(count)),
            ],
        )?;
        R::Ok(entry)
    };
    let base = make(vm, 0, 3)?;
    let empty = make(vm, 3, 0)?;
    let outside = make(vm, -1, 3)?;
    let get = vm.find_method(asm, MESH, "GetLod", 2)?;
    let get_all = vm.find_method(asm, MESH, "GetLods", 1)?;
    let set = vm.find_method(asm, MESH, "SetLod", 4)?;
    let count = vm.find_method(asm, MESH, "set_lodCount", 1)?;
    let get_curve = vm.find_method(asm, MESH, "get_lodSelectionCurve", 0)?;
    let set_curve = vm.find_method(asm, MESH, "set_lodSelectionCurve", 1)?;
    let mut c = vm.default_value(&curve)?;
    assert_eq!(
        vm.invoke(get_curve.clone(), std::slice::from_ref(obj))
            .context("fresh curve")?,
        Some(c.clone())
    );
    edit_struct(
        vm,
        &mut c,
        &[
            ("m_LodSlope", Value::F32(0.001)),
            ("m_LodBias", Value::F32(-0.5)),
        ],
    )?;
    assert!(
        vm.invoke(set_curve.clone(), &[obj.clone(), c.clone()])
            .is_err()
    );
    edit_struct(
        vm,
        &mut c,
        &[
            ("m_LodSlope", Value::F32(1.25)),
            ("m_LodBias", Value::F32(-0.5)),
        ],
    )?;
    vm.invoke(set_curve, &[obj.clone(), c.clone()])
        .context("curve change")?;
    assert_eq!(vm.invoke(get_curve, std::slice::from_ref(obj))?, Some(c));
    assert_eq!(
        vm.invoke(get.clone(), &[obj.clone(), z.clone(), z.clone()])?,
        Some(base.clone())
    );
    assert!(
        vm.invoke(
            set.clone(),
            &[obj.clone(), z.clone(), z.clone(), empty.clone(), z.clone()]
        )
        .is_err()
    );
    assert!(vm.invoke(count.clone(), &[obj.clone(), z.clone()]).is_err());
    vm.invoke(count.clone(), &[obj.clone(), Value::I32(3)])
        .context("activate three levels")?;
    assert_eq!(mesh(e, id)?.lod_count(), 3);
    vm.invoke(
        set,
        &[
            obj.clone(),
            one.clone(),
            one.clone(),
            empty.clone(),
            z.clone(),
        ],
    )
    .context("set single range")?;
    assert_eq!(
        vm.invoke(get.clone(), &[obj.clone(), one.clone(), one.clone()])?,
        Some(empty.clone())
    );
    let arr = vm.sz_array_type(&range)?;
    let int = vm.builtin(INT);
    let bulk = vm.find_method_by_signature(
        &ty,
        "SetLods",
        &[arr, int.clone(), int.clone(), int.clone(), flags.clone()],
    )?;
    let src = Value::Object(vm.new_array(
        range.clone(),
        vec![
            outside.clone(),
            empty.clone(),
            base.clone(),
            outside.clone(),
        ],
    )?);
    let _src = vm.root(src.as_object()?)?;
    let args = |start| {
        [
            obj.clone(),
            src.clone(),
            Value::I32(start),
            Value::I32(2),
            z.clone(),
            z.clone(),
        ]
    };
    vm.invoke(bulk.clone(), &args(1))
        .context("managed array nonzero offset")?;
    let before = mesh(e, id)?;
    assert_eq!(before.lod_indices(0, 0), Some(&[][..]));
    assert_eq!(before.lod_indices(0, 2), Some(&[0, 1, 2][..]));
    assert_eq!(before.lod_indices(1, 0), Some(&[2, 1, 0][..]));
    assert!(vm.invoke(bulk, &args(2)).is_err());
    assert_eq!(before.revision, mesh(e, id)?.revision);
    let (cell, reference, dispose) = tracked(
        vm,
        imports,
        range.clone(),
        vec![outside, base.clone(), empty.clone()],
    )?;
    let _cell = vm.root(cell)?;
    let source = vm.read_byref(&reference)?;
    let ptr = get_field(vm, &source, "m_Buffer")?;
    let mut native = vm.find_type(imports, "Unity.Collections.NativeArray`1")?;
    native.generic_args = vec![range.clone()].into();
    let upload = vm.find_method_by_signature(
        &ty,
        "SetLods",
        &[native, int.clone(), int.clone(), int.clone(), flags],
    )?;
    vm.invoke(
        upload,
        &[
            obj.clone(),
            source,
            one.clone(),
            Value::I32(2),
            z.clone(),
            z.clone(),
        ],
    )
    .context("tracked LOD slice")?;
    vm.invoke(dispose, &[Value::ByRef(reference)])?;
    let leaf = vm.find_method(asm, MESH, "SetLodsFromNativeArray_Injected", 5)?;
    let raw = vm.get_field(obj.as_object()?, "m_CachedPtr")?;
    assert!(
        vm.invoke(leaf, &[raw, ptr, one.clone(), z.clone(), z.clone()])
            .is_err()
    );
    let want = vec![base.clone(), empty.clone(), base.clone()];
    for api in ["GetIndexCount", "GetIndexStart"] {
        let query = vm.find_method(asm, MESH, api, 2)?;
        let expected = if api == "GetIndexCount" { 0 } else { 3 };
        assert_eq!(
            vm.invoke(query.clone(), &[obj.clone(), z.clone(), one.clone()])?,
            Some(Value::I32(expected))
        );
        let expected = if api == "GetIndexCount" { 3 } else { 0 };
        assert_eq!(
            vm.invoke(query, &[obj.clone(), z.clone(), Value::I32(2)])?,
            Some(Value::I32(expected))
        );
    }
    let boolean = vm.builtin("System.Boolean");
    for api in ["GetTriangles", "GetIndices"] {
        let query =
            vm.find_method_by_signature(&ty, api, &[int.clone(), int.clone(), boolean.clone()])?;
        for (sub, level, expected) in [(0, 1, vec![]), (0, 2, vec![0, 1, 2]), (1, 0, vec![5, 4, 3])]
        {
            let list = vm
                .invoke(
                    query.clone(),
                    &[obj.clone(), Value::I32(sub), Value::I32(level), one.clone()],
                )?
                .unwrap();
            assert_eq!(
                vm.array_values(&list)?,
                expected.into_iter().map(Value::I32).collect::<Vec<_>>()
            );
        }
    }
    let bytes = vm.resource_usage()?.native_buffer_bytes;
    let out = vm
        .invoke(get_all, &[obj.clone(), z.clone()])
        .context("owned LOD array")?
        .unwrap();
    assert_eq!(vm.array_values(&out)?, want);
    assert_eq!(vm.resource_usage()?.native_buffer_bytes, bytes);
    let mut list_ty = vm.builtin("System.Collections.Generic.List`1");
    list_ty.generic_args = vec![range.clone()].into();
    let get_list = vm.find_method_by_signature(&ty, "GetLods", &[list_ty.clone(), int])?;
    for capacity in [0, 5] {
        let list = vm.new_list(&list_ty, vec![empty.clone(); capacity])?;
        let _root = vm.root(list)?;
        vm.invoke(
            get_list.clone(),
            &[obj.clone(), Value::Object(list), z.clone()],
        )
        .context("nonalloc LOD list")?;
        let (items, n) = vm.list_backing(list)?;
        assert_eq!(n, 3);
        assert_eq!(&vm.array_values(&Value::Object(items))?[..n], want);
    }
    vm.invoke(count.clone(), &[obj.clone(), Value::I32(2)])?;
    vm.invoke(count.clone(), &[obj.clone(), Value::I32(4)])?;
    assert_eq!(
        vm.invoke(get, &[obj.clone(), z.clone(), Value::I32(3)])?,
        Some(base)
    );
    let topology = vm.find_type(asm, "UnityEngine.MeshTopology")?;
    let int = vm.builtin(INT);
    let int_array = vm.sz_array_type(&int)?;
    let write = vm.find_method_by_signature(
        &ty,
        "SetIndices",
        &[
            int_array,
            topology,
            int.clone(),
            int.clone(),
            boolean,
            int.clone(),
        ],
    )?;
    let input = Value::Object(vm.new_array(int, vec![Value::I32(2), Value::I32(1), z.clone()])?);
    vm.invoke(
        write,
        &[
            obj.clone(),
            input,
            z.clone(),
            z.clone(),
            one.clone(),
            z.clone(),
            z.clone(),
        ],
    )
    .context("write alternate index level")?;
    let changed = mesh(e, id)?;
    assert_eq!(changed.lod_indices(0, 1), Some(&[2, 1, 0][..]));
    assert_eq!(changed.lod_indices(0, 0), Some(&[0, 1, 2][..]));
    assert_eq!(changed.lod_indices(0, 2), Some(&[0, 1, 2][..]));
    check_lod_staging(vm, e, asm, obj, id, &empty)?;
    let single = vm.find_method(asm, MESH, "SetLod", 4)?;
    vm.invoke(single, &[obj.clone(), z.clone(), z.clone(), empty, z])?;
    vm.invoke(count, &[obj.clone(), one])?;
    let after = mesh(e, id)?;
    assert_eq!(after.lod_count(), 1);
    assert!(after.submeshes[0].indices.is_empty());
    assert_eq!(after.index_start(0), 3);
    assert_eq!(after.submeshes[1].indices, [2, 1, 0]);
    println!(
        "original Mesh LOD curve, grow/shrink, staged/freed ranges, arrays/list and level-zero collapse passed"
    );
    Ok(())
}

fn check_lod_staging(
    vm: &mut Runtime,
    e: &crate::native::Shared,
    asm: usize,
    obj: &Value,
    id: i32,
    empty: &Value,
) -> anyhow::Result<()> {
    use super::super::modern_triangle_readback::edit_struct;
    const DATA: &str = "UnityEngine.Mesh+MeshData";
    const ARRAY: &str = "UnityEngine.Mesh+MeshDataArray";
    let mesh_ty = vm.find_type(asm, MESH)?;
    let array = vm.find_type(asm, ARRAY)?;
    let data = vm.find_type(asm, DATA)?;
    let flags = vm.find_type(asm, "UnityEngine.Rendering.MeshUpdateFlags")?;
    let get = vm.find_method(asm, DATA, "GetLod", 2)?;
    let set = vm.find_method(asm, DATA, "SetLod", 4)?;
    let read_count = vm.find_method(asm, DATA, "get_lodCount", 0)?;
    let change_count = vm.find_method(asm, DATA, "set_lodCount", 1)?;
    let get_curve = vm.find_method(asm, DATA, "get_lodSelectionCurve", 0)?;
    let set_curve = vm.find_method(asm, DATA, "set_lodSelectionCurve", 1)?;
    let apply = vm.find_method_by_signature(
        &mesh_ty,
        "ApplyAndDisposeWritableMeshData",
        &[array.clone(), mesh_ty.clone(), flags],
    )?;
    let item = vm.find_method(asm, ARRAY, "get_Item", 1)?;
    let dispose = vm.find_method(asm, ARRAY, "Dispose", 0)?;
    let z = Value::I32(0);
    for writable in [false, true] {
        let method = if writable {
            "AllocateWritableMeshData"
        } else {
            "AcquireReadOnlyMeshData"
        };
        let acquire =
            vm.find_method_by_signature(&mesh_ty, method, std::slice::from_ref(&mesh_ty))?;
        let owner = vm
            .invoke(acquire, std::slice::from_ref(obj))
            .with_context(|| format!("original {method}"))?
            .unwrap();
        let storage = vm.new_array(array.clone(), vec![owner.clone()])?;
        let _storage = vm.root(storage)?;
        let header = Value::ByRef(ManagedByRef::ArrayElement {
            array: storage,
            index: 0,
        });
        let value = vm
            .invoke(item.clone(), &[header.clone(), z.clone()])
            .context("MeshDataArray indexer")?
            .unwrap();
        let row = vm.new_array(data.clone(), vec![value])?;
        let _row = vm.root(row)?;
        let d = Value::ByRef(ManagedByRef::ArrayElement {
            array: row,
            index: 0,
        });
        assert_eq!(
            vm.invoke(read_count.clone(), std::slice::from_ref(&d))?,
            Some(Value::I32(4))
        );
        let mut c = vm
            .invoke(get_curve.clone(), std::slice::from_ref(&d))?
            .unwrap();
        assert_eq!(
            bind::extras::get_field(vm, &c, "m_LodBias")?,
            Value::F32(-0.5)
        );
        let args = [
            d.clone(),
            z.clone(),
            Value::I32(2),
            empty.clone(),
            z.clone(),
        ];
        if !writable {
            assert!(vm.invoke(set.clone(), &args).is_err());
            assert!(
                vm.invoke(change_count.clone(), &[d.clone(), Value::I32(2)])
                    .is_err()
            );
            vm.invoke(dispose.clone(), &[header])?;
        } else {
            vm.invoke(change_count.clone(), &[d.clone(), Value::I32(3)])
                .context("staged resize")?;
            edit_struct(
                vm,
                &mut c,
                &[
                    ("m_LodSlope", Value::F32(1.75)),
                    ("m_LodBias", Value::F32(-0.25)),
                ],
            )?;
            vm.invoke(set_curve.clone(), &[d.clone(), c.clone()])?;
            vm.invoke(set.clone(), &args)?;
            assert_eq!(
                vm.invoke(get.clone(), &[d.clone(), z.clone(), Value::I32(2)])?,
                Some(empty.clone())
            );
            assert_eq!(mesh(e, id)?.lod_count(), 4);
            assert_eq!(mesh(e, id)?.lod_range(0, 2), Some([0, 3]));
            vm.invoke(apply.clone(), &[owner, obj.clone(), z.clone()])
                .context("apply MeshData LODs")?;
            let updated = mesh(e, id)?;
            assert_eq!(updated.lod_count(), 3);
            assert_eq!(updated.lod_curve, [1.75, -0.25]);
            assert_eq!(updated.lod_range(0, 2), Some([3, 0]));
            assert_eq!(updated.lod_indices(0, 1), Some(&[2, 1, 0][..]));
        }
        assert!(vm.invoke(read_count.clone(), &[d]).is_err());
    }
    println!(
        "original MeshData read-only & writable snapshot, apply, disposal and LOD range ownership passed"
    );
    Ok(())
}
