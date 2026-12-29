// SPDX-License-Identifier: MPL-2.0
//! Verified recent Mesh CPU triangle uploads from typed arrays and spans.
//! Preserve the original whole-mesh (-1) replacement separately from
//! the explicit submesh route. This is not a borrowed NativeArray path.
use super::{
    CLASS_MESH, SubMesh, buffers, ints, managed_buffer, mesh, modern_native_geometry, update,
};
use crate::native::{
    R, Shared,
    bind::{managed_utf16, props::mono6},
    host,
    math::bool_arg,
};
use crysirror_dotnet::clr::{
    Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey, value::ObjectData,
};

const CORE: &str = "UnityEngine.CoreModule";
const MESH: &str = "UnityEngine.Mesh";
const SET: &str = "SetIndicesImpl_Injected";
const TOPOLOGY: &str = "UnityEngine.MeshTopology";
const INDEX: &str = "UnityEngine.Rendering.IndexFormat";

#[derive(Clone)]
enum Source {
    Array,
    Span(TypeHandle),
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return;
    };
    let (has_lod, has_span) = match e.unity_version.as_str() {
        "2023.1.22f1" | "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1" => (false, false),
        "6000.2.15f1" | "6000.3.30f1" | "6000.4.12f1" => (true, false),
        "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1" => (true, true),
        _ => return,
    };
    let (Ok(owner), Ok(topology), Ok(format), Ok(method)) = (
        vm.find_type(asm, MESH),
        vm.find_type(asm, TOPOLOGY),
        vm.find_type(asm, INDEX),
        vm.find_method(asm, MESH, SET, if has_lod { 10 } else { 9 }),
    ) else {
        return;
    };
    let Ok(def) = vm
        .assembly(asm)
        .and_then(|a| a.method(method.token))
        .cloned()
    else {
        return;
    };
    let Some(sig) = def.signature.params.get(4).cloned() else {
        return;
    };
    let (source, declared) = match &sig {
        TypeSig::Class(token) if !has_span => {
            let Ok(array) = vm.resolve_type(asm, *token, &[], &[]) else {
                return;
            };
            if vm.type_name(&array).ok().as_deref() != Some("System.Array") {
                return;
            }
            (Source::Array, "System.Array")
        }
        TypeSig::ByRef(_) if has_span => {
            let Some((_, span)) = managed_utf16::parameter(vm, asm, &sig) else {
                return;
            };
            if !managed_buffer::declared_vertex_span_module(vm, e, asm, &span) {
                return;
            }
            (
                Source::Span(span),
                "UnityEngine.Bindings.ManagedSpanWrapper&",
            )
        }
        _ => return,
    };
    let mut params = vec![
        TypeSig::I,
        TypeSig::I4,
        TypeSig::ValueType(topology.token),
        TypeSig::ValueType(format.token),
        sig,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::Bool,
        TypeSig::I4,
    ];
    let mut keys = vec![
        "System.IntPtr",
        "System.Int32",
        TOPOLOGY,
        INDEX,
        declared,
        "System.Int32",
        "System.Int32",
        "System.Boolean",
        "System.Int32",
    ];
    if has_lod {
        params.push(TypeSig::I4);
        keys.push("System.Int32");
    }
    if !mono6::matches_call(&def, &params, &TypeSig::Void) {
        return;
    }
    let engine = e.clone();
    vm.bind(MethodKey::new(MESH, SET, &keys, true), move |vm, args| {
        let [
            raw,
            Value::I32(sub),
            Value::I32(0),
            Value::I32(format),
            src,
            start,
            count,
            bounds,
            Value::I32(base),
            lod @ ..,
        ] = args
        else {
            return Err(host("unsupported typed Mesh triangle upload arguments"));
        };
        let level = match (has_lod, lod) {
            (false, []) => 0,
            (true, [Value::I32(n)]) if *n >= 0 => *n as usize,
            _ => return Err(host("invalid Mesh index LOD")),
        };
        let receiver = mono6::asset_receiver(&engine, vm, &owner, CLASS_MESH, raw)?;
        let id = engine.world()?.id(&receiver)?;
        let current = mesh(&engine, id)?;
        if level >= current.lod_count() {
            return Err(host("invalid Mesh index LOD"));
        }
        let start = usize::try_from(start.as_i32()?).map_err(|_| host("invalid index start"))?;
        let count = usize::try_from(count.as_i32()?).map_err(|_| host("invalid index count"))?;
        let end = start
            .checked_add(count)
            .filter(|end| *end <= crate::MAX_OBJECTS)
            .ok_or_else(|| host("invalid index extent"))?;
        let bounds = bool_arg(bounds)?;
        let base = u32::try_from(*base).map_err(|_| host("negative Mesh base vertex"))?;
        let whole = *sub == -1;
        let narrow = match *format {
            0 => true,
            1 => false,
            _ => return Err(host("invalid typed Mesh index format")),
        };
        if current.script_access_disabled || count % 3 != 0 {
            return Err(host("invalid or inaccessible CPU triangle data"));
        }
        if whole {
            if base != 0 || narrow {
                return Err(host("whole-mesh upload requires original Int32 triangles"));
            }
        } else {
            let sub = usize::try_from(*sub).map_err(|_| host("invalid CPU Mesh submesh"))?;
            modern_native_geometry::prepare_cpu_submesh(&engine, id, sub, count)?;
        }
        let set = match &source {
            Source::Array if src.is_null() && end == 0 => Vec::new(),
            Source::Array => {
                let int = vm.builtin(if narrow {
                    "System.UInt16"
                } else {
                    "System.Int32"
                });
                let ObjectData::Array {
                    element_type,
                    elements,
                    lengths,
                    lower_bounds,
                    ..
                } = vm.heap.get(src.as_object()?)?
                else {
                    return Err(host("expected exact typed Mesh triangle array"));
                };
                if *element_type != int
                    || lengths.len() != 1
                    || lower_bounds.as_slice() != [0]
                    || end > elements.len()
                {
                    return Err(host(
                        "expected valid extent within the original typed Mesh triangle array",
                    ));
                }
                ints(vm, src, start, count)?
            }
            Source::Span(span) if narrow => {
                managed_buffer::read(vm, src, span, None, start, count, |row| {
                    Ok(u32::from(u16::from_le_bytes(row)))
                })?
            }
            Source::Span(span) => managed_buffer::read(vm, src, span, None, start, count, |row| {
                Ok(u32::from_le_bytes(row))
            })?,
        };
        if !whole {
            drop(current);
            return modern_native_geometry::publish_cpu_submesh(
                &engine,
                id,
                *sub as usize,
                base,
                set,
                bounds,
                level,
            )
            .map(|()| None);
        }
        if current.lods.is_some() {
            drop(current);
            modern_native_geometry::publish_cpu_submesh(&engine, id, 0, base, set, bounds, level)?;
            update(&engine, id, |m| m.submeshes.truncate(1))?;
            return buffers::repack_existing(&engine, id).map(|()| None);
        }
        if current.index_format == 0 && set.iter().any(|&i| i > u32::from(u16::MAX)) {
            return Err(host("triangle index exceeds the Mesh UInt16 index format"));
        }
        if set.iter().any(|&i| {
            i.checked_add(base)
                .is_none_or(|index| index as usize >= current.positions.len())
        }) {
            return Err(host(
                "Mesh triangle index is outside the retained vertex data",
            ));
        }
        drop(current);
        let triangles = SubMesh {
            topology: 0,
            indices: set,
            base_vertex: base,
        };
        update(&engine, id, |mesh| {
            mesh.submeshes = vec![triangles];
            mesh.index_starts.clear();
            if bounds {
                mesh.recalculate_bounds();
            }
        })?;
        buffers::truncate_descriptors(&engine, id, 1)?;
        buffers::repack_existing(&engine, id)?;
        Ok(None)
    });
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
    #[ignore = "requires exact original 2023.1/2 or 6.0–6.7 Linux Mono managed player"]
    fn original_whole_mesh_triangles_replace_renderer_topology() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let scripting_module = dir.join("UnityEngine.ScriptingModule.dll");
        if scripting_module.is_file() {
            vm.load_assembly(&fs::read(scripting_module)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
            if scripting.is_file() {
                vm.load_assembly(&fs::read(scripting)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let ty = vm.find_type(asm, MESH)?;
        let vector = vm.find_type(asm, "UnityEngine.Vector3")?;
        let object = Value::Object(vm.new_object(&ty)?);
        let _root = vm.root(object.as_object()?)?;
        vm.invoke(vm.find_method(asm, MESH, ".ctor", 0)?, &[object.clone()])?;
        let id = e.world()?.id(&object)?;
        let vertex_set = vm
            .assembly(asm)?
            .methods
            .iter()
            .find(|m| {
                m.owner == ty.token
                    && m.name == "SetVertices"
                    && m.body.is_some()
                    && m.signature.params.as_slice()
                        == [TypeSig::SzArray(Box::new(TypeSig::ValueType(vector.token)))]
            })
            .context("original SetVertices(Vector3[])")?;
        let vertices = [
            Vec3::new(-2., -1., 0.),
            Vec3::new(2., -1., 1.),
            Vec3::new(-2., 1., 0.),
            Vec3::new(2., 1., 1.),
        ];
        let vertex_set = MethodHandle::new(asm, vertex_set.token);
        let verts = vertices
            .iter()
            .map(|p| e.layouts.new_vec3(&mut vm, *p))
            .collect::<R<Vec<_>>>()?;
        let verts = Value::Object(vm.new_array(vector, verts)?);
        let _verts = vm.root(verts.as_object()?)?;
        vm.invoke(vertex_set, &[object.clone(), verts])?;
        let setter = vm.find_method(asm, MESH, "set_triangles", 1)?;
        let int = vm.builtin("System.Int32");
        let idx = |vm: &mut Runtime, values: &[i32]| -> R<Value> {
            Ok(Value::Object(vm.new_array(
                int.clone(),
                values.iter().map(|&i| Value::I32(i)).collect(),
            )?))
        };
        let write =
            |vm: &mut Runtime, data: Value| vm.invoke(setter.clone(), &[object.clone(), data]);
        let data = idx(&mut vm, &[0, 1, 2, 1, 3, 2])?;
        let _indices = vm.root(data.as_object()?)?;
        write(&mut vm, data.clone()).context("original public whole-mesh triangle setter")?;
        assert_eq!(mesh(&e, id)?.submeshes.len(), 1);
        assert_eq!(mesh(&e, id)?.submeshes[0].indices, [0, 1, 2, 1, 3, 2]);
        assert_eq!(mesh(&e, id)?.positions, vertices);
        assert_eq!(
            mesh(&e, id)?.bounds,
            (Vec3::new(0., 0., 0.5), Vec3::new(2., 1., 0.5))
        );
        for invalid in [&[-1, 0, 1][..], &[0, 1, 4], &[0, 1]] {
            let bad = idx(&mut vm, invalid)?;
            assert!(
                write(&mut vm, bad).is_err(),
                "invalid triangle data: {invalid:?}"
            );
            assert_eq!(mesh(&e, id)?.submeshes[0].indices, [0, 1, 2, 1, 3, 2]);
        }

        if matches!(
            version.as_str(),
            "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1"
        ) {
            use crate::native::bind::extras::put_fields;
            use crysirror_dotnet::clr::value::ManagedByRef;
            let method = vm.find_method(asm, MESH, SET, 10)?;
            let argument = vm.assembly(asm)?.method(method.token)?.signature.params[4].clone();
            let (_, ty) = managed_utf16::parameter(&mut vm, asm, &argument)
                .context("original position-independent index span type")?;
            let blank = vm.default_value(&ty)?;
            let backing = vm.new_array(ty, vec![blank])?;
            let _backing = vm.root(backing)?;
            let reference = Value::ByRef(ManagedByRef::ArrayElement {
                array: backing,
                index: 0,
            });
            let too_short = vm.allocate_domain_storage(4, 4)?;
            let args = [
                Value::NativeInt(id as isize),
                Value::I32(-1),
                Value::I32(0),
                Value::I32(1),
                reference.clone(),
                Value::I32(0),
                Value::I32(3),
                Value::I32(1),
                Value::I32(0),
                Value::I32(0),
            ];
            for (begin, length) in [
                (1isize, 12),
                (too_short as isize, 12),
                (too_short as isize, 4),
            ] {
                put_fields(
                    &mut vm,
                    &reference,
                    &[
                        ("begin", Value::NativeInt(begin)),
                        ("length", Value::I32(length)),
                    ],
                )?;
                assert!(
                    vm.invoke(method.clone(), &args).is_err(),
                    "invalid borrowed index range accepted"
                );
                assert_eq!(mesh(&e, id)?.submeshes[0].indices, [0, 1, 2, 1, 3, 2]);
            }
        }

        let lod0 = idx(&mut vm, &[2, 1, 0])?;
        write(&mut vm, lod0)?;
        assert_eq!(mesh(&e, id)?.submeshes[0].indices, [2, 1, 0]);
        write(&mut vm, Value::Null)?;
        assert!(mesh(&e, id)?.submeshes[0].indices.is_empty());
        write(&mut vm, data)?;
        let upload = vm.find_method(asm, MESH, "UploadMeshData", 1)?;
        vm.invoke(upload, &[object.clone(), Value::I32(1)])?;
        assert!(mesh(&e, id)?.script_access_disabled);
        write(&mut vm, Value::Null).context("original managed non-readable index diagnostic")?;
        assert_eq!(mesh(&e, id)?.submeshes[0].indices, [0, 1, 2, 1, 3, 2]);
        eprintln!(
            "{version}: original Int32[] triangles updated whole-mesh topology/bounds; invalid or non-readable changes did not alter retained geometry"
        );
        Ok(())
    }
}

#[cfg(test)]
#[path = "modern_index_array_tests.rs"]
mod array_tests;
