// SPDX-License-Identifier: MPL-2.0
//! Mesh through 5.6. Arrays and index lists are InternalCalls on the public
//! methods until 5.3; 5.4-5.6 use early `*Impl` shapes behind managed checks.
use super::*;

const M: &str = "UnityEngine.Mesh";
const BAD_SUBMESH: &str = "Failed getting triangles. Submesh index is out of bounds.";

/// Triangle strips are resident as lists; every odd triangle is flipped and
/// degenerate stitches vanish.
fn strip_triangles(strip: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(strip.len().saturating_sub(2) * 3);
    for (i, t) in strip.windows(3).enumerate() {
        if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
            continue;
        }
        out.extend(if i & 1 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] });
    }
    out
}

// Connect disjoint triangles with zero-area stitches. Parity must also
// match when a new face shares the last edge of the previous face.
fn triangles_to_strip(list: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    for t in list.chunks_exact(3) {
        if let Some(&last) = out.last() {
            let prev = out[out.len()-2];
            let odd = out.len() % 2 != 0;
            if (if odd { [last, prev] } else { [prev, last] }) == t[..2] {
                out.push(t[2]);
                continue;
            }
            out.extend([last, t[0]]);
            if odd { out.push(t[0]); }
        }
        out.extend_from_slice(t);
    }
    out
}

#[test]
fn strip_readback_preserves_winding_at_shared_edges_and_stitches() {
    for list in [vec![], vec![0,1,2], vec![0,1,2,2,1,3,2,3,4], vec![3,5,7,9,11,2,2,11,4,4,5,6]] {
        assert_eq!(strip_triangles(&triangles_to_strip(&list)),list);
    }
}

/// `submesh` -1 replaces the whole index buffer with one submesh.
fn store(e: &Engine, id: i32, submesh: i32, topology: i32, indices: Vec<u32>, bounds: bool) -> R<()> {
    store_indices(e, id, submesh, topology, indices, bounds, None)
}

fn store_indices(e: &Engine, id: i32, submesh: i32, topology: i32, indices: Vec<u32>, bounds: bool, strip: Option<Vec<u32>>) -> R<()> {
    let current = mesh(e, id)?;
    if current.script_access_disabled {
        e.warn("Cannot write triangles: mesh is not readable");
        return Ok(());
    }
    let count = current.submeshes.len().max(1);
    drop(current);
    let slot = usize::try_from(submesh.max(0)).unwrap_or(0);
    if submesh < -1 || slot >= count {
        e.warn("Failed setting triangles. Submesh index is out of bounds.");
        return Ok(());
    }
    update(e, id, |m| {
        if submesh == -1 {
            m.legacy_strips.clear();
        }
        if let Some(strip) = strip {
            m.legacy_strips.insert(slot, strip.into());
        } else {
            m.legacy_strips.remove(&slot);
        }
        m.submeshes.resize(if submesh == -1 { 1 } else { count }, SubMesh::default());
        m.submeshes[slot] = SubMesh { topology, indices, base_vertex: 0 };
        m.index_starts.clear();
        if bounds {
            m.recalculate_bounds();
        }
    })?;
    buffers::repack_existing(e, id)
}

fn load(e: &Engine, id: i32, submesh: i32) -> R<Vec<u32>> {
    let m = mesh(e, id)?;
    if m.script_access_disabled {
        e.warn("Cannot read triangles: mesh is not readable");
        return Ok(Vec::new());
    }
    let selected = if submesh == -1 {
        &m.submeshes[..]
    } else if let Some(s) = usize::try_from(submesh).ok().and_then(|i| m.submeshes.get(i)) {
        std::slice::from_ref(s)
    } else {
        // A mesh always has one, possibly empty, submesh.
        if submesh != 0 {
            e.warn(BAD_SUBMESH);
        }
        &[]
    };
    Ok(selected.iter().flat_map(|s| s.indices.iter().map(|i| i + s.base_vertex)).collect())
}

fn int_array(vm: &mut Runtime, values: Vec<u32>) -> R<Option<Value>> {
    let ty = vm.builtin("System.Int32");
    let values = values.into_iter().map(|v| Value::I32(v as i32)).collect();
    Ok(Some(Value::Object(vm.new_array(ty, values)?)))
}

/// Indices of an `int[]`, `List<int>` or 16-bit array argument.
fn read_ints(vm: &Runtime, value: &Value, limit: Option<usize>) -> R<Vec<u32>> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let object = value.as_object()?;
    if matches!(vm.heap.get(object)?, ObjectData::Array { .. }) {
        return ints(vm, value, 0, limit.unwrap_or(u32::MAX as usize));
    }
    let (array, count) = vm.list_backing(object)?;
    ints(vm, &Value::Object(array), 0, count)
}

/// Channel number of `uv + set` in this framework's ShaderChannel order.
fn uv_channel(e: &Engine, set: i32) -> R<i32> {
    if !(0..=3).contains(&set) {
        return Err(host("The uv index is invalid (must be in [0..3])"));
    }
    Ok(set + if e.legacy_channels() { 3 } else { 4 })
}

fn list_channel(e: &Engine, vm: &mut Runtime, id: i32, channel: i32, list: &Value) -> R<()> {
    if mesh(e, id)?.script_access_disabled {
        e.warn("Cannot write a vertex channel: mesh is not readable");
        return Ok(());
    }
    if list.is_null() {
        return set_channel(e, vm, id, channel, list, 0, 0);
    }
    let (array, count) = vm.list_backing(list.as_object()?)?;
    set_channel(e, vm, id, channel, &Value::Object(array), count, 0)
}

type Handler = fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>>;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    use crate::native::bind::generated_wrappers::release;
    if !(1..=5).contains(&release(&e.unity_version)) {
        return;
    }
    // An existing reader or writer for this release stays in charge.
    let mut bind = |name: &str, arity: usize, f: Handler| {
        if !vm.has_any_binding(M, name, arity, false) {
            on(vm, e, M, &[name], arity, false, f);
        }
    };

    bind("Clear", 0, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, |m| {
            *m = MeshData {
                index_format: m.index_format,
                dynamic: m.dynamic,
                script_access_disabled: m.script_access_disabled,
                ..Default::default()
            };
        })?;
        e.gfx()?.mesh_buffers.remove(&id);
        Ok(None)
    });
    bind("get_triangles", 0, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let values = load(e, id, -1)?;
        int_array(vm, values)
    });
    bind("set_triangles", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e, id, -1, 0, read_ints(vm, &a[1], None)?, true)?;
        Ok(None)
    });
    for name in ["GetTriangles", "GetIndices"] {
        bind(name, 1, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = load(e, id, a[1].as_i32()?.max(0))?;
            int_array(vm, values)
        });
    }
    for name in ["GetTrianglesNonAllocImpl", "GetIndicesNonAllocImpl"] {
        bind(name, 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = load(e, id, a[2].as_i32()?)?.into_iter().map(|v| Value::I32(v as i32)).collect();
            vm.list_assign(a[1].as_object()?, values)?;
            Ok(None)
        });
    }
    for name in ["SetTriangles", "SetTrianglesInternal"] {
        bind(name, 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            store(e, id, a[2].as_i32()?.max(0), 0, read_ints(vm, &a[1], None)?, true)?;
            Ok(None)
        });
    }
    bind("GetTriangleStrip", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let slot = a[1].as_i32()?;
        let m = mesh(e, id)?;
        if m.script_access_disabled {
            e.warn("Cannot read triangles: mesh is not readable");
            return int_array(vm, vec![]);
        }
        let Ok(i) = usize::try_from(slot) else {
            e.warn(BAD_SUBMESH);
            return int_array(vm, vec![]);
        };
        let Some(sub) = m.submeshes.get(i) else {
            if i != 0 { e.warn(BAD_SUBMESH); }
            return int_array(vm, vec![]);
        };
        let strip = match m.legacy_strips.get(&i) {
            Some(raw) if sub.topology == 0 && strip_triangles(raw) == sub.indices => raw.to_vec(),
            _ if sub.topology == 1 => sub.indices.clone(),
            _ if sub.topology == 0 => triangles_to_strip(&sub.indices),
            _ => vec![],
        };
        int_array(vm, strip.into_iter().map(|v| v + sub.base_vertex).collect())
    });
    bind("SetTriangleStrip", 2, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let strip = read_ints(vm, &a[1], None)?;
        store_indices(e, id, a[2].as_i32()?.max(0), 0, strip_triangles(&strip), true, Some(strip))?;
        Ok(None)
    });
    bind("SetTrianglesDontRebuildCollisionTriangles", 3, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut indices = read_ints(vm, &a[1], None)?;
        if bool_arg(&a[2])? {
            indices = strip_triangles(&indices);
        }
        store(e, id, a[3].as_i32()?.max(0), 0, indices, false)?;
        Ok(None)
    });
    bind("SetIndices", 3, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e, id, a[3].as_i32()?.max(0), a[2].as_i32()?, read_ints(vm, &a[1], None)?, true)?;
        Ok(None)
    });
    bind("SetTrianglesImpl", 4, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let size = a[3].as_i32()?.max(0) as usize;
        store(e, id, a[1].as_i32()?, 0, read_ints(vm, &a[2], Some(size))?, bool_arg(&a[4])?)?;
        Ok(None)
    });
    bind("SetIndicesImpl", 5, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let size = a[4].as_i32()?.max(0) as usize;
        store(e, id, a[1].as_i32()?, a[2].as_i32()?, read_ints(vm, &a[3], Some(size))?, bool_arg(&a[5])?)?;
        Ok(None)
    });
    bind("GetTopology", 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let submesh = a[1].as_i32()?;
        let m = mesh(e, id)?;
        let found = usize::try_from(submesh).ok().and_then(|i| m.submeshes.get(i));
        if found.is_none() && submesh != 0 {
            e.warn("Failed getting topology. Submesh index is out of bounds.");
        }
        Ok(Some(Value::I32(found.map_or(0, |s| s.topology))))
    });
    bind("GetIndexCount", 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = mesh(e, id)?;
        let sub = usize::try_from(a[1].as_i32()?).ok().and_then(|i| m.submeshes.get(i));
        Ok(Some(Value::I32(sub.map_or(0, |s| s.indices.len() as i32))))
    });
    bind("GetIndexStart", 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = mesh(e, id)?;
        let sub = usize::try_from(a[1].as_i32()?).ok().filter(|&i| i < m.submeshes.len());
        Ok(Some(Value::I32(sub.map_or(0, |i| m.index_start(i) as i32))))
    });
    for name in ["RecalculateNormals", "RecalculateTangents"] {
        let tangents: Handler = |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            update(e, id, |m| recalculate_surface(m, true))?;
            Ok(None)
        };
        let normals: Handler = |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            update(e, id, |m| recalculate_surface(m, false))?;
            Ok(None)
        };
        bind(name, 0, if name == "RecalculateTangents" { tangents } else { normals });
    }
    for arity in [3, 4] {
        // The fourth operand (5.6) asks for lightmap UV rescaling.
        bind("CombineMeshes", arity, |e, vm, a| {
            if a.get(4).map(bool_arg).transpose()? == Some(true) {
                return Err(host("Mesh.CombineMeshes with lightmap data"));
            }
            combine(e, vm, a)
        });
    }
    bind("SetVerticesInternal", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        list_channel(e, vm, id, 0, &a[1])?;
        Ok(None)
    });
    bind("SetNormalsInternal", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        list_channel(e, vm, id, 1, &a[1])?;
        Ok(None)
    });
    bind("SetTangentsInternal", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        list_channel(e, vm, id, if e.legacy_channels() { 7 } else { 2 }, &a[1])?;
        Ok(None)
    });
    for name in ["SetColorsInternal", "SetColors32Internal"] {
        bind(name, 1, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            list_channel(e, vm, id, if e.legacy_channels() { 2 } else { 3 }, &a[1])?;
            Ok(None)
        });
    }
    // 5.2: (List uvs, channel, dim). 5.3: (Array uvs, channel, dim, size).
    bind("SetUVInternal", 3, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let channel = uv_channel(e, a[2].as_i32()?)?;
        list_channel(e, vm, id, channel, &a[1])?;
        Ok(None)
    });
    bind("SetUVsInternal", 4, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let channel = uv_channel(e, a[2].as_i32()?)?;
        set_channel(e, vm, id, channel, &a[1], a[4].as_i32()?.max(0) as usize, 0)?;
        Ok(None)
    });
    bind("GetUVsInternal", 3, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let channel = uv_channel(e, a[2].as_i32()?)?;
        let (name, rows) = get_channel(e, vm, id, channel, a[3].as_i32()?.clamp(2, 4) as usize, false)?;
        let values = rows.iter().map(|r| e.layouts.make(vm, &name, r)).collect::<R<Vec<_>>>()?;
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(a[1].as_object()?)? else {
            return Err(host("Mesh UV array"));
        };
        let n = values.len().min(elements.len());
        elements.write_range(0, &values[..n])?;
        Ok(None)
    });
    bind("CheckCanAccessUVChannel", 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let valid = (0..=3).contains(&a[1].as_i32()?);
        Ok(Some(Value::I32(i32::from(valid && !mesh(e, id)?.script_access_disabled))))
    });
    bind("PrintErrorCantAccessMesh", 1, |e, _, a| {
        e.warn(format!("Not allowed to access vertex channel {}: mesh is not readable", a[1].as_i32()?));
        Ok(None)
    });
    bind("PrintErrorCantAccessMeshForIndices", 0, |e, _, _| {
        e.warn("Not allowed to access triangles/indices: mesh is not readable");
        Ok(None)
    });
    for name in ["PrintErrorBadSubmeshIndexTriangles", "PrintErrorBadSubmeshIndexIndices"] {
        bind(name, 0, |e, _, _| {
            e.warn(BAD_SUBMESH);
            Ok(None)
        });
    }
    // Later moved to NoAllocHelpers.
    for (owner, names) in [
        (M, &["ExtractListData", "ExtractArrayFromList"][..]),
        ("UnityEngine.Material", &["ExtractArrayFromList"]),
        ("UnityEngine.MaterialPropertyBlock", &["ExtractArrayFromList"]),
        ("UnityEngine.Shader", &["ExtractArrayFromList"]),
        ("UnityEngine.Graphics", &["ExtractArrayFromList"]),
    ] {
        on(vm, e, owner, names, 1, true, |_, vm, a| {
            if a[0].is_null() {
                return Ok(Some(Value::Null));
            }
            let (array, _) = vm.list_backing(a[0].as_object()?)?;
            Ok(Some(Value::Object(array)))
        });
    }
    on(vm, e, M, &["ResizeList"], 2, true, |_, vm, a| {
        vm.list_resize(a[0].as_object()?, a[1].as_i32()?.max(0) as usize)?;
        Ok(None)
    });
}

#[test]
fn strips_become_wound_triangles_without_stitches() {
    assert_eq!(strip_triangles(&[0, 1, 2, 3]), [0, 1, 2, 2, 1, 3]);
    assert_eq!(strip_triangles(&[0, 1, 2, 2, 3, 3, 4, 5]), [0, 1, 2, 4, 3, 5]);
    assert!(strip_triangles(&[4, 5]).is_empty());
}
