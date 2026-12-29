// SPDX-License-Identifier: MPL-2.0
//! Scalar submesh layout operations for the exact recent Linux Mono ABI.
//! The existing Mesh/SubMesh data and its renderer-side index metadata are
//! the single source of truth. This implementation does not invent LOD data.
use super::{CLASS_MESH, SubMesh, buffers, mesh, update};
use crate::native::{R, Shared, bind::props::mono6, host};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const CORE: &str = "UnityEngine.CoreModule";
const MESH: &str = "UnityEngine.Mesh";
const TOPOLOGY: &str = "UnityEngine.MeshTopology";
const MAX_SUBMESHES: usize = 65_536;

#[derive(Clone, Copy)]
enum Op {
    Count,
    Resize,
    IndexCount,
    IndexStart,
    BaseVertex,
    Topology,
}

const CALLS: &[(&str, Op)] = &[
    ("get_subMeshCount_Injected", Op::Count),
    ("set_subMeshCount_Injected", Op::Resize),
    ("GetIndexCountImpl_Injected", Op::IndexCount),
    ("GetIndexStartImpl_Injected", Op::IndexStart),
    ("GetBaseVertexImpl_Injected", Op::BaseVertex),
    ("GetTopologyImpl_Injected", Op::Topology),
];

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(engine, a.module_version_id))
    else {
        return;
    };
    let lod_version = match engine.unity_version.as_str() {
        "2023.1.22f1" | "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1" => false,
        "6000.2.15f1" | "6000.3.30f1" | "6000.4.12f1" | "6000.5.11f1" | "6000.6.12f1"
        | "6000.7.0f1" => true,
        _ => return,
    };
    let (Ok(owner), Ok(topology_type)) = (vm.find_type(asm, MESH), vm.find_type(asm, TOPOLOGY))
    else {
        return;
    };
    for &(name, op) in CALLS {
        let lod_arg = lod_version && matches!(op, Op::IndexCount | Op::IndexStart);
        let ret = match op {
            Op::Count => TypeSig::I4,
            Op::Resize => TypeSig::Void,
            Op::Topology => TypeSig::ValueType(topology_type.token),
            _ => TypeSig::U4,
        };
        let mut params = vec![TypeSig::I];
        let mut names = vec!["System.IntPtr"];
        if !matches!(op, Op::Count) {
            params.push(TypeSig::I4);
            names.push("System.Int32");
        }
        if lod_arg {
            params.push(TypeSig::I4);
            names.push("System.Int32");
        }
        let (Ok(handle), Ok(module)) = (
            vm.find_method(asm, MESH, name, params.len()),
            vm.assembly(asm),
        ) else {
            continue;
        };
        let Ok(def) = module.method(handle.token) else {
            continue;
        };
        if !mono6::matches_call(def, &params, &ret) {
            continue;
        }

        let owner = owner.clone();
        let engine = engine.clone();
        vm.bind(
            MethodKey::new(MESH, name, &names, true),
            move |vm, args| -> R<Option<Value>> {
                let Some((raw, rest)) = args.split_first() else {
                    return Err(host("missing Mesh receiver"));
                };
                let object = mono6::asset_receiver(&engine, vm, &owner, CLASS_MESH, raw)?;
                let id = engine.world()?.id(&object)?;
                let data = mesh(&engine, id)?;
                if let (Op::Count, []) = (op, rest) {
                    return Ok(Some(Value::I32(
                        i32::try_from(data.submeshes.len())
                            .map_err(|_| host("too many Mesh submeshes"))?,
                    )));
                }
                if let (Op::Resize, [value]) = (op, rest) {
                    let n = usize::try_from(value.as_i32()?)
                        .map_err(|_| host("negative Mesh submesh count"))?;
                    if n > MAX_SUBMESHES || data.script_access_disabled {
                        return Err(host("inaccessible Mesh or excessive submesh count"));
                    }
                    if n != data.submeshes.len() {
                        drop(data);
                        update(&engine, id, |m| {
                            m.submeshes.resize(n, SubMesh::default());
                            m.index_starts.truncate(n);
                        })?;
                        buffers::truncate_descriptors(&engine, id, n)?;
                        buffers::repack_after_submesh_resize(&engine, id)?;
                    }
                    return Ok(None);
                }
                let (arg, level) = match (lod_arg, rest) {
                    (false, [s]) => (s, 0),
                    (true, [s, Value::I32(level)]) => (s, *level),
                    _ => return Err(host("unsupported Mesh submesh or LOD route")),
                };
                let index = usize::try_from(arg.as_i32()?)
                    .map_err(|_| host("negative Mesh submesh index"))?;
                let submesh = data
                    .submeshes
                    .get(index)
                    .ok_or_else(|| host("Mesh submesh index out of range"))?;
                let [offset, count] = if level < 0 {
                    [
                        0,
                        u32::try_from(submesh.indices.len())
                            .map_err(|_| host("index count overflow"))?,
                    ]
                } else {
                    data.lod_range(index, level as usize)
                        .ok_or_else(|| host("invalid Mesh LOD index"))?
                };
                let value = match op {
                    Op::IndexCount => count as i32,
                    Op::IndexStart => data.index_start(index).wrapping_add(offset) as i32,
                    Op::BaseVertex => submesh.base_vertex as i32,
                    Op::Topology => submesh.topology,
                    _ => return Err(host("wrong Mesh submesh signature")),
                };
                Ok(Some(Value::I32(value)))
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::MethodHandle;
    use glam::Vec3;
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "requires the exact original 2023.1/2 or Unity 6.0–6.7 Linux Mono managed player"]
    fn original_mono_reports_live_submesh_descriptors() -> anyhow::Result<()> {
        let path = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let v = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(path.join("UnityEngine.CoreModule.dll"))?)?;
        let scripting_module = path.join("UnityEngine.ScriptingModule.dll");
        if scripting_module.is_file() {
            vm.load_assembly(&fs::read(scripting_module)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
            if scripting.is_file() {
                vm.load_assembly(&fs::read(scripting)?)?;
            }
        }
        let engine = session::empty_engine_for_target(&v, [320, 180], Some(24));
        bind::install(&mut vm, &engine);
        let owner = vm.find_type(asm, MESH)?;
        let vector = vm.find_type(asm, "UnityEngine.Vector3")?;
        let obj = Value::Object(vm.new_object(&owner)?);
        let _pinned_obj = vm.root(obj.as_object()?)?;
        let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
        vm.invoke(ctor, &[obj.clone()])?;
        let id = engine.world()?.id(&obj)?;
        let vrt = vm
            .assembly(asm)?
            .methods
            .iter()
            .find(|m| {
                m.owner == owner.token
                    && m.name == "SetVertices"
                    && m.body.is_some()
                    && m.signature.params.as_slice()
                        == [TypeSig::SzArray(Box::new(TypeSig::ValueType(vector.token)))]
            })
            .context("original Mesh.SetVertices(Vector3[])")?;
        let vrt = MethodHandle::new(asm, vrt.token);
        let points = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z];
        let verts = points
            .iter()
            .map(|p| engine.layouts.new_vec3(&mut vm, *p))
            .collect::<R<Vec<_>>>()?;
        let verts = Value::Object(vm.new_array(vector, verts)?);
        let _pinned_verts = vm.root(verts.as_object()?)?;
        vm.invoke(vrt, &[obj.clone(), verts])?;
        let int = vm.builtin("System.Int32");
        let ts = Value::Object(vm.new_array(
            int,
            [0, 2, 1, 1, 2, 3].into_iter().map(Value::I32).collect(),
        )?);
        let _pinned_ts = vm.root(ts.as_object()?)?;
        let set_triangles = vm.find_method(asm, MESH, "set_triangles", 1)?;
        vm.invoke(set_triangles, &[obj.clone(), ts])?;
        let set_count = vm.find_method(asm, MESH, "set_subMeshCount", 1)?;
        let get_count = vm.find_method(asm, MESH, "get_subMeshCount", 0)?;
        let query = |vm: &mut Runtime, name: &str, submesh| -> anyhow::Result<i32> {
            let handle = vm.find_method(asm, MESH, name, 1)?;
            let value = vm
                .invoke(handle, &[obj.clone(), Value::I32(submesh)])?
                .context("scalar Mesh result")?;
            Ok(value.as_i32()?)
        };
        assert_eq!(
            vm.invoke(get_count.clone(), &[obj.clone()])?,
            Some(Value::I32(1))
        );
        vm.invoke(set_count.clone(), &[obj.clone(), Value::I32(2)])?;
        assert_eq!(
            vm.invoke(get_count.clone(), &[obj.clone()])?,
            Some(Value::I32(2))
        );
        assert_eq!(query(&mut vm, "GetIndexCount", 0)?, 6);
        assert_eq!(query(&mut vm, "GetIndexCount", 1)?, 0);
        assert_eq!(query(&mut vm, "GetIndexStart", 0)?, 0);
        assert_eq!(query(&mut vm, "GetIndexStart", 1)?, 6);
        assert_eq!(query(&mut vm, "GetBaseVertex", 0)?, 0);
        assert_eq!(query(&mut vm, "GetTopology", 0)?, 0);
        assert!(query(&mut vm, "GetIndexCount", 2).is_err());
        assert_eq!(mesh(&engine, id)?.positions, points);
        assert!(
            vm.invoke(set_count.clone(), &[obj.clone(), Value::I32(i32::MAX)])
                .is_err()
        );
        vm.invoke(set_count, &[obj.clone(), Value::I32(1)])?;
        assert_eq!(vm.invoke(get_count, &[obj.clone()])?, Some(Value::I32(1)));
        assert_eq!(query(&mut vm, "GetIndexCount", 0)?, 6);
        // The exact public CIL handles an invalid topology index with a
        // Diagnostic error and returns enum zero, unlike GetIndexCount.
        assert_eq!(query(&mut vm, "GetTopology", 1)?, 0);
        assert!(engine.log.lock().unwrap().iter().any(|line| {
            line.contains("Failed getting topology. Submesh index is out of bounds.")
        }));
        assert_eq!(mesh(&engine, id)?.submeshes[0].indices, [0, 2, 1, 1, 2, 3]);
        eprintln!(
            "{v}: original public SubMesh count/index start/index count/base vertex/topology followed retained procedural mesh data"
        );
        Ok(())
    }
}
