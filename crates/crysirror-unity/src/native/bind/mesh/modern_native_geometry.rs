// SPDX-License-Identifier: MPL-2.0
//! Exact recent Linux Mono NativeArray geometry uploads. The incoming
//! pointer is a tracked guest allocation, never an arbitrary host address.
use super::{CLASS_MESH, SubMesh, buffers, mesh, modern_array, update};
use crate::native::{
    Engine, R, Shared,
    bind::{collections, props::mono6},
    host,
    math::bool_arg,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const MESH: &str = "UnityEngine.Mesh";
const SET_INDICES: &str = "SetIndicesNativeArrayImpl_Injected";
const SET_VERTEX: &str = "SetNativeArrayForChannelImpl_Injected";
const PTR: &str = "System.IntPtr";
const INT: &str = "System.Int32";
const CH: &str = "UnityEngine.Rendering.VertexAttribute";
const FMT: &str = "UnityEngine.Rendering.VertexAttributeFormat";
const FLAGS: &str = "UnityEngine.Rendering.MeshUpdateFlags";
const TOPOLOGY: &str = "UnityEngine.MeshTopology";
const INDEX: &str = "UnityEngine.Rendering.IndexFormat";

fn len(n: i32) -> R<usize> {
    usize::try_from(n)
        .ok()
        .filter(|&x| x <= crate::MAX_OBJECTS)
        .ok_or_else(|| host("Mesh NativeArray range exceeds budget"))
}

fn read_rows(
    e: &Engine,
    vm: &mut Runtime,
    source: &Value,
    start: usize,
    count: usize,
    width: usize,
    declared: Option<usize>,
) -> R<Vec<u8>> {
    let end = start
        .checked_add(count)
        .filter(|&n| n <= crate::MAX_OBJECTS)
        .ok_or_else(|| host("invalid Mesh NativeArray range"))?;
    let full = declared.unwrap_or(end);
    let limit = vm.resource_limits().max_native_allocation_bytes;
    if end > full || limit.is_some_and(|n| full * width > n) {
        return Err(host("Mesh NativeArray range exceeds length or quota"));
    }
    let addr = source.as_native_int()? as usize;
    if addr == 0 && full == 0 {
        return Ok(Vec::new());
    }
    // Validate the declared length too, rather than accepting a forged
    // NativeArray length that happens to describe an in-bounds short slice.
    vm.check_owned_guest_range(addr, full * width)?;
    collections::read_mesh_source(e, vm, source, start * width, count * width)
}

fn install_vertices(vm: &mut Runtime, e: &Shared, asm: usize, owner: &TypeHandle) {
    let (Ok(ch), Ok(fmt), Ok(flags), Ok(m)) = (
        vm.find_type(asm, CH),
        vm.find_type(asm, FMT),
        vm.find_type(asm, FLAGS),
        vm.find_method(asm, MESH, SET_VERTEX, 9),
    ) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(m.token)) else {
        return;
    };
    let params = [
        TypeSig::I,
        TypeSig::ValueType(ch.token),
        TypeSig::ValueType(fmt.token),
        TypeSig::I4,
        TypeSig::I,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::ValueType(flags.token),
    ];
    if !mono6::matches_call(def, &params, &TypeSig::Void)
        || vm.has_any_binding(MESH, SET_VERTEX, 9, true)
    {
        return;
    }
    let (e, owner) = (e.clone(), owner.clone());
    vm.bind(
        MethodKey::new(
            MESH,
            SET_VERTEX,
            &[PTR, CH, FMT, INT, PTR, INT, INT, INT, FLAGS],
            true,
        ),
        move |vm, args| {
            let [
                raw,
                Value::I32(ch),
                Value::I32(fmt),
                Value::I32(dim),
                source,
                Value::I32(declared),
                Value::I32(start),
                Value::I32(count),
                Value::I32(0),
            ] = args
            else {
                return Err(host(
                    "NativeArray Mesh channels require the verified default flags",
                ));
            };
            modern_array::element(*ch, *fmt, *dim)
                .ok_or_else(|| host("unsupported NativeArray Mesh channel layout"))?;
            let obj = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, raw)?;
            let id = e.world()?.id(&obj)?;
            let (declared, start, count) = (len(*declared)?, len(*start)?, len(*count)?);
            let current = mesh(&e, id)?;
            if current.script_access_disabled
                || (*ch != 0 && count != 0 && count != current.positions.len())
            {
                return Err(host("invalid or inaccessible NativeArray Mesh channel"));
            }
            drop(current);
            let color32 = *fmt == 2;
            let width = (if color32 { 1 } else { 4 }) * *dim as usize;
            let bytes = read_rows(&e, vm, source, start, count, width, Some(declared))?;
            let values = bytes
                .chunks_exact(width)
                .map(|row| modern_array::decode_row(row, color32))
                .collect::<R<_>>()?;
            modern_array::publish_rows(&e, id, *ch, values)?;
            Ok(None)
        },
    );
}

fn install_indices(vm: &mut Runtime, e: &Shared, asm: usize, owner: &TypeHandle) {
    let lod = !matches!(
        e.unity_version.as_str(),
        "2023.1.22f1" | "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1"
    );
    let arity = if lod { 10 } else { 9 };
    let (Ok(topology), Ok(index), Ok(m)) = (
        vm.find_type(asm, TOPOLOGY),
        vm.find_type(asm, INDEX),
        vm.find_method(asm, MESH, SET_INDICES, arity),
    ) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(m.token)) else {
        return;
    };
    let mut params = vec![
        TypeSig::I,
        TypeSig::I4,
        TypeSig::ValueType(topology.token),
        TypeSig::ValueType(index.token),
        TypeSig::I,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::Bool,
        TypeSig::I4,
    ];
    let mut key = vec![
        PTR,
        INT,
        TOPOLOGY,
        INDEX,
        PTR,
        INT,
        INT,
        "System.Boolean",
        INT,
    ];
    if lod {
        params.push(TypeSig::I4);
        key.push(INT);
    }
    if !mono6::matches_call(def, &params, &TypeSig::Void)
        || vm.has_any_binding(MESH, SET_INDICES, arity, true)
    {
        return;
    }
    let (e, owner) = (e.clone(), owner.clone());
    vm.bind(
        MethodKey::new(MESH, SET_INDICES, &key, true),
        move |vm, args| {
            let [
                raw,
                Value::I32(sub),
                Value::I32(0),
                Value::I32(format),
                source,
                Value::I32(start),
                Value::I32(count),
                bounds,
                Value::I32(base),
                tail @ ..,
            ] = args
            else {
                return Err(host(
                    "NativeArray Mesh indices require a verified CPU triangle range",
                ));
            };
            let level = match (lod, tail) {
                (false, []) => 0,
                (true, [Value::I32(n)]) => len(*n)?,
                _ => return Err(host("invalid Mesh LOD argument")),
            };
            let width = match format {
                0 => 2,
                1 => 4,
                _ => return Err(host("unknown NativeArray Mesh index format")),
            };
            let (sub, start, count) = (len(*sub)?, len(*start)?, len(*count)?);
            let base = u32::try_from(*base).map_err(|_| host("negative Mesh base vertex"))?;
            let recalc = bool_arg(bounds)?;
            let obj = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, raw)?;
            let id = e.world()?.id(&obj)?;
            prepare_cpu_submesh(&e, id, sub, count)?;
            let bytes = read_rows(&e, vm, source, start, count, width, None)?;
            let indices = bytes
                .chunks_exact(width)
                .map(|row| {
                    if width == 2 {
                        u32::from(u16::from_le_bytes(row.try_into().unwrap()))
                    } else {
                        u32::from_le_bytes(row.try_into().unwrap())
                    }
                })
                .collect();
            publish_cpu_submesh(&e, id, sub, base, indices, recalc, level)?;
            Ok(None)
        },
    );
}

pub(super) fn prepare_cpu_submesh(e: &Engine, id: i32, sub: usize, count: usize) -> R<()> {
    let data = mesh(e, id)?;
    if data.script_access_disabled || sub >= data.submeshes.len() || count % 3 != 0 {
        return Err(host("invalid or inaccessible CPU triangle submesh"));
    }
    if data
        .submeshes
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != sub)
        .try_fold(count, |n, (_, s)| n.checked_add(s.indices.len()))
        .is_none_or(|n| n > crate::MAX_OBJECTS)
    {
        return Err(host("combined Mesh index output exceeds budget"));
    }
    Ok(())
}

pub(super) fn publish_cpu_submesh(
    e: &Engine,
    id: i32,
    sub: usize,
    base: u32,
    indices: Vec<u32>,
    recalc: bool,
    level: usize,
) -> R<()> {
    prepare_cpu_submesh(e, id, sub, indices.len())?;
    let data = mesh(e, id)?;
    if indices.iter().any(|index| {
        (data.index_format == 0 && *index > u32::from(u16::MAX))
            || index
                .checked_add(base)
                .is_none_or(|i| (i as usize) >= data.positions.len())
    }) {
        return Err(host(
            "CPU triangle index outside Mesh vertex range or format",
        ));
    }
    if level >= data.lod_count() {
        return Err(host("invalid Mesh LOD"));
    }
    let replacement = if data.lods.is_some() {
        let (span, rows) = super::lod::splice(&data, sub, level, indices.len())?;
        let count = data.submeshes[sub].indices.len() - span.len() + indices.len();
        prepare_cpu_submesh(e, id, sub, count)?;
        super::lod::budget(&data, data.lod_count(), None)?;
        Some((span, rows))
    } else {
        None
    };
    drop(data);
    update(e, id, |m| {
        if let Some((span, rows)) = replacement {
            let table = m.lods.as_mut().expect("multi-level mesh");
            while table.ranges.len() <= sub {
                let n = m.submeshes[table.ranges.len()].indices.len();
                table.ranges.push(vec![[0, n as u32]; table.count]);
            }
            table.ranges[sub] = rows;
            let dest = &mut m.submeshes[sub];
            dest.indices.splice(span, indices);
            dest.base_vertex = base;
        } else {
            m.submeshes[sub] = SubMesh {
                topology: 0,
                indices,
                base_vertex: base,
            };
        }
        m.index_starts.clear();
        if recalc {
            m.recalculate_bounds();
        }
    })?;
    buffers::repack_existing(e, id)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let Ok(owner) = vm.find_type(asm, MESH) else {
        return;
    };
    install_vertices(vm, e, asm, &owner);
    install_indices(vm, e, asm, &owner);
}

#[cfg(test)]
#[path = "modern_native_geometry_tests.rs"]
mod tests;
