// SPDX-License-Identifier: MPL-2.0
//! `Mesh.MeshData` and `Mesh.MeshDataArray` (2020.1 and later): vertex and
//! index storage which jobs read or fill away from any Mesh. Every stream is
//! guest memory, so the NativeArray views of the managed wrappers alias it.
//! Applying decodes the streams through the ordinary mesh channels.
use super::*;
use crysirror_dotnet::clr::Error;

#[path = "lod_data.rs"]
mod lod_data;
const DATA: &str = "UnityEngine.Mesh+MeshData";
const ARRAY: &str = "UnityEngine.Mesh+MeshDataArray";
/// `MeshUpdateFlags`.
const DONT_VALIDATE_INDICES: i32 = 1;
const DONT_RECALCULATE_BOUNDS: i32 = 8;
/// Vertex streams of a mesh.
const STREAMS: i32 = 4;

/// Guest memory; address 0 when empty.
#[derive(Clone, Copy, Debug, Default)]
struct Block {
    address: usize,
    len: usize,
}

impl Block {
    fn zeroed(vm: &mut Runtime, len: usize) -> R<Self> {
        if len == 0 {
            return Ok(Self::default());
        }
        let address = vm.allocate_domain_storage(len, 16)?;
        if let Err(err) = vm.fill_guest_memory(address, 0, len) {
            vm.release_domain_storage(address)?;
            return Err(err);
        }
        Ok(Self { address, len })
    }

    fn holding(vm: &mut Runtime, bytes: &[u8]) -> R<Self> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let address = vm.allocate_domain_storage(bytes.len(), 16)?;
        if let Err(err) = vm.write_native(address, bytes) {
            vm.release_domain_storage(address)?;
            return Err(err);
        }
        Ok(Self { address, len: bytes.len() })
    }

    fn bytes(self, vm: &mut Runtime) -> R<Vec<u8>> {
        if self.len == 0 { Ok(Vec::new()) } else { vm.read_native(self.address, self.len) }
    }

    fn release(self, vm: &mut Runtime) -> R<()> {
        if self.len == 0 { Ok(()) } else { vm.release_domain_storage(self.address) }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Staged {
    /// A snapshot of an existing mesh rejects every setter.
    read_only: bool,
    vertices: usize,
    layout: Vec<Attr>,
    streams: Vec<Block>,
    index_format: i32,
    indices: Block,
    submeshes: Vec<Descriptor>,
    lods: Option<Box<crate::native::gfx::MeshLods>>,
    lod_curve: [f32; 2],
}

fn managed(ty: &str, message: impl Into<String>) -> Error {
    Error::Managed { type_name: ty.into(), message: message.into(), stack_trace: vec![] }
}

fn index_width(format: i32) -> usize {
    if format == 0 { 2 } else { 4 }
}

/// Byte offset of `attrs[at]` in its stream.
fn offset(attrs: &[Attr], at: usize) -> R<usize> {
    stride(&attrs[..at], attrs[at].stream)
}

fn checked_layout(attrs: &[Attr]) -> R<()> {
    for (i, a) in attrs.iter().enumerate() {
        let size = format_size(a.format)?;
        if !(0..=13).contains(&a.attr) || !(1..=4).contains(&a.dim) || !(0..STREAMS).contains(&a.stream) {
            return Err(managed("System.ArgumentException", format!("invalid vertex attribute descriptor {a:?}")));
        }
        if (size * a.dim as usize) % 4 != 0 {
            return Err(managed("System.ArgumentException", format!("vertex attribute size is not a multiple of 4 bytes: {a:?}")));
        }
        if attrs[..i].iter().any(|b| b.attr == a.attr) {
            return Err(managed("System.ArgumentException", format!("vertex attribute {} is declared twice", a.attr)));
        }
    }
    Ok(())
}

/// `VertexAttributeDescriptor` records: attribute, format, dimension, stream.
fn native_layout(vm: &mut Runtime, at: &Value, count: &Value) -> R<Vec<Attr>> {
    let count = usize::try_from(count.as_i32()?).ok().filter(|n| *n <= 14).ok_or_else(|| host("vertex attribute count out of range"))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = vm.read_native(address(at)?, count * 16)?;
    Ok(bytes
        .chunks_exact(16)
        .map(|b| {
            let field = |k: usize| i32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
            Attr { attr: field(0), format: field(4), dim: field(8), stream: field(12) }
        })
        .collect())
}

fn address(v: &Value) -> R<usize> {
    Ok(match v {
        Value::NativeInt(p) => *p as usize,
        Value::I64(p) => *p as usize,
        v => v.as_i32()? as usize,
    })
}

fn staged<T>(e: &Engine, this: &Value, f: impl FnOnce(&Staged) -> R<T>) -> R<T> {
    let at = address(this)?;
    let gfx = e.gfx()?;
    f(gfx.staged_meshes.get(&at).ok_or_else(|| host("MeshData was disposed or never acquired"))?)
}

fn writable(e: &Engine, this: &Value) -> R<Staged> {
    staged(e, this, |s| {
        if s.read_only {
            return Err(managed("System.InvalidOperationException", "MeshData acquired from a Mesh is read-only"));
        }
        Ok(s.clone())
    })
}

fn store(e: &Engine, this: &Value, value: Staged) -> R<()> {
    e.gfx()?.staged_meshes.insert(address(this)?, value);
    Ok(())
}

/// Publish `value` and write its handle to entry `index` of the array.
fn publish(e: &Engine, vm: &mut Runtime, table: usize, index: usize, value: Staged) -> R<()> {
    let handle = Block::zeroed(vm, 16)?;
    vm.write_native(table + index * size_of::<usize>(), &handle.address.to_le_bytes())?;
    e.gfx()?.staged_meshes.insert(handle.address, value);
    Ok(())
}

fn handles(vm: &mut Runtime, table: &Value, count: &Value) -> R<Vec<usize>> {
    let count = usize::try_from(count.as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("MeshData count out of range"))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = vm.read_native(address(table)?, count * size_of::<usize>())?;
    Ok(bytes.chunks_exact(size_of::<usize>()).map(|b| usize::from_le_bytes(b.try_into().expect("pointer width"))).collect())
}

fn release(e: &Engine, vm: &mut Runtime, handle: usize) -> R<()> {
    let Some(s) = e.gfx()?.staged_meshes.remove(&handle) else {
        return Err(host("MeshData was already disposed"));
    };
    for block in s.streams.into_iter().chain([s.indices]) {
        block.release(vm)?;
    }
    vm.release_domain_storage(handle)
}

fn snapshot(e: &Engine, vm: &mut Runtime, id: i32) -> R<Staged> {
    let m = mesh(e, id)?;
    let attrs = layout(e, id)?;
    let image = vertex_image(e, id)?.bytes;
    let vertices = m.positions.len();
    let mut streams = Vec::new();
    let mut at = 0usize;
    for stream in 0..attrs.iter().map(|a| a.stream + 1).max().unwrap_or(0) {
        at = at.next_multiple_of(16);
        let len = stride(&attrs, stream)? * vertices;
        let bytes = image.get(at..at + len).ok_or_else(|| host("invalid mesh stream extent"))?;
        streams.push(Block::holding(vm, bytes)?);
        at += len;
    }
    let indices = Block::holding(vm, &plugin::index_image(e, id, &m)?)?;
    let stored = e.gfx()?.mesh_buffers.get(&id).map(|b| b.descriptors.clone()).unwrap_or_default();
    let submeshes = (0..m.submeshes.len()).map(|i| stored.get(&(i as i32)).copied().unwrap_or_else(|| derived(&m, i))).collect();
    Ok(Staged { read_only: true, vertices, layout: attrs, streams, index_format: m.index_format, indices, submeshes, lods: m.lods.clone(), lod_curve: m.lod_curve })
}

fn set_vertex_params(e: &Engine, vm: &mut Runtime, this: &Value, count: &Value, attrs: Vec<Attr>) -> R<()> {
    let mut s = writable(e, this)?;
    let count = usize::try_from(count.as_i32()?).map_err(|_| managed("System.ArgumentException", "negative vertex count"))?;
    checked_layout(&attrs)?;
    let mut streams = Vec::new();
    for stream in 0..attrs.iter().map(|a| a.stream + 1).max().unwrap_or(0) {
        let len = stride(&attrs, stream)?.checked_mul(count).ok_or_else(|| host("mesh vertex buffer size overflow"))?;
        streams.push(Block::zeroed(vm, len)?);
    }
    let old = std::mem::replace(&mut s.streams, streams);
    s.vertices = count;
    s.layout = attrs;
    store(e, this, s)?;
    for block in old {
        block.release(vm)?;
    }
    Ok(())
}

/// Attribute rows as floats, four lanes with the channel's default tail.
fn rows(vm: &mut Runtime, s: &Staged, attr: i32) -> R<Vec<[f32; 4]>> {
    let at = s.layout.iter().position(|a| a.attr == attr).ok_or_else(|| managed("System.InvalidOperationException", format!("MeshData has no vertex attribute {attr}")))?;
    let a = s.layout[at];
    let (width, start, size) = (stride(&s.layout, a.stream)?, offset(&s.layout, at)?, format_size(a.format)?);
    let bytes = s.streams[a.stream as usize].bytes(vm)?;
    let tail = if matches!(attr, 2 | 3) { 1.0 } else { 0.0 };
    Ok(bytes
        .chunks_exact(width)
        .map(|v| {
            let mut row = [0.0, 0.0, 0.0, tail];
            for (k, lane) in row.iter_mut().enumerate().take(a.dim as usize) {
                *lane = read_component(&v[start + k * size..], a.format);
            }
            row
        })
        .collect())
}

fn submesh_range(s: &Staged, d: &Descriptor, bytes: &[u8]) -> R<Vec<u32>> {
    let width = index_width(s.index_format);
    let range = usize::try_from(d.index_start).ok().zip(usize::try_from(d.index_count).ok()).and_then(|(at, n)| Some(at.checked_mul(width)?..at.checked_add(n)?.checked_mul(width)?));
    range
        .and_then(|r| bytes.get(r))
        .map(|b| indices_from(b, width))
        .ok_or_else(|| managed("System.ArgumentException", "submesh index range exceeds the index buffer"))
}

fn check_indices(d: &Descriptor, indices: &[u32], vertices: usize) -> R<()> {
    if indices.iter().any(|&i| !(0..vertices as i64).contains(&(i64::from(i) + i64::from(d.base_vertex)))) {
        return Err(managed("System.ArgumentException", "Mesh index buffer references vertices out of bounds"));
    }
    Ok(())
}

/// Decode everything first: a rejected MeshData leaves the mesh unchanged.
fn apply(e: &Engine, vm: &mut Runtime, id: i32, handle: usize, flags: i32) -> R<()> {
    let s = staged(e, &Value::NativeInt(handle as isize), |s| Ok(s.clone()))?;
    let index_bytes = s.indices.bytes(vm)?;
    let mut parts = Vec::with_capacity(s.submeshes.len());
    for d in &s.submeshes {
        let indices = submesh_range(&s, d, &index_bytes)?;
        if flags & DONT_VALIDATE_INDICES == 0 {
            check_indices(d, &indices, s.vertices)?;
        }
        let base_vertex = u32::try_from(d.base_vertex).map_err(|_| host("negative submesh base vertex"))?;
        parts.push(SubMesh { topology: d.topology, indices, base_vertex });
    }
    let mut channels = MeshData { positions: vec![Vec3::ZERO; s.vertices], ..MeshData::default() };
    for (stream, block) in s.streams.iter().enumerate() {
        if block.len > 0 {
            let bytes = block.bytes(vm)?;
            decode_stream(&mut channels, &s.layout, stream as i32, &bytes, 0, s.vertices)?;
        }
    }
    set_layout(e, id, s.vertices, s.layout.clone())?;
    update(e, id, |m| {
        m.index_format = s.index_format;
        m.lods = s.lods;
        m.lod_curve = s.lod_curve;
        m.index_starts = s.submeshes.iter().map(|d| d.index_start as u32).collect();
        m.submeshes = parts;
        m.legacy_strips.clear();
        m.positions = channels.positions;
        m.normals = channels.normals;
        m.tangents = channels.tangents;
        m.colors = channels.colors;
        m.uv = channels.uv;
        if let Some(from) = channels.skin {
            let skin = std::sync::Arc::make_mut(m.skin.get_or_insert_with(Default::default));
            skin.weight_layout = from.weight_layout;
            skin.packed_weights = from.packed_weights.clone();
            skin.weights = from.weights.clone();
            skin.joints = from.joints.clone();
        } else if let Some(skin) = &mut m.skin {
            let skin = std::sync::Arc::make_mut(skin);
            skin.weight_layout = None;
            skin.packed_weights = Default::default();
            skin.weights.clear();
            skin.joints.clear();
        }
    })?;
    let mut gfx = e.gfx()?;
    let b = gfx.mesh_buffers.entry(id).or_default();
    b.indices = indices_from(&index_bytes, index_width(s.index_format));
    b.explicit_index = true;
    b.descriptors = s.submeshes.iter().enumerate().map(|(i, d)| (i as i32, *d)).collect();
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    lod_data::install(vm, e);
    // ---- MeshDataArray ----
    // Snapshots are copies already.
    for (single, many, read_only) in [
        ("AcquireReadOnlyMeshData","AcquireReadOnlyMeshDatas",true),
        ("AcquireMeshDataCopy","AcquireMeshDatasCopy",false),
    ] {
    on(vm, e, ARRAY, &[single], 2, true, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut value = snapshot(e, vm, id)?;
        value.read_only = read_only;
        publish(e, vm, address(&a[1])?, 0, value)?;
        Ok(None)
    });
    on(vm, e, ARRAY, &[many], 3, true, move |e, vm, a| {
        let meshes = vm.array_values(&a[0])?;
        for (i, item) in meshes.iter().take(a[2].as_i32()?.max(0) as usize).enumerate() {
            let id = e.world()?.id(item)?;
            let mut value = snapshot(e, vm, id)?;
            value.read_only = read_only;
            publish(e, vm, address(&a[1])?, i, value)?;
        }
        Ok(None)
    });
    }
    on(vm, e, ARRAY, &["CreateNewMeshDatas"], 2, true, |e, vm, a| {
        for i in 0..a[1].as_i32()?.max(0) as usize {
            publish(e, vm, address(&a[0])?, i, Staged::default())?;
        }
        Ok(None)
    });
    on(vm, e, ARRAY, &["ReleaseMeshDatas"], 2, true, |e, vm, a| {
        for handle in handles(vm, &a[0], &a[1])? {
            release(e, vm, handle)?;
        }
        Ok(None)
    });
    on(vm, e, ARRAY, &["ApplyToMeshImpl"], 3, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        apply(e, vm, id, address(&a[1])?, a[2].as_i32()?)?;
        Ok(None)
    });
    on(vm, e, ARRAY, &["ApplyToMeshesImpl"], 4, true, |e, vm, a| {
        let meshes = vm.array_values(&a[0])?;
        for (item, handle) in meshes.iter().zip(handles(vm, &a[1], &a[2])?) {
            let id = e.world()?.id(item)?;
            apply(e, vm, id, handle, a[3].as_i32()?)?;
        }
        Ok(None)
    });

    // ---- Layout queries ----
    fn attribute(e: &Engine, a: &[Value], absent: i32, f: impl FnOnce(&[Attr], usize) -> R<i32>) -> R<Option<Value>> {
        let want = a[1].as_i32()?;
        staged(e, &a[0], |s| Ok(Some(Value::I32(match s.layout.iter().position(|x| x.attr == want) {
            Some(at) => f(&s.layout, at)?,
            None => absent,
        }))))
    }
    on(vm, e, DATA, &["HasVertexAttribute"], 2, true, |e, _, a| attribute(e, a, 0, |_, _| Ok(1)));
    on(vm, e, DATA, &["GetVertexAttributeDimension"], 2, true, |e, _, a| attribute(e, a, 0, |l, at| Ok(l[at].dim)));
    on(vm, e, DATA, &["GetVertexAttributeFormat"], 2, true, |e, _, a| attribute(e, a, 0, |l, at| Ok(l[at].format)));
    on(vm, e, DATA, &["GetVertexAttributeStream"], 2, true, |e, _, a| attribute(e, a, -1, |l, at| Ok(l[at].stream)));
    on(vm, e, DATA, &["GetVertexAttributeOffset"], 2, true, |e, _, a| attribute(e, a, -1, |l, at| Ok(offset(l, at)? as i32)));
    on(vm, e, DATA, &["GetVertexCount"], 1, true, |e, _, a| staged(e, &a[0], |s| Ok(Some(Value::I32(s.vertices as i32)))));
    on(vm, e, DATA, &["GetVertexBufferCount"], 1, true, |e, _, a| staged(e, &a[0], |s| Ok(Some(Value::I32(s.streams.len() as i32)))));
    on(vm, e, DATA, &["GetVertexBufferStride"], 2, true, |e, _, a| {
        let stream = a[1].as_i32()?;
        staged(e, &a[0], |s| Ok(Some(Value::I32(stride(&s.layout, stream)? as i32))))
    });
    on(vm, e, DATA, &["GetIndexFormat"], 1, true, |e, _, a| staged(e, &a[0], |s| Ok(Some(Value::I32(s.index_format)))));
    on(vm, e, DATA, &["GetSubMeshCount"], 1, true, |e, _, a| staged(e, &a[0], |s| Ok(Some(Value::I32(s.submeshes.len() as i32)))));

    // ---- Storage ----
    fn block(e: &Engine, a: &[Value], stream: bool) -> R<Block> {
        let stream = if stream { Some(a[1].as_i32()?) } else { None };
        staged(e, &a[0], |s| match stream {
            None => Ok(s.indices),
            Some(i) => usize::try_from(i).ok().and_then(|i| s.streams.get(i)).copied().ok_or_else(|| {
                managed("System.ArgumentOutOfRangeException", format!("vertex stream {i} is out of range"))
            }),
        })
    }
    for (pointer, size, arity) in [("GetVertexDataPtr", "GetVertexDataSize", 2), ("GetIndexDataPtr", "GetIndexDataSize", 1)] {
        on(vm, e, DATA, &[pointer], arity, true, move |e, _, a| Ok(Some(Value::NativeInt(block(e, a, arity == 2)?.address as isize))));
        on(vm, e, DATA, &[size], arity, true, move |e, _, a| Ok(Some(Value::I64(block(e, a, arity == 2)?.len as i64))));
    }
    on(vm, e, DATA, &["CopyAttributeIntoPtr"], 5, true, |e, vm, a| {
        let s = staged(e, &a[0], |s| Ok(s.clone()))?;
        let (format, dim) = (a[2].as_i32()?, a[3].as_i32()?);
        format_size(format)?;
        let dim = usize::try_from(dim).ok().filter(|n| (1..=4).contains(n)).ok_or_else(|| host("vertex attribute dimension out of range"))?;
        let mut bytes = Vec::new();
        for row in rows(vm, &s, a[1].as_i32()?)? {
            for lane in &row[..dim] {
                write_component(&mut bytes, format, *lane);
            }
        }
        if !bytes.is_empty() {
            vm.write_native(address(&a[4])?, &bytes)?;
        }
        Ok(None)
    });
    let submesh = |s: &Staged, i: i32| -> R<Descriptor> {
        usize::try_from(i).ok().and_then(|i| s.submeshes.get(i)).copied().ok_or_else(|| {
            managed("System.IndexOutOfRangeException", format!("submesh {i} is out of range (0-{})", s.submeshes.len()))
        })
    };
    let copy_indices = move |e: &Engine, vm: &mut Runtime, a: &[Value], level: i32| -> R<Option<Value>> {
        let s = staged(e, &a[0], |s| Ok(s.clone()))?;
        let d = lod_data::selected(&s, a[1].as_i32()?, level)?;
        let base = if bool_arg(&a[2])? { d.base_vertex as u32 } else { 0 };
        let width = match a[3].as_i32()? {
            2 => 2,
            4 => 4,
            n => return Err(host(format!("mesh index stride {n}"))),
        };
        let source = s.indices.bytes(vm)?;
        let mut bytes = Vec::with_capacity(d.index_count.max(0) as usize * width);
        for i in submesh_range(&s, &d, &source)? {
            bytes.extend_from_slice(&i.wrapping_add(base).to_le_bytes()[..width]);
        }
        if !bytes.is_empty() {
            vm.write_native(address(&a[4])?, &bytes)?;
        }
        Ok(None)
    };
    on(vm, e, DATA, &["CopyIndicesIntoPtr"], 5, true, move |e,vm,a|copy_indices(e,vm,a,-1));
    // From 6000.2 a LOD follows the submesh.
    on(vm, e, DATA, &["CopyIndicesIntoPtr"], 6, true, move |e, vm, a| {
        let mut args = a.to_vec();
        let level = args.remove(2).as_i32()?;
        copy_indices(e, vm, &args, level)
    });
    for arity in [2, 3] {
        on(vm, e, DATA, &["GetIndexCount"], arity, true, move |e, _, a| {
            let i = a[1].as_i32()?;
            let level = if a.len()==3 { a[2].as_i32()? } else { -1 };
            staged(e, &a[0], |s| Ok(Some(Value::I32(lod_data::selected(s, i, level)?.index_count))))
        });
    }
    on(vm, e, DATA, &["GetSubMesh_Injected"], 3, true, move |e, vm, a| {
        let i = a[1].as_i32()?;
        let d = staged(e, &a[0], |s| submesh(s, i))?;
        let value = descriptor_value(e, vm, d)?;
        crate::native::math::put(vm, &a[2], value)?;
        Ok(None)
    });

    // ---- Setters ----
    on(vm, e, DATA, &["SetVertexBufferParamsFromPtr"], 4, true, |e, vm, a| {
        let attrs = native_layout(vm, &a[2], &a[3])?;
        set_vertex_params(e, vm, &a[0], &a[1], attrs)?;
        Ok(None)
    });
    on(vm, e, DATA, &["SetVertexBufferParamsFromArray"], 3, true, |e, vm, a| {
        let attrs = managed_layout(e, vm, &a[2])?;
        set_vertex_params(e, vm, &a[0], &a[1], attrs)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Mesh", &["SetVertexBufferParamsFromPtr"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let count = usize::try_from(a[1].as_i32()?).map_err(|_| managed("System.ArgumentException", "negative vertex count"))?;
        let attrs = native_layout(vm, &a[2], &a[3])?;
        checked_layout(&attrs)?;
        set_layout(e, id, count, attrs)?;
        Ok(None)
    });
    on(vm, e, DATA, &["SetIndexBufferParamsImpl"], 3, true, |e, vm, a| {
        let mut s = writable(e, &a[0])?;
        let count = usize::try_from(a[1].as_i32()?).map_err(|_| managed("System.ArgumentException", "negative index count"))?;
        s.index_format = match a[2].as_i32()? {
            f @ (0 | 1) => f,
            f => return Err(host(format!("invalid IndexFormat {f}"))),
        };
        s.lods = None;
        let indices = Block::zeroed(vm, count * index_width(s.index_format))?;
        let old = std::mem::replace(&mut s.indices, indices);
        store(e, &a[0], s)?;
        old.release(vm)?;
        Ok(None)
    });
    on(vm, e, DATA, &["SetSubMeshCount"], 2, true, |e, _, a| {
        let mut s = writable(e, &a[0])?;
        let count = usize::try_from(a[1].as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| managed("System.ArgumentException", "submesh count out of range"))?;
        s.submeshes.resize(count, Descriptor::default());
        if let Some(table) = &mut s.lods { table.ranges.truncate(count); }
        store(e, &a[0], s)?;
        Ok(None)
    });
    on(vm, e, DATA, &["SetSubMeshImpl_Injected"], 4, true, move |e, vm, a| {
        let mut s = writable(e, &a[0])?;
        let (index, flags) = (a[1].as_i32()?, a[3].as_i32()?);
        submesh(&s, index)?;
        let mut d = descriptor_from(e, vm, &a[2])?;
        let bytes = s.indices.bytes(vm)?;
        let indices = submesh_range(&s, &d, &bytes)?;
        if flags & DONT_VALIDATE_INDICES == 0 {
            check_indices(&d, &indices, s.vertices)?;
        }
        if flags & DONT_RECALCULATE_BOUNDS == 0 && s.layout.iter().any(|x| x.attr == 0) {
            let positions: Vec<Vec3> = rows(vm, &s, 0)?.iter().map(|r| Vec3::new(r[0], r[1], r[2])).collect();
            d.recalculate(&positions, &indices);
        }
        s.submeshes[index as usize] = d;
        store(e, &a[0], s)?;
        Ok(None)
    });
}
