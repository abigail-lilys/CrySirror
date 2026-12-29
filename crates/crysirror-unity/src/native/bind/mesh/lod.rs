// SPDX-License-Identifier: MPL-2.0
//! Mesh LOD ranges in the original Unity 6.2+ Linux Mono API.
//! LOD 0 is implicit until the second level is allocated. The backing
//! submesh still describes *all* indices until the count returns to one.
use super::{
    CLASS_MESH, buffers, managed_buffer, mesh,
    modern_skin_readback::Pin,
    modern_submesh_buffer::core,
    modern_triangle_readback::{ArrayCapsule, edit_struct},
    update,
};
use crate::native::{
    Engine, R, Shared,
    bind::{
        collections,
        extras::get_field,
        managed_utf16::{parameter, typed_referenced_value},
        props::mono6,
    },
    gfx::{MeshData, MeshLods},
    host, math,
};
use crysirror_dotnet::clr::{
    Error, Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey,
};

const MESH: &str = "UnityEngine.Mesh";
const CURVE: &str = "UnityEngine.Mesh+LodSelectionCurve";
const RANGE: &str = "UnityEngine.MeshLodRange";
const FLAGS: &str = "UnityEngine.Rendering.MeshUpdateFlags";
const INT: &str = "System.Int32";
const PTR: &str = "System.IntPtr";
const WRAP: &str = "UnityEngine.Bindings.BlittableArrayWrapper&";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";

pub(super) fn invalid(message: impl Into<String>) -> Error {
    Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

pub(super) fn budget(m: &MeshData, count: usize, limit: Option<usize>) -> R<()> {
    let size = count
        .checked_mul(m.submeshes.len().max(1))
        .ok_or_else(|| host("Mesh LOD size overflow"))?;
    if size > crate::MAX_OBJECTS || limit.is_some_and(|n| size > n / 8) {
        return Err(host("Mesh LOD data exceeds budget"));
    }
    Ok(())
}

fn resize(e: &Engine, id: i32, count: usize, limit: Option<usize>) -> R<()> {
    let data = mesh(e, id)?;
    if count == 0 {
        return Err(invalid("Mesh LOD count must be positive"));
    }
    if count == data.lod_count() {
        return Ok(());
    }
    if count == 1 {
        // Preflight all rows before changing even the first descriptor.
        let mut starts = Vec::with_capacity(data.submeshes.len());
        let mut cursor = 0u32;
        for (i, sub) in data.submeshes.iter().enumerate() {
            let [offset, _] = data
                .lod_range(i, 0)
                .ok_or_else(|| host("missing first level"))?;
            data.lod_indices(i, 0)
                .ok_or_else(|| invalid("LOD 0 outside submesh indices"))?;
            let at = data.index_starts.get(i).copied().unwrap_or(cursor);
            starts.push(
                at.checked_add(offset)
                    .ok_or_else(|| host("Mesh index start overflow"))?,
            );
            cursor = cursor
                .checked_add(sub.indices.len() as u32)
                .ok_or_else(|| host("Mesh index extent overflow"))?;
        }
        drop(data);
        update(e, id, |m| {
            if let Some(table) = m.lods.take() {
                for (sub, row) in m.submeshes.iter_mut().zip(table.ranges) {
                    let [start, n] = row[0];
                    sub.indices
                        .copy_within(start as usize..(start + n) as usize, 0);
                    sub.indices.truncate(n as usize);
                }
            }
            m.index_starts = starts;
        })?;
        return buffers::collapse_descriptors(e, id);
    }
    budget(&data, count, limit)?;
    if data.submeshes.iter().any(|s| s.topology != 0) {
        return Err(invalid("Mesh LODs require triangle topology"));
    }
    drop(data);
    update(e, id, |m| {
        let table = m.lods.get_or_insert_with(|| {
            Box::new(MeshLods {
                count,
                ranges: Vec::new(),
            })
        });
        table.count = count;
        table.ranges.resize_with(m.submeshes.len(), Vec::new);
        for (row, sub) in table.ranges.iter_mut().zip(&m.submeshes) {
            row.resize(count, [0, sub.indices.len() as u32]);
        }
    })
}

fn set(
    e: &Engine,
    id: i32,
    sub: usize,
    first: usize,
    rows: &[[u32; 2]],
    flags: i32,
    limit: Option<usize>,
) -> R<()> {
    let m = mesh(e, id)?;
    let n = m
        .submeshes
        .get(sub)
        .ok_or_else(|| invalid("Invalid submesh index"))?
        .indices
        .len() as u32;
    if m.lods.is_none()
        || first
            .checked_add(rows.len())
            .is_none_or(|end| end > m.lod_count())
    {
        return Err(invalid("Invalid Mesh LOD interval"));
    }
    // MeshUpdateFlags.DontValidateIndices is bit 0, but native LOD
    // validation specifically checks bit 4 (DontValidateLodRanges).
    if flags & 16 == 0 {
        for &[start, count] in rows {
            if start > n || count > n - start {
                return Err(invalid(format!(
                    "Lod Range outside of submesh indices - got startIndex = {start} indexCount = {count} should be [0,{n})"
                )));
            }
        }
    }
    if rows.is_empty() {
        return Ok(());
    }
    budget(&m, m.lod_count(), limit)?;
    drop(m);
    update(e, id, |m| {
        let table = m.lods.as_mut().expect("checked multi-level table");
        while table.ranges.len() <= sub {
            let n = m.submeshes[table.ranges.len()].indices.len();
            table.ranges.push(vec![[0, n as u32]; table.count]);
        }
        table.ranges[sub][first..first + rows.len()].copy_from_slice(rows);
    })
}

fn index(v: &Value) -> R<usize> {
    usize::try_from(v.as_i32()?).map_err(|_| invalid("Negative Mesh LOD argument"))
}

fn input(
    vm: &mut Runtime,
    e: &Engine,
    span: Option<&TypeHandle>,
    src: &Value,
    start: usize,
    count: usize,
) -> R<Vec<[u32; 2]>> {
    if count > crate::MAX_OBJECTS
        || vm
            .resource_limits()
            .max_native_allocation_bytes
            .is_some_and(|n| count > n / 8)
    {
        return Err(host("Mesh LOD input exceeds budget"));
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = if let Some(ty) = span {
        let slot = typed_referenced_value(vm, src, ty)?;
        let n = index(&get_field(vm, &slot, "length")?)?;
        if start.checked_add(count).is_none_or(|end| end > n) {
            return Err(invalid("Mesh LOD input exceeds span"));
        }
        let ptr = get_field(vm, &slot, "begin")?.as_native_int()? as usize;
        vm.check_owned_guest_range(ptr, n * 8)?;
        vm.read_native(
            ptr.checked_add(start * 8)
                .ok_or_else(|| host("LOD input offset overflow"))?,
            count * 8,
        )?
    } else {
        collections::read_mesh_slice(e, vm, src, count * 8)?
    };
    Ok(bytes
        .chunks_exact(8)
        .map(|b| {
            [
                u32::from_le_bytes(b[..4].try_into().unwrap()),
                u32::from_le_bytes(b[4..].try_into().unwrap()),
            ]
        })
        .collect())
}

#[derive(Clone)]
struct Layout {
    owner: TypeHandle,
    curve: TypeHandle,
    range: TypeHandle,
    capsule: ArrayCapsule,
    span: TypeHandle,
}

impl Layout {
    fn invoke(&self, name: &str, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
        let object = mono6::asset_receiver(e, vm, &self.owner, CLASS_MESH, &a[0])?;
        let id = e.world()?.id(&object)?;
        let data = mesh(e, id)?;
        if !data.verified_procedural_lod && buffers::explicit_index_capacity(e, id)?.is_none() {
            return Err(host("Mesh has no verified procedural LOD data"));
        }
        let limit = vm.resource_limits().max_native_allocation_bytes;
        match name {
            "SetLodCount_Injected" => {
                drop(data);
                resize(e, id, index(&a[1])?, limit)?;
            }
            "GetLodSelectionCurve_Injected" => {
                let mut out = typed_referenced_value(vm, &a[1], &self.curve)?;
                let [s, b] = data.lod_curve;
                edit_struct(
                    vm,
                    &mut out,
                    &[("m_LodSlope", Value::F32(s)), ("m_LodBias", Value::F32(b))],
                )?;
                math::put(vm, &a[1], out)?;
            }
            "SetLodSelectionCurve_Injected" => {
                let v = typed_referenced_value(vm, &a[1], &self.curve)?;
                let s = get_field(vm, &v, "m_LodSlope")?.as_f32()?;
                let b = get_field(vm, &v, "m_LodBias")?.as_f32()?;
                if s.is_nan() || s <= 0.001 {
                    return Err(invalid("LodSlope needs to be set to a positive number."));
                }
                drop(data);
                update(e, id, |m| m.lod_curve = [s, b])?;
            }
            "GetLod_Injected" => {
                let [start, count] = data
                    .lod_range(index(&a[1])?, index(&a[2])?)
                    .ok_or_else(|| invalid("Invalid submesh or level index"))?;
                let mut out = typed_referenced_value(vm, &a[3], &self.range)?;
                edit_struct(
                    vm,
                    &mut out,
                    &[
                        ("m_IndexStart", Value::I32(start as i32)),
                        ("m_IndexCount", Value::I32(count as i32)),
                    ],
                )?;
                math::put(vm, &a[3], out)?;
            }
            "SetLodImpl_Injected" => {
                let entry = typed_referenced_value(vm, &a[3], &self.range)?;
                let row = [
                    get_field(vm, &entry, "m_IndexStart")?.as_i32()? as u32,
                    get_field(vm, &entry, "m_IndexCount")?.as_i32()? as u32,
                ];
                drop(data);
                set(
                    e,
                    id,
                    index(&a[1])?,
                    index(&a[2])?,
                    &[row],
                    a[4].as_i32()?,
                    limit,
                )?;
            }
            "SetLodsFromArray_Injected" | "SetLodsFromNativeArray_Injected" => {
                let (span, start, k) = if a.len() == 6 {
                    (Some(&self.span), index(&a[2])?, 3)
                } else {
                    (None, 0, 2)
                };
                let count = index(&a[k])?;
                if count > data.lod_count() {
                    return Err(invalid("Level ranges exceed Mesh LOD count"));
                }
                drop(data);
                let rows = input(vm, e, span, &a[1], start, count)?;
                set(
                    e,
                    id,
                    index(&a[k + 1])?,
                    0,
                    &rows,
                    a[k + 2].as_i32()?,
                    limit,
                )?;
            }
            "GetLodsAlloc_Injected" | "GetLodsNonAlloc_Injected" => {
                let allocate = name == "GetLodsAlloc_Injected";
                let sub = index(&a[if allocate { 1 } else { 2 }])?;
                let count = data.lod_count();
                let mut words = Vec::with_capacity(count * 2);
                for i in 0..count {
                    let [start, n] = data
                        .lod_range(sub, i)
                        .ok_or_else(|| invalid("Invalid submesh index"))?;
                    words.extend([start as i32, n as i32]);
                }
                if allocate {
                    self.capsule.write_words(vm, &a[2], 2, &words)?;
                } else {
                    let (base, n) =
                        Pin::for_version(&e.unity_version).read(vm, &a[1], &self.capsule.ty)?;
                    if n < count {
                        return Err(invalid("Mesh LOD destination too short"));
                    }
                    vm.check_owned_guest_range(base, count * 8)?;
                    vm.write_native(
                        base,
                        &words
                            .into_iter()
                            .flat_map(i32::to_le_bytes)
                            .collect::<Vec<_>>(),
                    )?;
                }
            }
            _ => return Err(host("unknown Mesh LOD operation")),
        }
        Ok(None)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, capsule: Option<&ArrayCapsule>) {
    let (Some(asm), Some(capsule)) = (core(vm, e), capsule) else {
        return;
    };
    let (Ok(owner), Ok(curve), Ok(range), Ok(h)) = (
        vm.find_type(asm, MESH),
        vm.find_type(asm, CURVE),
        vm.find_type(asm, RANGE),
        vm.find_method(asm, MESH, "SetLodsFromArray_Injected", 6),
    ) else {
        return;
    };
    let Ok(sig) = vm
        .assembly(asm)
        .and_then(|a| a.method(h.token))
        .map(|m| m.signature.params[1].clone())
    else {
        return;
    };
    let Some((_, span)) = parameter(vm, asm, &sig) else {
        return;
    };
    if !managed_buffer::declared_vertex_span_module(vm, e, asm, &span) {
        return;
    }
    super::modern_skin_list::install(vm, e, &[RANGE]);
    let layout = Layout {
        owner,
        curve,
        range,
        span,
        capsule: capsule.clone(),
    };
    for (name, args) in [
        ("SetLodCount_Injected", &[PTR, INT][..]),
        (
            "GetLodSelectionCurve_Injected",
            &[PTR, "UnityEngine.Mesh+LodSelectionCurve&"],
        ),
        (
            "SetLodSelectionCurve_Injected",
            &[PTR, "UnityEngine.Mesh+LodSelectionCurve&"],
        ),
        (
            "GetLod_Injected",
            &[PTR, INT, INT, "UnityEngine.MeshLodRange&"],
        ),
        (
            "SetLodImpl_Injected",
            &[PTR, INT, INT, "UnityEngine.MeshLodRange&", FLAGS],
        ),
        (
            "SetLodsFromArray_Injected",
            &[PTR, SPAN, INT, INT, INT, FLAGS],
        ),
        (
            "SetLodsFromNativeArray_Injected",
            &[PTR, PTR, INT, INT, FLAGS],
        ),
        ("GetLodsAlloc_Injected", &[PTR, INT, WRAP]),
        ("GetLodsNonAlloc_Injected", &[PTR, WRAP, INT]),
    ] {
        let Ok(h) = vm.find_method(asm, MESH, name, args.len()) else {
            continue;
        };
        if !vm
            .assembly(asm)
            .and_then(|a| a.method(h.token))
            .is_ok_and(|m| mono6::matches_call(m, &m.signature.params, &TypeSig::Void))
        {
            continue;
        }
        let l = layout.clone();
        let engine = e.clone();
        vm.bind(MethodKey::new(MESH, name, args, true), move |vm, a| {
            l.invoke(name, &engine, vm, a)
        });
    }
}

/// SetIndices replaces the non-shared extent of a level. Fresh levels
/// alias the same physical triangles. Writing one must leave the others
/// intact rather than overwriting the backing submesh in place.
pub(super) fn splice(
    m: &MeshData,
    sub: usize,
    level: usize,
    added: usize,
) -> R<(std::ops::Range<usize>, Vec<[u32; 2]>)> {
    let mut rows = (0..m.lod_count())
        .map(|i| m.lod_range(sub, i).ok_or_else(|| host("missing Mesh LOD")))
        .collect::<R<Vec<_>>>()?;
    let [mut start, old] = *rows
        .get(level)
        .ok_or_else(|| invalid("Invalid Mesh LOD index"))?;
    let n = m.submeshes[sub].indices.len() as u32;
    if rows.iter().any(|&[at, count]| at > n || count > n - at) {
        return Err(invalid("Invalid Mesh LOD range"));
    }
    let mut end = start + old;
    for (i, &[at, len]) in rows.iter().enumerate() {
        if i == level {
            continue;
        }
        let until = at + len;
        if at <= start && start < until && end > until {
            start = until;
        } else if at > start && end > at && end <= until {
            end = at;
        } else if at <= start && end <= until {
            start = if level == 0 {
                0
            } else {
                let [a, b] = rows[level - 1];
                a + b
            };
            end = start;
        }
    }
    let added = u32::try_from(added).map_err(|_| host("Mesh index length overflow"))?;
    let delta = added as i64 - (end - start) as i64;
    let total = n as i64 + delta;
    if total > crate::MAX_OBJECTS as i64 {
        return Err(host("Mesh LOD index budget exceeded"));
    }
    for (i, [at, len]) in rows.iter_mut().enumerate() {
        if i == level {
            *at = start;
            *len = added;
        } else if *at >= start {
            *at = u32::try_from(*at as i64 + delta).map_err(|_| host("Mesh LOD shift overflow"))?;
        }
        if *at as i64 + *len as i64 > total {
            return Err(invalid("Mesh LOD resize exceeds submesh"));
        }
    }
    Ok((start as usize..end as usize, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::gfx::SubMesh;
    #[test]
    fn shared_and_partial_level_replacements_keep_peer_indices() {
        let mut m = MeshData {
            submeshes: vec![SubMesh {
                indices: (0..9).collect(),
                ..Default::default()
            }],
            lods: Some(Box::new(MeshLods {
                count: 2,
                ranges: vec![vec![[0, 9], [0, 9]]],
            })),
            ..Default::default()
        };
        assert_eq!(splice(&m, 0, 1, 3).unwrap(), (9..9, vec![[0, 9], [9, 3]]));
        assert_eq!(splice(&m, 0, 0, 3).unwrap(), (0..0, vec![[0, 3], [3, 9]]));
        m.lods.as_mut().unwrap().ranges[0] = vec![[0, 6], [3, 6]];
        assert_eq!(splice(&m, 0, 0, 6).unwrap(), (0..3, vec![[0, 6], [6, 6]]));
        assert_eq!(splice(&m, 0, 1, 0).unwrap(), (6..9, vec![[0, 6], [6, 0]]));
        assert!(splice(&m, 0, 2, 3).is_err());
        m.lods.as_mut().unwrap().ranges[0][0] = [u32::MAX, 2];
        assert!(m.lod_indices(0, 0).is_none());
        assert!(splice(&m, 0, 1, 3).is_err());
    }
}
