// SPDX-License-Identifier: MPL-2.0
//! The advanced Mesh API (2019): vertex-attribute layouts, raw vertex and
//! index buffer writes, sub-mesh descriptors, non-allocating index reads and
//! NativeArray channel/index/bone-weight uploads.
//!
//! Meshes keep decoded channels; a script-defined layout (SetVertexBufferParams)
//! says how raw stream bytes decode into them. Attributes of a stream are
//! packed in descriptor order. Without a script layout the reported layout
//! is the decoded channels as Float32 (blend indices as UInt32) in stream 0.
//! Optimize* keep the data order, which is a valid result of those calls.
use super::*;
mod plugin;
mod blend;
mod managed_views;
pub(crate) mod device;
pub(crate) mod weights;
mod staged;
pub(crate) use staged::Staged;
pub(crate) use plugin::release_stale_views;
use plugin::plugin_view;
use crate::native::gfx::{MeshSkin, SubMesh};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Attr {
    /// VertexAttribute: Position 0, Normal 1, Tangent 2, Color 3,
    /// TexCoord0-7 4..=11, BlendWeight 12, BlendIndices 13.
    pub(super) attr: i32,
    /// VertexAttributeFormat: Float32 0, Float16 1, UNorm8 2, SNorm8 3,
    /// UNorm16 4, SNorm16 5, UInt8 6, SInt8 7, UInt16 8, SInt16 9, UInt32 10,
    /// SInt32 11.
    pub(super) format: i32,
    pub(super) dim: i32,
    pub(super) stream: i32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Descriptor {
    bounds: (Vec3, Vec3),
    index_start: i32,
    index_count: i32,
    topology: i32,
    base_vertex: i32,
    first_vertex: i32,
    vertex_count: i32,
}

impl Descriptor {
    fn recalculate(&mut self, positions: &[Vec3], indices: &[u32]) {
        let mut first = i64::MAX;
        let mut last = i64::MIN;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for &index in indices {
            let vertex = i64::from(index) + i64::from(self.base_vertex);
            first = first.min(vertex);
            last = last.max(vertex);
            if let Some(position) = usize::try_from(vertex).ok().and_then(|i| positions.get(i)) {
                min = min.min(*position);
                max = max.max(*position);
            }
        }
        self.first_vertex = if indices.is_empty() { 0 } else { first as i32 };
        self.vertex_count = if indices.is_empty() { 0 } else { (last - first + 1) as i32 };
        self.bounds = if min.x <= max.x {
            ((min + max) * 0.5, (max - min) * 0.5)
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Buffers {
    layout: Vec<Attr>,
    indices: Vec<u32>,
    explicit_index: bool,
    descriptors: HashMap<i32, Descriptor>,
}

pub(super) fn repack_existing(e:&Engine,id:i32) -> R<()> {
    if !e.gfx()?.mesh_buffers.get(&id).is_some_and(|b| !b.indices.is_empty()) {
        return Ok(());
    }
    let mesh=mesh(e,id)?;
    let mut gfx=e.gfx()?;
    let b=gfx.mesh_buffers.get_mut(&id).ok_or_else(||host("missing mesh buffers"))?;
    b.indices.clear();
    b.explicit_index = false;
    b.descriptors.clear();
    for (i,sub) in mesh.submeshes.iter().enumerate() {
        let start=b.indices.len() as i32;
        b.indices.extend_from_slice(&sub.indices);
        let mut d = Descriptor {
            index_start: start,
            index_count: sub.indices.len() as i32,
            topology: sub.topology,
            base_vertex: sub.base_vertex as i32,
            ..Descriptor::default()
        };
        d.recalculate(&mesh.positions, &sub.indices);
        b.descriptors.insert(i as i32, d);
    }
    Ok(())
}

/// Explicit byte-buffer uploads can precede setting the number of
/// submeshes. Resizing only descriptors must not repack away those bytes.
pub(super) fn repack_after_submesh_resize(e: &Engine, id: i32) -> R<()> {
    if e.gfx()?.mesh_buffers.get(&id).is_some_and(|b| b.explicit_index) {
        return Ok(());
    }
    repack_existing(e, id)
}

pub(super) fn explicit_index_capacity(e: &Engine, id: i32) -> R<Option<usize>> {
    Ok(e.gfx()?.mesh_buffers.get(&id).filter(|b| b.explicit_index).map(|b| b.indices.len()))
}

pub(super) fn allocate_index_buffer(
    e: &Engine,
    vm: &Runtime,
    id: i32,
    count: usize,
    format: i32,
    checked: bool,
) -> R<()> {
    if !matches!(format, 0 | 1)
        || vm.resource_limits().max_native_allocation_bytes.is_some_and(|limit| count > limit / 4)
    {
        return Err(host("mesh index buffer format or size out of range"));
    }
    if checked {
        let data = mesh(e, id)?;
        if data.script_access_disabled || count > crate::MAX_OBJECTS {
            return Err(host("inaccessible Mesh or excessive index buffer count"));
        }
        // Original SetIndexBufferParams exits before reallocation if the
        // actual byte count and index format are unchanged.
        if data.index_format == format && explicit_index_capacity(e, id)? == Some(count) {
            return Ok(());
        }
    }
    let mut indices = Vec::new();
    indices.try_reserve_exact(count).map_err(|_| host("mesh index allocation failed"))?;
    indices.resize(count, 0);
    update(e, id, |m| {
        m.index_format = format;
        m.lods = None;
        m.index_starts.clear();
        m.submeshes.clear();
        m.submeshes.push(SubMesh::default());
    })?;
    let mut gfx = e.gfx()?;
    let b = gfx.mesh_buffers.entry(id).or_default();
    b.indices = indices;
    b.explicit_index = true;
    b.descriptors.clear();
    Ok(())
}

/// Narrowing a multi-level Mesh changes the visible descriptor, not
/// the backing allocation, vertex bounds, topology or base vertex.
pub(super) fn collapse_descriptors(e: &Engine, id: i32) -> R<()> {
    let data = mesh(e, id)?;
    if let Some(b) = e.gfx()?.mesh_buffers.get_mut(&id) {
        for (&idx, d) in &mut b.descriptors {
            if let Some(sub) = data.submeshes.get(idx as usize) {
                d.index_start = data.index_start(idx as usize) as i32;
                d.index_count = sub.indices.len() as i32;
            }
        }
    }
    Ok(())
}

pub(super) fn truncate_descriptors(e: &Engine, id: i32, count: usize) -> R<()> {
    if let Some(b) = e.gfx()?.mesh_buffers.get_mut(&id) {
        b.descriptors.retain(|index, _| (*index as usize) < count);
    }
    Ok(())
}

pub(super) fn retain_vertex_layout(e: &Engine, id: i32) -> R<()> {
    let attrs = layout(e, id)?;
    if !attrs.is_empty() {
        e.gfx()?.mesh_buffers.entry(id).or_default().layout = attrs;
    }
    Ok(())
}

pub(super) fn discard_index_staging(gfx: &mut crate::native::gfx::Gfx, id: i32) {
    if let Some(buffer) = gfx.mesh_buffers.get_mut(&id) {
        buffer.indices = Vec::new();
        buffer.explicit_index = false;
    }
}

pub(super) fn clear_indices(e: &Engine, id: i32) -> R<()> {
    if let Some(b) = e.gfx()?.mesh_buffers.get_mut(&id) {
        b.indices = Vec::new();
        b.explicit_index = false;
        b.descriptors.clear();
    }
    Ok(())
}

pub(super) fn format_size(format: i32) -> R<usize> {
    Ok(match format {
        0 | 10 | 11 => 4,
        1 | 4 | 5 | 8 | 9 => 2,
        2 | 3 | 6 | 7 => 1,
        _ => return Err(host(format!("invalid VertexAttributeFormat {format}"))),
    })
}

fn read_component(b: &[u8], format: i32) -> f32 {
    match format {
        0 => f32::from_le_bytes(b[..4].try_into().unwrap()),
        1 => half::f16::from_le_bytes([b[0], b[1]]).to_f32(),
        2 => f32::from(b[0]) / 255.0,
        3 => (f32::from(b[0] as i8) / 127.0).max(-1.0),
        4 => f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
        5 => (f32::from(i16::from_le_bytes([b[0], b[1]])) / 32767.0).max(-1.0),
        6 => f32::from(b[0]),
        7 => f32::from(b[0] as i8),
        8 => f32::from(u16::from_le_bytes([b[0], b[1]])),
        9 => f32::from(i16::from_le_bytes([b[0], b[1]])),
        10 => u32::from_le_bytes(b[..4].try_into().unwrap()) as f32,
        _ => i32::from_le_bytes(b[..4].try_into().unwrap()) as f32,
    }
}

fn stride(layout: &[Attr], stream: i32) -> R<usize> {
    layout.iter().filter(|a| a.stream == stream).map(|a| Ok(format_size(a.format)? * a.dim as usize)).sum()
}

fn stream_size(attrs: &[Attr], stream: i32) -> R<i32> {
    let mut size = 0;
    for a in attrs.iter().filter(|a| a.stream == stream) {
        size += format_size(a.format)? as i32 * a.dim;
    }
    Ok(size)
}

pub(super) fn explicit_layout(e: &Engine, id: i32) -> R<Option<Vec<Attr>>> {
    Ok(e.gfx()?.mesh_buffers.get(&id).filter(|b| !b.layout.is_empty()).map(|b| b.layout.clone()))
}

/// Use the same decoded channels and buffer state as the old managed API.
/// Validation of a specific ABI and of descriptor bytes belongs to its caller.
pub(super) fn set_layout(e: &Engine, id: i32, count: usize, attrs: Vec<Attr>) -> R<()> {
    e.gfx()?.mesh_buffers.entry(id).or_default().layout = attrs.clone();
    update(e, id, |m| {
        m.positions.resize(count, Vec3::ZERO);
        let has = |x: i32| attrs.iter().any(|a| a.attr == x);
        if has(1) { m.normals.resize(count, Vec3::ZERO) } else { m.normals.clear() }
        if has(2) { m.tangents.resize(count, Vec4::ZERO) } else { m.tangents.clear() }
        if has(3) { m.colors.resize(count, [1.0; 4]) } else { m.colors.clear() }
        for (i, uv) in m.uv.iter_mut().enumerate() {
            if has(4 + i as i32) { uv.resize(count, Vec4::ZERO) } else { uv.clear() }
        }
        if has(12) || has(13) {
            let skin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
            skin.weight_layout = None;
            skin.packed_weights = Default::default();
            skin.weights.resize(count, [0.0; 4]);
            skin.joints.resize(count, [0; 4]);
        }
    })
}

/// The layout a mesh reports when no script layout is set.
fn default_layout(m: &MeshData) -> Vec<Attr> {
    let mut out = Vec::new();
    if !m.positions.is_empty() {
        out.push(Attr { attr: 0, format: 0, dim: 3, stream: 0 });
    }
    if !m.normals.is_empty() { out.push(Attr { attr: 1, format: 0, dim: 3, stream: 0 }); }
    if !m.tangents.is_empty() { out.push(Attr { attr: 2, format: 0, dim: 4, stream: 0 }); }
    if !m.colors.is_empty() { out.push(Attr { attr: 3, format: 0, dim: 4, stream: 0 }); }
    for (i, uv) in m.uv.iter().enumerate() {
        if !uv.is_empty() { out.push(Attr { attr: 4 + i as i32, format: 0, dim: 2, stream: 0 }); }
    }
    if m.skin.as_ref().is_some_and(|s| !s.weights.is_empty()) {
        out.push(Attr { attr: 12, format: 0, dim: 4, stream: 0 });
        out.push(Attr { attr: 13, format: 10, dim: 4, stream: 0 });
    }
    out
}

pub(super) fn layout(e: &Engine, id: i32) -> R<Vec<Attr>> {
    if let Some(b) = e.gfx()?.mesh_buffers.get(&id).filter(|b| !b.layout.is_empty()) {
        return Ok(b.layout.clone());
    }
    let m = mesh(e, id)?;
    Ok(default_layout(&m))
}

fn write_component(out: &mut Vec<u8>, format: i32, v: f32) {
    match format {
        0 => out.extend(v.to_le_bytes()),
        1 => out.extend(half::f16::from_f32(v).to_le_bytes()),
        2 => out.push((v.clamp(0.0, 1.0) * 255.0).round() as u8),
        3 => out.push((v.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8),
        4 => out.extend(((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()),
        5 => out.extend(((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()),
        6 => out.push(v as u8),
        7 => out.push(v as i8 as u8),
        8 => out.extend((v as u16).to_le_bytes()),
        9 => out.extend((v as i16).to_le_bytes()),
        10 => out.extend((v as u32).to_le_bytes()),
        _ => out.extend((v as i32).to_le_bytes()),
    }
}

/// A mesh's vertex data laid out as its reported attributes: each stream
/// interleaves its attributes, streams follow one another 16-byte aligned.
pub(crate) struct VertexImage {
    pub bytes: Vec<u8>,
    /// Stride of stream 0 in bytes.
    pub stride: usize,
    /// Per attribute: VertexAttribute, format and byte offset of vertex 0.
    pub channels: Vec<(i32, i32, usize)>,
}

pub(crate) fn vertex_image(e: &Engine, id: i32) -> R<VertexImage> {
    let attrs = layout(e, id)?;
    let m = mesh(e, id)?;
    let n = m.positions.len();
    let mut bytes = Vec::new();
    let mut channels = Vec::new();
    let streams = attrs.iter().map(|a| a.stream).max().map_or(0, |s| s + 1);
    for stream in 0..streams {
        bytes.resize(bytes.len().next_multiple_of(16), 0);
        let start = bytes.len();
        let mut offset = 0;
        for a in attrs.iter().filter(|a| a.stream == stream) {
            channels.push((a.attr, a.format, start + offset));
            offset += format_size(a.format)? * a.dim as usize;
        }
        for v in 0..n {
            for a in attrs.iter().filter(|a| a.stream == stream) {
                let lanes: [f32; 4] = match a.attr {
                    0 => m.positions[v].extend(0.0).to_array(),
                    1 => m.normals.get(v).copied().unwrap_or_default().extend(0.0).to_array(),
                    2 => m.tangents.get(v).copied().unwrap_or(Vec4::W).to_array(),
                    3 => m.colors.get(v).copied().unwrap_or([1.0; 4]),
                    4..=11 => m.uv[(a.attr - 4) as usize].get(v).copied().unwrap_or_default().to_array(),
                    12 => m.skin.as_ref().and_then(|s| s.weights.get(v).copied()).unwrap_or_default(),
                    _ => m.skin.as_ref().and_then(|s| s.joints.get(v)).map_or([0.0; 4], |j| j.map(f32::from)),
                };
                for &lane in &lanes[..a.dim as usize] {
                    write_component(&mut bytes, a.format, lane);
                }
            }
        }
    }
    Ok(VertexImage { bytes, stride: stride(&attrs, 0)?, channels })
}

/// Decode `count` vertices of `stream` from `bytes` into channels at `first`.
fn decode_stream(m: &mut MeshData, layout: &[Attr], stream: i32, bytes: &[u8], first: usize, count: usize) -> R<()> {
    let s = stride(layout, stream)?;
    if s == 0 {
        return Err(host(format!("mesh vertex stream {stream} has no attributes")));
    }
    if bytes.len() < count * s {
        return Err(host("mesh vertex data is shorter than the requested vertices"));
    }
    let n = m.positions.len();
    if first + count > n {
        return Err(host(format!("mesh vertex range {first}+{count} exceeds the vertex count {n}")));
    }
    let mut offset = 0;
    for a in layout.iter().filter(|a| a.stream == stream) {
        let size = format_size(a.format)?;
        for v in 0..count {
            let at = v * s + offset;
            let c: Vec<f32> = (0..a.dim as usize).map(|k| read_component(&bytes[at + k * size..], a.format)).collect();
            let get = |k: usize, d: f32| c.get(k).copied().unwrap_or(d);
            let i = first + v;
            match a.attr {
                0 => m.positions[i] = Vec3::new(get(0, 0.0), get(1, 0.0), get(2, 0.0)),
                1 => { m.normals.resize(n, Vec3::ZERO); m.normals[i] = Vec3::new(get(0, 0.0), get(1, 0.0), get(2, 0.0)) }
                2 => { m.tangents.resize(n, Vec4::ZERO); m.tangents[i] = Vec4::new(get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 1.0)) }
                3 => { m.colors.resize(n, [1.0; 4]); m.colors[i] = [get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 1.0)] }
                4..=11 => { let set = &mut m.uv[(a.attr - 4) as usize]; set.resize(n, Vec4::ZERO); set[i] = Vec4::new(get(0, 0.0), get(1, 0.0), get(2, 0.0), get(3, 0.0)) }
                12 | 13 => {
                    let skin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
                    skin.weight_layout = None;
                    skin.packed_weights = Default::default();
                    skin.weights.resize(n, [0.0; 4]);
                    skin.joints.resize(n, [0; 4]);
                    for k in 0..(a.dim as usize).min(4) {
                        if a.attr == 12 { skin.weights[i][k] = c[k] } else { skin.joints[i][k] = c[k] as u16 }
                    }
                }
                other => return Err(host(format!("invalid VertexAttribute {other}"))),
            }
        }
        offset += size * a.dim as usize;
    }
    Ok(())
}

/// Update a byte window of a configured procedural stream in the same mesh
/// revision consumed by the renderer. Formats here are limited to those the
/// decoded channel representation can round trip without losing bits.
pub(super) fn write_configured_vertex_bytes(
    e: &Engine,
    id: i32,
    stream: i32,
    byte_start: usize,
    bytes: &[u8],
    quota: Option<usize>,
) -> R<()> {
    let current = mesh(e, id)?;
    if current.script_access_disabled {
        return Err(host("Mesh vertex data is not CPU accessible"));
    }
    if bytes.is_empty() {
        return Ok(());
    }
    let attrs = explicit_layout(e, id)?
        .ok_or_else(|| host("Mesh vertex byte data needs an explicit procedural layout"))?;
    let attrs: Vec<_> = attrs.into_iter().filter(|a| a.stream == stream).collect();
    if !attrs.iter().all(|a| {
        matches!(a.format, 0 | 1 | 2 | 4) && match a.attr {
            0 | 1 => (1..=3).contains(&a.dim),
            2..=11 => (1..=4).contains(&a.dim),
            _ => false,
        }
    }) {
        return Err(host("unsupported raw Mesh channel format"));
    }
    let width = stride(&attrs, stream)?;
    let capacity = width
        .checked_mul(current.positions.len())
        .ok_or_else(|| host("Mesh stream capacity overflow"))?;
    let byte_end = byte_start
        .checked_add(bytes.len())
        .filter(|end| *end <= capacity && width > 0)
        .ok_or_else(|| host("Mesh vertex byte write out of range"))?;
    let first = byte_start / width;
    let last = byte_end.div_ceil(width);
    let size = (last - first) * width;
    if quota.is_some_and(|n| size > n) {
        return Err(host("Mesh vertex update quota"));
    }
    // Whole records need no extra staging. When an element is smaller
    // than a vertex the original call still scales both offsets by sizeof(T).
    let patched;
    let records = if byte_start % width == 0 && size == bytes.len() {
        bytes
    } else {
        let mut window = Vec::new();
        window.try_reserve_exact(size).map_err(|_| host("Mesh vertex staging allocation"))?;
        for i in first..last {
            for a in &attrs {
                let value = match a.attr {
                    0 => current.positions[i].extend(0.0).to_array(),
                    1 => current.normals.get(i).copied().unwrap_or_default().extend(0.0).to_array(),
                    2 => current.tangents.get(i).copied().unwrap_or(Vec4::W).to_array(),
                    3 => current.colors.get(i).copied().unwrap_or([1.0; 4]),
                    uv => current.uv[(uv - 4) as usize].get(i).copied().unwrap_or_default().to_array(),
                };
                for &x in &value[..a.dim as usize] {
                    write_component(&mut window, a.format, x);
                }
            }
        }
        let rel = byte_start % width;
        window[rel..rel + bytes.len()].copy_from_slice(bytes);
        patched = window;
        &patched
    };
    for row in records.chunks_exact(width) {
        let mut at = 0;
        for a in &attrs {
            let s = format_size(a.format)?;
            let end = at + a.dim as usize * s;
            if matches!(a.format, 0 | 1)
                && row[at..end].chunks_exact(s).any(|bytes| !read_component(bytes, a.format).is_finite())
            {
                return Err(host("non-finite raw Mesh vertex channel"));
            }
            at = end;
        }
    }
    // All input is valid; release the snapshot so a unique mesh need not be
    // cloned and use the existing renderer-revision and channel storage.
    drop(current);
    let mut result = Ok(());
    update(e, id, |m| {
        result = decode_stream(m, &attrs, stream, records, first, last - first)
    })?;
    result
}

fn data_bytes(vm: &mut Runtime, data: &Value, start: i32, count: i32, elem: i32) -> R<Vec<u8>> {
    let bytes = crate::native::bind::material::array_bytes(vm, data)?;
    let (start, len) = (start.max(0) as usize * elem.max(0) as usize, count.max(0) as usize * elem.max(0) as usize);
    bytes.get(start..start + len).map(<[u8]>::to_vec).ok_or_else(|| host("mesh data range exceeds the source array"))
}

fn native_bytes(vm: &mut Runtime, ptr: &Value, start: i32, count: i32, elem: i32) -> R<Vec<u8>> {
    let base = match ptr { Value::NativeInt(p) => *p as usize, v => v.as_i32()? as usize };
    let offset = start.max(0) as usize * elem.max(0) as usize;
    Ok(vm.read_native(base + offset, count.max(0) as usize * elem.max(0) as usize)?)
}

pub(super) fn indices_from(bytes: &[u8], elem: usize) -> Vec<u32> {
    if elem == 2 {
        bytes.chunks_exact(2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))).collect()
    } else {
        bytes.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
    }
}

fn set_vertex_data(e: &Engine, id: i32, stream: i32, bytes: &[u8], first: i32, count: i32) -> R<()> {
    let layout = layout(e, id)?;
    let mut result = Ok(());
    update(e, id, |m| result = decode_stream(m, &layout, stream, bytes, first.max(0) as usize, count.max(0) as usize))?;
    result
}

pub(super) fn set_index_data(e: &Engine, id: i32, values: Vec<u32>, first: i32) -> R<()> {
    let first = usize::try_from(first).map_err(|_|host("negative index buffer offset"))?;
    let end = first.checked_add(values.len()).ok_or_else(||host("index range overflow"))?;
    let ranges = {
        let mut gfx = e.gfx()?;
        let buffer = gfx.mesh_buffers.get_mut(&id).ok_or_else(||host("mesh has no allocated index buffer"))?;
        buffer.indices.get_mut(first..end).ok_or_else(||host("mesh index upload exceeds the buffer"))?.copy_from_slice(&values);
        buffer.descriptors.iter().map(|(&i,d)| (i as usize, d.index_start as usize)).collect::<Vec<_>>()
    };
    update(e,id,|m| {
        for (i,start) in ranges {
            let Some(sub)=m.submeshes.get_mut(i) else {continue};
            let a=first.max(start);
            let b=end.min(start + sub.indices.len());
            if a<b {sub.indices[a-start..b-start].copy_from_slice(&values[a-first..b-first]);}
        }
    })
}

/// A submesh's indices, optionally with its base vertex applied.
fn submesh_indices(e: &Engine, id: i32, submesh: i32, base: bool) -> R<Vec<u32>> {
    let m = mesh(e, id)?;
    let s = usize::try_from(submesh).ok().and_then(|i| m.submeshes.get(i)).ok_or_else(|| host(format!("submesh index {submesh} out of range")))?;
    Ok(s.indices.iter().map(|i| if base { i + s.base_vertex } else { *i }).collect())
}

fn fill_ints(vm: &mut Runtime, target: &Value, values: &[u32], u16_out: bool) -> R<()> {
    let element = vm.builtin(if u16_out { "System.UInt16" } else { "System.Int32" });
    let items: Vec<Value> = values.iter().map(|&v| Value::I32(if u16_out { (v & 0xffff) as i32 } else { v as i32 })).collect();
    match target {
        // 2018 `out T[]`: a new array.
        Value::ByRef(_) => {
            let array = Value::Object(vm.new_array(element, items)?);
            crate::native::math::put(vm, target, array)
        }
        // A caller array sized by the managed wrapper.
        Value::Object(array) => {
            let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(*array)? else {
                return Err(host("mesh index output is not an array"));
            };
            let n = items.len().min(elements.len());
            elements.write_range(0, &items[..n])?;
            Ok(())
        }
        _ => Err(host("mesh index output")),
    }
}

fn descriptor_value(e: &Engine, vm: &mut Runtime, d: Descriptor) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.Rendering.SubMeshDescriptor")?;
    let Value::Struct(mut s) = vm.default_value(&ty)? else { return Err(host("SubMeshDescriptor layout")) };
    let names: Vec<(crysirror_dotnet::clr::value::FieldHandle, String)> = s.fields.iter().map(|(f, _)| (f.clone(), vm.assembly(f.assembly).and_then(|a| a.field(f.token)).map(|d| d.name.clone()).unwrap_or_default())).collect();
    for (f, name) in names {
        let v = match name.as_str() {
            "<bounds>k__BackingField" | "bounds" => {
                super::bounds_value(e, vm, d.bounds.0, d.bounds.1)?
            }
            n if n.contains("topology") => Value::I32(d.topology),
            n if n.contains("indexStart") => Value::I32(d.index_start),
            n if n.contains("indexCount") => Value::I32(d.index_count),
            n if n.contains("baseVertex") => Value::I32(d.base_vertex),
            n if n.contains("firstVertex") => Value::I32(d.first_vertex),
            n if n.contains("vertexCount") => Value::I32(d.vertex_count),
            _ => continue,
        };
        s.fields.insert(f, v);
    }
    Ok(Value::Struct(s))
}

fn descriptor_from(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Descriptor> {
    let v = crate::native::math::deref(vm, v)?;
    let Value::Struct(s) = v else { return Err(host("SubMeshDescriptor argument")) };
    let mut d = Descriptor::default();
    for (f, value) in s.fields.iter() {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        if name == "<bounds>k__BackingField" || name == "bounds" {
            d.bounds = super::read_bounds(e, vm, value)?;
            continue;
        }
        let Value::I32(x) = value else { continue };
        match name.as_str() {
            n if n.contains("topology") => d.topology = *x,
            n if n.contains("indexStart") => d.index_start = *x,
            n if n.contains("indexCount") => d.index_count = *x,
            n if n.contains("baseVertex") => d.base_vertex = *x,
            n if n.contains("firstVertex") => d.first_vertex = *x,
            n if n.contains("vertexCount") => d.vertex_count = *x,
            _ => {}
        }
    }
    Ok(d)
}

pub(super) fn set_submesh_from_staged_indices(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    index: i32,
    value: &Value,
    flags: i32,
    modern: bool,
) -> R<()> {
    let mut d = descriptor_from(e, vm, value)?;
    let start = usize::try_from(d.index_start).map_err(|_| host("negative submesh index start"))?;
    let count = usize::try_from(d.index_count).map_err(|_| host("negative submesh index count"))?;
    let end = start.checked_add(count).ok_or_else(|| host("submesh index overflow"))?;
    let recalculate = flags & 8 == 0;
    publish_indices(e, id)?;
    let current = mesh(e, id)?;
    let index = usize::try_from(index).ok().filter(|i| *i < current.submeshes.len())
        .ok_or_else(|| host("submesh is out of range"))?;
    if modern
        && (current.script_access_disabled || !(0..=5).contains(&d.topology) || d.topology == 1
            || d.topology == 0 && count % 3 != 0 || d.base_vertex < 0)
    {
        return Err(host("inaccessible Mesh or malformed submesh descriptor"));
    }
    let indices = {
        let gfx = e.gfx()?;
        let b = gfx.mesh_buffers.get(&id).filter(|b| !modern || b.explicit_index)
            .ok_or_else(|| host("SetSubMesh requires SetIndexBufferParams"))?;
        b.indices.get(start..end).ok_or_else(|| host("submesh index range exceeds the index buffer"))?.to_vec()
    };
    if modern && indices.iter().any(|&n| (n as usize).checked_add(d.base_vertex as usize)
            .is_none_or(|vertex| vertex >= current.positions.len()))
    {
        return Err(host("published triangle index exceeds the vertex buffer"));
    }
    drop(current);
    update(e, id, |m| {
        if recalculate {
            d.recalculate(&m.positions, &indices);
        }
        if m.index_starts.len() != m.submeshes.len() {
            m.index_starts = (0..m.submeshes.len()).map(|i| m.index_start(i)).collect();
        }
        m.index_starts[index] = d.index_start as u32;
        m.submeshes[index] = SubMesh { topology: d.topology, indices, base_vertex: d.base_vertex as u32 };
    })?;
    e.gfx()?.mesh_buffers.entry(id).or_default().descriptors.insert(index as i32, d);
    Ok(())
}

/// Give a mesh whose indices came through the managed setters the explicit
/// index buffer submesh descriptors address: its submeshes back to back.
fn publish_indices(e: &Engine, id: i32) -> R<()> {
    if e.gfx()?.mesh_buffers.get(&id).is_some_and(|b| b.explicit_index) {
        return Ok(());
    }
    let m = mesh(e, id)?;
    let (mut indices, mut starts, mut descriptors) = (Vec::new(), Vec::new(), HashMap::new());
    for (i, sub) in m.submeshes.iter().enumerate() {
        let mut d = Descriptor {
            index_start: indices.len() as i32,
            index_count: sub.indices.len() as i32,
            topology: sub.topology,
            base_vertex: sub.base_vertex as i32,
            ..Descriptor::default()
        };
        d.recalculate(&m.positions, &sub.indices);
        starts.push(indices.len() as u32);
        descriptors.insert(i as i32, d);
        indices.extend_from_slice(&sub.indices);
    }
    drop(m);
    update(e, id, |m| m.index_starts = starts)?;
    let mut gfx = e.gfx()?;
    let b = gfx.mesh_buffers.entry(id).or_default();
    b.indices = indices;
    b.descriptors = descriptors;
    b.explicit_index = true;
    Ok(())
}

/// Replace the whole descriptor table after validating *all* slices of
/// the existing explicit index buffer. A malformed second entry does not
/// publish the otherwise valid first entry or erase the earlier table.
pub(super) fn replace_staged_submeshes(
    e: &Engine,
    id: i32,
    incoming: &[[u8; 48]],
) -> R<()> {
    publish_indices(e, id)?;
    let m = mesh(e, id)?;
    if m.script_access_disabled || incoming.len() > 65_536 {
        return Err(host("invalid or inaccessible Mesh submesh table"));
    }
    let (ranges, descs, parts) = {
        let gfx = e.gfx()?;
        let b = gfx.mesh_buffers.get(&id).filter(|b| b.explicit_index)
            .ok_or_else(|| host("Mesh bulk submeshes require a live staged index buffer"))?;
        let mut intervals = Vec::with_capacity(incoming.len());
        let mut assigned = 0usize;
        let mut starts = Vec::with_capacity(incoming.len());
        let mut descs = HashMap::with_capacity(incoming.len());
        let mut parts = Vec::with_capacity(incoming.len());
        for (i, record) in incoming.iter().enumerate() {
            let field = |p: usize| i32::from_le_bytes(record[p..p+4].try_into().expect("descriptor field width"));
            let mut desc = Descriptor {
                topology: field(24),
                index_start: field(28),
                index_count: field(32),
                base_vertex: field(36),
                ..Descriptor::default()
            };
            let start = usize::try_from(desc.index_start).map_err(|_| host("negative submesh start"))?;
            let count = usize::try_from(desc.index_count).map_err(|_| host("negative submesh count"))?;
            let end = start.checked_add(count).ok_or_else(|| host("submesh index extent overflow"))?;
            if !(0..=5).contains(&desc.topology) || desc.topology == 1 || desc.base_vertex < 0
                || desc.topology == 0 && count % 3 != 0 {
                return Err(host("malformed submesh descriptor"));
            }
            let indices = b.indices.get(start..end).ok_or_else(|| host("submesh index extent exceeds stage"))?;
            if indices.iter().any(|&n| (n as usize).checked_add(desc.base_vertex as usize)
                .is_none_or(|index| index >= m.positions.len())) {
                return Err(host("submesh index exceeds the vertex buffer"));
            }
            assigned = assigned.checked_add(count).filter(|n| *n <= b.indices.len())
                .ok_or_else(|| host("bulk submesh assignment exceeds index capacity"))?;
            if count > 0 {
                intervals.push((start, end));
            }
            if intervals.len() > b.indices.len() / 3 {
                return Err(host("too many staged triangle ranges"));
            }
            starts.push(desc.index_start as u32);
            desc.recalculate(&m.positions, indices);
            descs.insert(i as i32, desc);
            parts.push(SubMesh { topology: desc.topology, indices: indices.to_vec(), base_vertex: desc.base_vertex as u32 });
        }
        intervals.sort_unstable();
        if intervals.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(host("overlapping bulk submesh ranges"));
        }
        (starts, descs, parts)
    };
    drop(m);
    update(e, id, |m| {
        m.index_starts = ranges;
        m.submeshes = parts;
    })?;
    e.gfx()?.mesh_buffers.get_mut(&id).ok_or_else(|| host("retired staged index buffer"))?.descriptors = descs;
    Ok(())
}

pub(super) fn read_submesh_descriptor(e: &Engine, vm: &mut Runtime, id: i32, index: i32) -> R<Value> {
    let m = mesh(e, id)?;
    if index < 0 || index as usize >= m.submeshes.len() {
        return Err(host(format!("submesh index {index} out of range")));
    }
    let stored = e.gfx()?.mesh_buffers.get(&id).and_then(|b| b.descriptors.get(&index).copied());
    let d = stored.unwrap_or_else(|| derived(&m, index as usize));
    descriptor_value(e, vm, d)
}

fn index_arg(v: &Value) -> R<usize> {
    usize::try_from(v.as_i32()?).ok().filter(|n| *n <= 1 << 24).ok_or_else(|| host("submesh range"))
}

fn managed_layout(e: &Engine, vm: &mut Runtime, array: &Value) -> R<Vec<Attr>> {
    let items = if array.is_null() { Vec::new() } else { vm.array_values(array)? };
    let mut attrs = Vec::with_capacity(items.len());
    for item in &items {
        let f = e.layouts.read(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", item)?;
        attrs.push(Attr { attr: f[0] as i32, format: f[1] as i32, dim: f[2] as i32, stream: f[3] as i32 });
    }
    Ok(attrs)
}

/// The descriptor of a submesh which no script described.
fn derived(m: &MeshData, index: usize) -> Descriptor {
    let s = &m.submeshes[index];
    let mut d = Descriptor {
        index_start: m.index_start(index) as i32,
        index_count: s.indices.len() as i32,
        topology: s.topology,
        base_vertex: s.base_vertex as i32,
        ..Descriptor::default()
    };
    d.recalculate(&m.positions, &s.indices);
    d
}

/// Replace one channel {attribute, format, dimension} from packed values.
pub(super) fn write_channel(e: &Engine, id: i32, [attr, format, dim]: [i32; 3], bytes: &[u8], start: usize, count: usize) -> R<()> {
    let elem = format_size(format)? * usize::try_from(dim).map_err(|_| host("mesh channel dimension"))?;
    let bytes = bytes.get(start * elem..(start + count) * elem).ok_or_else(|| host("mesh channel range"))?;
    let layout = [Attr { attr, format, dim, stream: 0 }];
    let mut result = Ok(());
    update(e, id, |m| {
        if attr == 0 {
            m.positions.resize(count, Vec3::ZERO);
        }
        result = decode_stream(m, &layout, 0, bytes, 0, count);
    })?;
    result
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    staged::install(vm, e);
    device::install(vm, e);
    weights::install(vm, e);
    blend::install(vm, e);
    managed_views::install(vm,e);
    const M: &str = "UnityEngine.Mesh";
    fn me(e: &Engine, a: &[Value]) -> R<i32> { e.world()?.id(&a[0]) }
    on(vm, e, M, &["FromInstanceID"], 1, true, |e, _, a| {
        let id = a[0].as_i32()?;
        let w = e.world()?;
        Ok(Some(w.wrapper_opt(w.objects.get(&id).filter(|o| o.class == 43).map(|_| id))))
    });
    on(vm, e, M, &["MarkModified"], 0, false, |e, _, a| { let id = me(e, a)?; update(e, id, |_| {})?; Ok(None) });
    on(vm, e, M, &["OptimizeImpl", "OptimizeIndexBuffersImpl", "OptimizeReorderVertexBufferImpl"], 0, false, |_, _, _| Ok(None));
    for (name, old, arity) in [
        ("GetNativeIndexBufferPtr","INTERNAL_CALL_GetNativeIndexBufferPtr",0),
        ("GetNativeVertexBufferPtr","INTERNAL_CALL_GetNativeVertexBufferPtr",1),
    ] {
        let read=move |e:&Engine,vm:&mut Runtime,a:&[Value]| {
            let id=me(e,a)?;
            let stream=if arity==1 { Some(a[1].as_i32()?) } else { None };
            plugin_view(e,vm,id,stream)
        };
        on(vm,e,M,&[name],arity,false,move |e,vm,a| read(e,vm,a).map(Some));
        on(vm,e,M,&[old],arity+2,true,move |e,vm,a| {
            let value=read(e,vm,a)?;
            crate::native::math::put(vm,&a[arity+1],value)?;
            Ok(None)
        });
    }

    // ---- Layout ----
    on(vm, e, M, &["SetVertexBufferParams", "SetVertexBufferParamsFromArray"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let count = a[1].as_i32()?.max(0) as usize;
        let attrs = managed_layout(e, vm, &a[2])?;
        for a in &attrs {
            format_size(a.format)?;
            if !(1..=4).contains(&a.dim) {
                return Err(host(format!("vertex attribute dimension {} out of range", a.dim)));
            }
        }
        set_layout(e, id, count, attrs)?;
        Ok(None)
    });
    let descriptors = |e: &Engine, vm: &mut Runtime, id: i32| -> R<Vec<Value>> {
        layout(e, id)?.iter().map(|a| e.layouts.make(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", &[a.attr as f32, a.format as f32, a.dim as f32, a.stream as f32])).collect()
    };
    on(vm, e, M, &["GetVertexAttributesAlloc"], 0, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let ty = e.managed_type(vm, "UnityEngine.Rendering.VertexAttributeDescriptor")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, M, &["GetVertexAttributesArray"], 1, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let n = values.len() as i32;
        if let Value::Object(array) = &a[1] {
            let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } = vm.heap.get_mut(*array)? else { return Err(host("descriptor array")) };
            let k = values.len().min(elements.len());
            elements.write_range(0, &values[..k])?;
        }
        Ok(Some(Value::I32(n)))
    });
    on(vm, e, M, &["GetVertexAttributesList"], 1, false, move |e, vm, a| {
        let id = me(e, a)?;
        let values = descriptors(e, vm, id)?;
        let n = values.len() as i32;
        if let Value::Object(l) = &a[1] {
            vm.list_assign(*l, values)?;
        }
        Ok(Some(Value::I32(n)))
    });
    on(vm, e, M, &["GetVertexAttribute_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let l = layout(e, id)?;
        let at = l.get(a[1].as_i32()? as usize).ok_or_else(|| host("vertex attribute index out of range"))?;
        let v = e.layouts.make(vm, "UnityEngine.Rendering.VertexAttributeDescriptor", &[at.attr as f32, at.format as f32, at.dim as f32, at.stream as f32])?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, M, &["GetVertexAttributeDimension"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        Ok(Some(Value::I32(layout(e, id)?.iter().find(|x| x.attr == want).map_or(0, |x| x.dim))))
    });
    on(vm, e, M, &["GetVertexAttributeStream"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        Ok(Some(Value::I32(layout(e, id)?.iter().find(|x| x.attr == want).map_or(-1, |x| x.stream))))
    });
    // Attributes of one stream are packed in declaration order.
    on(vm, e, M, &["GetVertexAttributeOffset"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        let all = layout(e, id)?;
        let Some(at) = all.iter().position(|x| x.attr == want) else { return Ok(Some(Value::I32(-1))) };
        let offset = stream_size(&all[..at], all[at].stream)?;
        Ok(Some(Value::I32(offset)))
    });
    on(vm, e, M, &["GetVertexBufferStride"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        Ok(Some(Value::I32(stream_size(&layout(e, id)?, a[1].as_i32()?)?)))
    });
    on(vm, e, M, &["GetTotalIndexCount"], 0, false, |e, _, a| {
        let id = me(e, a)?;
        let count: usize = mesh(e, id)?.submeshes.iter().map(|s| s.indices.len()).sum();
        Ok(Some(Value::I32(i32::try_from(count).map_err(|_| host("mesh index count"))?)))
    });
    on(vm, e, M, &["GetVertexAttributeFormat"], 1, false, |e, _, a| {
        let id = me(e, a)?;
        let want = a[1].as_i32()?;
        Ok(Some(Value::I32(layout(e, id)?.iter().find(|x| x.attr == want).map_or(0, |x| x.format))))
    });

    // ---- Raw vertex and index data ----
    on(vm, e, M, &["InternalSetVertexBufferDataFromArray"], 7, false, |e, vm, a| {
        let id = me(e, a)?;
        let bytes = data_bytes(vm, &a[2], a[3].as_i32()?, a[5].as_i32()?, a[6].as_i32()?)?;
        set_vertex_data(e, id, a[1].as_i32()?, &bytes, a[4].as_i32()?, a[5].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, M, &["InternalSetVertexBufferData"], 7, false, |e, vm, a| {
        let id = me(e, a)?;
        let bytes = native_bytes(vm, &a[2], a[3].as_i32()?, a[5].as_i32()?, a[6].as_i32()?)?;
        set_vertex_data(e, id, a[1].as_i32()?, &bytes, a[4].as_i32()?, a[5].as_i32()?)?;
        Ok(None)
    });
    // IndexFormat: UInt16 0, UInt32 1.
    on(vm, e, M, &["SetIndexBufferParams"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let count = usize::try_from(a[1].as_i32()?).map_err(|_|host("negative mesh index count"))?;
        let format = a[2].as_i32()?;
        allocate_index_buffer(e, vm, id, count, format, false)?;
        Ok(None)
    });
    on(vm, e, M, &["InternalSetIndexBufferDataFromArray"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let elem = a[5].as_i32()?;
        let bytes = data_bytes(vm, &a[1], a[2].as_i32()?, a[4].as_i32()?, elem)?;
        set_index_data(e, id, indices_from(&bytes, elem as usize), a[3].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, M, &["InternalSetIndexBufferData"], 6, false, |e, vm, a| {
        let id = me(e, a)?;
        let elem = a[5].as_i32()?;
        let bytes = native_bytes(vm, &a[1], a[2].as_i32()?, a[4].as_i32()?, elem)?;
        set_index_data(e, id, indices_from(&bytes, elem as usize), a[3].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, M, &["SetVertexBufferParamsFromPtr"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let (count, n) = (a[1].as_i32()?.max(0) as usize, a[3].as_i32()?.clamp(0, 14) as usize);
        let bytes = if n == 0 { Vec::new() } else { vm.read_native(a[2].as_native_int()? as usize, n * 16)? };
        let word = |b: &[u8], i: usize| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let attrs: Vec<Attr> = bytes
            .chunks_exact(16)
            .map(|b| Attr { attr: word(b, 0), format: word(b, 1), dim: word(b, 2), stream: word(b, 3) })
            .collect();
        for a in &attrs {
            format_size(a.format)?;
            if !(1..=4).contains(&a.dim) {
                return Err(host(format!("vertex attribute dimension {} out of range", a.dim)));
            }
        }
        set_layout(e, id, count, attrs)?;
        Ok(None)
    });
    // `SetSubMeshes`: the listed descriptors replace every submesh.
    for native in [false, true] {
        let name = if native { "SetAllSubMeshesAtOnceFromNativeArray" } else { "SetAllSubMeshesAtOnceFromArray" };
        on(vm, e, M, &[name], 4, false, move |e, vm, a| {
            let id = me(e, a)?;
            let (start, count) = (index_arg(&a[2])?, index_arg(&a[3])?);
            let values: Vec<Value> = if native {
                let ty = e.managed_type(vm, "UnityEngine.Rendering.SubMeshDescriptor")?;
                let size = vm.unmanaged_size(&ty)?.ok_or_else(|| host("SubMeshDescriptor layout"))?;
                let base = a[1].as_native_int()? as usize;
                (start..start + count).map(|i| vm.native_typed_read(base + i * size, &ty)).collect::<R<_>>()?
            } else {
                let all = vm.array_values(&a[1])?;
                all.get(start..start + count).ok_or_else(|| host("submesh descriptor range"))?.to_vec()
            };
            publish_indices(e, id)?;
            update(e, id, |m| {
                m.submeshes = vec![super::SubMesh::default(); count];
                m.index_starts.clear();
            })?;
            for (i, v) in values.iter().enumerate() {
                set_submesh_from_staged_indices(e, vm, id, i as i32, v, a[4].as_i32()?, false)?;
            }
            Ok(None)
        });
    }
    // The metric is measured when asked for (`GetUVDistributionMetric`).
    on(vm, e, M, &["RecalculateUVDistributionMetricImpl"], 2, false, |_, _, _| Ok(None));
    on(vm, e, M, &["RecalculateUVDistributionMetricsImpl"], 1, false, |_, _, _| Ok(None));
    // GraphicsBuffer.Target: Vertex 1, Index 2.
    crate::native::bind::props::table(vm, e, M, &[
        ("vertexBufferTarget", "crysirror.vertexBufferTarget", crate::native::bind::props::P::Int(1)),
        ("indexBufferTarget", "crysirror.indexBufferTarget", crate::native::bind::props::P::Int(2)),
    ]);
    // A submesh takes its indices from the index buffer range it names.
    on(vm, e, M, &["SetSubMesh_Injected"], 3, false, |e, vm, a| {
        let id = me(e, a)?;
        let index = a[1].as_i32()?;
        set_submesh_from_staged_indices(e, vm, id, index, &a[2], a[3].as_i32()?, false)?;
        Ok(None)
    });
    on(vm, e, M, &["GetSubMesh_Injected"], 2, false, |e, vm, a| {
        let id = me(e, a)?;
        let v = read_submesh_descriptor(e, vm, id, a[1].as_i32()?)?;
        crate::native::math::put(vm, &a[2], v)?;
        Ok(None)
    });
    for (names, u16_out) in [(&["GetIndicesNonAllocImpl", "GetTrianglesNonAllocImpl"][..], false), (&["GetIndicesNonAllocImpl16", "GetTrianglesNonAllocImpl16"], true)] {
        on(vm, e, M, names, 3, false, move |e, vm, a| {
            let id = me(e, a)?;
            let values = submesh_indices(e, id, a[2].as_i32()?, bool_arg(&a[3])?)?;
            fill_ints(vm, &a[1], &values, u16_out)?;
            Ok(None)
        });
    }

    // ---- NativeArray uploads ----
    for arity in [7, 8] {
    on(vm, e, M, &["SetNativeArrayForChannelImpl"], arity, false, |e, vm, a| {
        let id = me(e, a)?;
        let (attr, format, dim) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?);
        let elem = format_size(format)? as i32 * dim;
        let (start, count) = (a[6].as_i32()?, a[7].as_i32()?);
        let bytes = native_bytes(vm, &a[4], start, count, elem)?;
        write_channel(e, id, [attr, format, dim], &bytes, 0, count.max(0) as usize)?;
        Ok(None)
    });
    }
    on(vm, e, M, &["SetIndicesNativeArrayImpl"], 8, false, |e, vm, a| {
        let id = me(e, a)?;
        let (submesh, topology, u16_format) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()? == 0);
        let elem = if u16_format { 2 } else { 4 };
        let bytes = native_bytes(vm, &a[4], a[5].as_i32()?, a[6].as_i32()?, elem)?;
        let indices = indices_from(&bytes, elem as usize);
        let base = a[8].as_i32()?.max(0) as u32;
        let recalc = bool_arg(&a[7])?;
        let mut result = Ok(());
        update(e, id, |m| {
            match m.submeshes.get_mut(submesh as usize) {
                Some(s) => { *s = SubMesh { topology, indices, base_vertex: base }; m.index_starts.clear(); },
                None => result = Err(host(format!("submesh index {submesh} out of range"))),
            }
            if recalc {
                m.recalculate_bounds();
            }
        })?;
        result?;
        repack_existing(e,id)?;
        Ok(None)
    });
    // InternalSetBoneWeights: a byte count per vertex and BoneWeight1
    // records (float weight, int index); the four largest are kept.
    on(vm, e, M, &["InternalSetBoneWeights"], 4, false, |e, vm, a| {
        let id = me(e, a)?;
        let counts = native_bytes(vm, &a[1], 0, a[2].as_i32()?, 1)?;
        let weights = native_bytes(vm, &a[3], 0, a[4].as_i32()?, 8)?;
        let mut joints = Vec::with_capacity(counts.len());
        let mut w4 = Vec::with_capacity(counts.len());
        let mut at = 0usize;
        for &n in &counts {
            let mut list: Vec<(f32, u16)> = (0..n as usize)
                .filter_map(|k| weights.get((at + k) * 8..(at + k) * 8 + 8))
                .map(|b| (f32::from_le_bytes(b[..4].try_into().unwrap()), i32::from_le_bytes(b[4..].try_into().unwrap()) as u16))
                .collect();
            at += n as usize;
            list.sort_by(|x, y| y.0.total_cmp(&x.0));
            let mut j = [0u16; 4];
            let mut w = [0f32; 4];
            for (k, (weight, bone)) in list.into_iter().take(4).enumerate() {
                j[k] = bone;
                w[k] = weight;
            }
            joints.push(j);
            w4.push(w);
        }
        update(e, id, |m| {
            let skin: &mut MeshSkin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
            skin.joints = joints;
            skin.weight_layout = None;
            skin.packed_weights = Default::default();
            skin.weights = w4;
        })?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_stream_decodes_into_channels() {
        let mut m = MeshData { positions: vec![Vec3::ZERO; 2], ..Default::default() };
        let layout = [Attr { attr: 0, format: 0, dim: 3, stream: 0 }, Attr { attr: 3, format: 2, dim: 4, stream: 0 }, Attr { attr: 4, format: 1, dim: 2, stream: 0 }];
        let mut bytes = Vec::new();
        for v in 0..2 {
            for c in [1.0f32 + v as f32, 2.0, 3.0] {
                bytes.extend_from_slice(&c.to_le_bytes());
            }
            bytes.extend_from_slice(&[255, 0, 51, 255]);
            for c in [0.5f32, 0.25] {
                bytes.extend_from_slice(&half::f16::from_f32(c).to_le_bytes());
            }
        }
        decode_stream(&mut m, &layout, 0, &bytes, 0, 2).unwrap();
        assert_eq!(m.positions[1], Vec3::new(2.0, 2.0, 3.0));
        assert!((m.colors[0][2] - 0.2).abs() < 1e-6);
        assert_eq!(m.uv[0][1].truncate().truncate(), glam::Vec2::new(0.5, 0.25));
        assert!(decode_stream(&mut m, &layout, 0, &bytes, 1, 2).is_err());
    }
}
