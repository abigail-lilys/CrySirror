// SPDX-License-Identifier: MPL-2.0
//! Runtime Mesh data (`new Mesh()`, `SetVertices`, `SetTriangles`, …) and
//! `NoAllocHelpers`, which exposes `List<T>` storage to engine calls.
mod buffers;
pub(crate) use buffers::release_stale_views;
pub(crate) use buffers::device::{draw_mesh, write_view};
mod managed_buffer;
mod modern_array;
mod modern_channel_readback;
pub(super) mod modern_descriptor_list;
mod modern_index_buffer;
mod modern_index_queries;
mod modern_indices;
mod modern_mono;
mod modern_native_geometry;
mod modern_skin_readback;
mod modern_skin_rig;
mod modern_submesh;
mod modern_submesh_buffer;
mod lod;
mod modern_triangle_readback;
mod modern_vertex_layout;
mod modern_vertex_upload;
mod upload;
pub(crate) use buffers::{VertexImage, vertex_image};
mod static_batch;
pub(crate) use buffers::{Buffers, Staged};
mod skin_channels;
mod legacy3;
mod public_api;
pub(super) mod modern_skin_list;
use super::on;
use crate::native::{
    Engine, R, Shared,
    gfx::{MeshData, SubMesh},
    host,
    math::bool_arg,
    world::{self, Kind},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::{ObjectData, PackedKind, PackedLayout, PackedScalar}};
use glam::{Vec3, Vec4};

pub(crate) const CLASS_MESH: i32 = 43;

impl Engine {
    pub(crate) fn gfx(&self) -> R<std::sync::MutexGuard<'_, crate::native::gfx::Gfx>> {
        self.gfx.try_lock().map_err(|_| host("reentrant Unity graphics lock"))
    }
    /// Whether `ShaderChannel` numbering is the 2017.4 one (color before UVs, tangent last).
    pub(crate) fn legacy_channels(&self) -> bool {
        self.unity_version.starts_with("2017") || self.unity_version.starts_with("5.")
    }
}

/// Mesh data for an instance (decoding a serialized mesh on first use).
pub(crate) fn mesh(e: &Engine, id: i32) -> R<std::sync::Arc<MeshData>> {
    if let Some(m) = e.gfx()?.meshes.get(&id) {
        return Ok(m.clone());
    }
    let (mut fields, source) = {
        let w = e.world()?;
        match &w.obj(id)?.kind {
            Kind::Asset(a) => (a.fields.clone(), a.source),
            _ => (None, None),
        }
    };
    if let Some(src) = source
        && let Some(raw) = e.files()?.historical_mesh_body(src).map_err(crate::native::anyhow_err)?
    {
        use crate::native::assets::HistoricalMeshBody;
        let geometry = match raw {
            HistoricalMeshBody::Format8(raw) => legacy3::decode(&raw).map_err(crate::native::anyhow_err)?,
            HistoricalMeshBody::Rigid(layout, raw) => {
                let mesh = crate::classes::Mesh::read_historical_rigid(&raw, layout).map_err(crate::native::anyhow_err)?;
                let mut geometry = from_mesh6(&mesh.geometry);
                geometry.bounds = (Vec3::from(mesh.center), Vec3::from(mesh.extent));
                geometry.script_access_disabled = !mesh.readable;
                geometry
            }
        };
        let mut gfx = e.gfx()?;
        gfx.store_mesh(id, geometry);
        return gfx.meshes.get(&id).cloned().ok_or_else(|| host("Unity historical mesh storage"));
    }
    if fields.is_none() && let Some(src) = source {
        fields = Some(e.files()?.decode(src).map_err(crate::native::anyhow_err)?);
    }
    let script_access_disabled = fields.as_ref().and_then(|f| f.bool("m_IsReadable")) == Some(false);
    let mut data = match fields {
        Some(f) => {
            let files = e.files()?;
            let resolve = |p: &str| -> Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>> {
                files.files.iter().find_map(|lf| lf.streams.get(crate::unity6::stream_node(p)).cloned())
            };
            match crate::unity6::mesh_for_version(&f, &resolve, &e.unity_version) {
                Ok((m, uv)) => {
                    let mut data = from_mesh6(&m);
                    data.uv = uv;
                    buffers::weights::restore(&mut data, &f)?;
                    data.index_format = f.int("m_IndexFormat").unwrap_or(0) as i32;
                    if modern_vertex_layout::modern_target(e) {
                        data.channel_source = modern_vertex_layout::serialized_layout(&f)
                            .map(crate::native::gfx::MeshChannelSource::Serialized)
                            .unwrap_or(crate::native::gfx::MeshChannelSource::UnverifiedSerialized);
                    }
                    if let Some(aabb) = f.fields("m_LocalAABB")
                        && let (Some(c),Some(x)) = (aabb.components("m_Center"),aabb.components("m_Extent"))
                        && c.len()==3 && x.len()==3 {
                        data.bounds=(Vec3::from_slice(&c),Vec3::from_slice(&x));
                    }
                    data
                },
                Err(err) => {
                    e.warn(format!("mesh {id}: {err:#}"));
                    let mut m = MeshData::default();
                    if modern_vertex_layout::modern_target(e) {
                        m.channel_source = crate::native::gfx::MeshChannelSource::UnverifiedSerialized;
                    }
                    m
                }
            }
        }
        None => MeshData::default(),
    };
    data.script_access_disabled = script_access_disabled;
    let mut g = e.gfx()?;
    g.store_mesh(id, data);
    g.meshes.get(&id).cloned().ok_or_else(|| host("mesh storage"))
}

pub(crate) fn from_mesh6(m: &crate::unity6::Mesh6) -> MeshData {
    let mut d = MeshData {
        skin: (!m.bind_poses.is_empty() || !m.weights.is_empty() || !m.blend_shapes.is_empty()).then(|| {
            std::sync::Arc::new(crate::native::gfx::MeshSkin {
                weight_layout: None,
                packed_weights: Default::default(),
                joints: m.joints.clone(), weights: m.weights.clone(),
                bind_poses: m.bind_poses.clone(), shapes: m.blend_shapes.clone(),
            })
        }),
        positions: m.positions.iter().map(|p| Vec3::from(*p)).collect(),
        normals: m.normals.iter().map(|p| Vec3::from(*p)).collect(),
        tangents: m.tangents.iter().map(|p| Vec4::from(*p)).collect(),
        colors: m.colors.iter().map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        ..MeshData::default()
    };
    for (k, set) in m.uv.iter().enumerate() {
        d.uv[k] = set.iter().map(|u| Vec4::new(u[0], u[1], 0.0, 0.0)).collect();
    }
    for s in &m.submeshes {
        let first = s.first_index as usize;
        let end = (first + s.index_count as usize).min(m.indices.len());
        d.index_starts.push(s.first_index);
        d.submeshes.push(SubMesh { topology: s.topology, indices: m.indices[first.min(end)..end].to_vec(), base_vertex: s.base_vertex });
    }
    d.recalculate_bounds();
    d
}

fn update(e: &Engine, id: i32, f: impl FnOnce(&mut MeshData)) -> R<()> {
    drop(mesh(e,id)?);
    let mut gfx=e.gfx()?;
    let revision=gfx.revision();
    let m=std::sync::Arc::make_mut(gfx.meshes.get_mut(&id).ok_or_else(||host("mesh storage"))?);
    f(m);
    if let Some(lods) = &mut m.lods {
        lods.ranges.truncate(m.submeshes.len());
    }
    m.channel_source.invalidate();
    m.revision=revision;
    Ok(())
}

/// Numeric components of each element of a managed array.
pub(crate) fn elements(e: &Engine, vm: &mut Runtime, array: &Value, count: Option<usize>) -> R<(String, Vec<Vec<f32>>)> {
    if array.is_null() {
        return Ok((String::new(), Vec::new()));
    }
    let (element_type, items) = match vm.heap.get(array.as_object()?)? {
        ObjectData::Array { element_type, elements, .. } => {
            // Packed all-float elements (Vector2/3/4, Color, float) read
            // straight from their bytes.
            if let Some(p) = elements.packed()
                && let Some(width) = float_width(p.layout())
            {
                let n = count.unwrap_or(p.len()).min(p.len());
                let out = p.bytes()[..n * width * 4]
                    .chunks_exact(width * 4)
                    .map(|row| row.chunks_exact(4).map(|f| f32::from_ne_bytes(f.try_into().unwrap())).collect())
                    .collect();
                let ty = element_type.clone();
                return Ok((vm.type_name(&ty)?, out));
            }
            (element_type.clone(), elements.to_vec())
        }
        _ => return Err(host("expected an array")),
    };

    let name = vm.type_name(&element_type)?;
    let n = count.unwrap_or(items.len()).min(items.len());
    let mut out = Vec::with_capacity(n);
    for v in &items[..n] {
        out.push(match v {
            Value::F32(f) => vec![*f],
            Value::F64(f) => vec![*f as f32],
            Value::I32(i) => vec![*i as f32],
            Value::Struct(_) => e.layouts.read(vm, &name, &v)?,
            _ => vec![0.0],
        });
    }
    Ok((name, out))
}

fn ints(vm: &Runtime, array: &Value, start: usize, count: usize) -> R<Vec<u32>> {
    let ObjectData::Array { elements, .. } = vm.heap.get(array.as_object()?)? else { return Err(host("expected an index array")) };
    let end = (start + count).min(elements.len());
    elements.range_to_vec(start.min(end), end - start.min(end))?.iter().map(|v| Ok(v.as_i32()? as u32)).collect()
}

/// Float count of a packed layout made only of `float` fields, if it is one.
pub(crate) fn float_width(layout: &PackedLayout) -> Option<usize> {
    match &layout.kind {
        PackedKind::Scalar(PackedScalar::F32) => Some(1),
        PackedKind::Fields(fields) => {
            let mut n = 0;
            for (_, offset, f) in fields {
                if *offset != n * 4 || !matches!(f.kind, PackedKind::Scalar(PackedScalar::F32)) {
                    return None;
                }
                n += 1;
            }
            (layout.size == n * 4).then_some(n)
        }
        _ => None,
    }
}

/// Channel number → (kind, uv set). Kinds: 0 position, 1 normal, 2 tangent, 3 color, 4 uv.
fn channel(e: &Engine, c: i32) -> (u8, usize) {
    if e.legacy_channels() {
        match c {
            0 => (0, 0),
            1 => (1, 0),
            2 => (3, 0),
            3..=6 => (4, (c - 3) as usize),
            _ => (2, 0),
        }
    } else {
        match c {
            0 => (0, 0),
            1 => (1, 0),
            2 => (2, 0),
            3 => (3, 0),
            _ => (4, ((c - 4).clamp(0, 7)) as usize),
        }
    }
}

// UI vertex uploads commonly provide a large Color32[] with an overlapping
// rgba field. Verify the byte fields before using its packed representation.
pub(crate) fn rgba_bytes<'a>(vm: &'a Runtime, values: &Value) -> R<Option<&'a [u8]>> {
    if values.is_null() { return Ok(None); }
    let ObjectData::Array { elements, element_type, .. } = vm.heap.get(values.as_object()?)? else {
        return Ok(None);
    };
    let Some(p) = elements.packed() else { return Ok(None) };
    let PackedKind::Fields(fields) = &p.layout().kind else { return Ok(None) };
    if p.layout().size != 4 || vm.type_name(element_type)? != "UnityEngine.Color32" {
        return Ok(None);
    }
    let mut mask = 0u8;
    for (field, offset, layout) in fields {
        let name = &vm.assembly(field.assembly)?.field(field.token)?.name;
        if matches!(layout.kind, PackedKind::Scalar(PackedScalar::U8))
            && ["r", "g", "b", "a"].get(*offset).copied() == Some(name.as_str())
        {
            mask |= 1 << offset;
        }
    }
    Ok((mask == 15).then(|| p.bytes()))
}

fn set_channel(e: &Engine, vm: &mut Runtime, id: i32, ch: i32, values: &Value, size: usize, start: usize) -> R<()> {
    let (kind, set) = channel(e, ch);
    if kind == 3 && let Some(bytes) = rgba_bytes(vm, values)? {
        let colors = bytes.chunks_exact(4).skip(start).take(size).map(|c| {
            [c[0], c[1], c[2], c[3]].map(|x| f32::from(x) * (1. / 255.))
        });
        return update(e, id, |m| upload::write(&mut m.colors, m.dynamic, colors));
    }
    let (ty, mut items) = elements(e, vm, values, Some(start + size))?;
    items.drain(..start.min(items.len()));
    let color32 = ty == "UnityEngine.Color32";
    update(e, id, |m| {
        let v4 = |c: &Vec<f32>| Vec4::new(c.first().copied().unwrap_or(0.0), c.get(1).copied().unwrap_or(0.0), c.get(2).copied().unwrap_or(0.0), c.get(3).copied().unwrap_or(if kind == 3 { 1.0 } else { 0.0 }));
        match kind {
            0 => upload::write(&mut m.positions, m.dynamic, items.iter().map(|c| v4(c).truncate())),
            1 => upload::write(&mut m.normals, m.dynamic, items.iter().map(|c| v4(c).truncate())),
            2 => upload::write(&mut m.tangents, m.dynamic, items.iter().map(v4)),
            3 => upload::write(&mut m.colors, m.dynamic, items.iter().map(|c| {
                let v = v4(c);
                let s = if color32 { 1.0 / 255.0 } else { 1.0 };
                [v.x * s, v.y * s, v.z * s, if c.len() > 3 { v.w * s } else { 1.0 }]
            })),
            _ => upload::write(&mut m.uv[set], m.dynamic, items.iter().map(v4)),
        }
    })
}

fn get_channel(e: &Engine, vm: &mut Runtime, id: i32, ch: i32, dim: usize, color: bool) -> R<(String, Vec<Vec<f32>>)> {
    let m = mesh(e, id)?;
    let (kind, set) = channel(e, ch);
    let rows: Vec<Vec<f32>> = match kind {
        0 => m.positions.iter().map(|p| p.to_array().to_vec()).collect(),
        1 => m.normals.iter().map(|p| p.to_array().to_vec()).collect(),
        2 => m.tangents.iter().map(|p| p.to_array().to_vec()).collect(),
        3 => m.colors.iter().map(|c| if color { c.iter().map(|x| (x * 255.0).round()).collect() } else { c.to_vec() }).collect(),
        _ => m.uv[set].iter().map(|p| p.to_array()[..dim].to_vec()).collect(),
    };
    let name = match (kind, dim, color) {
        (3, _, true) => "UnityEngine.Color32",
        (3, _, false) => "UnityEngine.Color",
        (_, 2, _) => "UnityEngine.Vector2",
        (_, 3, _) => "UnityEngine.Vector3",
        _ => "UnityEngine.Vector4",
    };
    let _ = vm;
    Ok((name.to_owned(), rows))
}

pub(crate) fn bounds_value(e: &Engine, vm: &mut Runtime, center: Vec3, extents: Vec3) -> R<Value> {
    let layout = e.layouts.get(vm, "UnityEngine.Bounds")?;
    let mut bounds = crysirror_dotnet::clr::value::StructValue::new(layout.ty);
    let values = [e.layouts.new_vec3(vm, center)?, e.layouts.new_vec3(vm, extents)?];
    for (field, value) in layout.fields.iter().zip(values) {
        bounds.fields.insert(field.clone(), value);
    }
    Ok(Value::Struct(Box::new(bounds)))
}

pub(super) fn read_bounds(e: &Engine, vm: &mut Runtime, value: &Value) -> R<(Vec3, Vec3)> {
    let Value::Struct(bounds) = crate::native::math::deref(vm, value)? else {
        return Err(host("expected mesh Bounds"));
    };
    let fields = e.layouts.get(vm, "UnityEngine.Bounds")?.fields;
    let vector = |vm: &mut Runtime, i: usize| {
        e.layouts.vec3(vm, bounds.fields.get(&fields[i]).ok_or_else(|| host("mesh Bounds field"))?)
    };
    Ok((vector(vm, 0)?, vector(vm, 1)?))
}

fn recalculate_surface(mesh: &mut MeshData, tangents: bool) {
    use crysirror_asset::pbr::{PbrVertex, generate_normals, generate_tangents};
    let mut vertices: Vec<_> = mesh.positions.iter().enumerate().map(|(i, position)| PbrVertex {
        position: position.to_array(),
        normal: mesh.normals.get(i).copied().unwrap_or_default().to_array(),
        uv: mesh.uv[0].get(i).map_or([0.; 2], |uv| [uv.x, uv.y]),
        ..PbrVertex::default()
    }).collect();
    let mut triangles = Vec::new();
    for sub in &mesh.submeshes {
        let mut add = |a: u32, b: u32, c: u32| {
            triangles.extend([a, b, c].map(|i| i.wrapping_add(sub.base_vertex)));
        };
        match sub.topology {
            0 => for tri in sub.indices.chunks_exact(3) { add(tri[0], tri[1], tri[2]); },
            2 => for quad in sub.indices.chunks_exact(4) {
                add(quad[0], quad[1], quad[2]);
                add(quad[2], quad[3], quad[0]);
            },
            _ => {}
        }
    }
    if tangents {
        generate_tangents(&mut vertices, &triangles);
        mesh.tangents = vertices.into_iter().map(|v| glam::Vec4::from_array(v.tangent)).collect();
    } else {
        generate_normals(&mut vertices, &triangles);
        mesh.normals = vertices.into_iter().map(|v| Vec3::from_array(v.normal)).collect();
    }
}

fn original(
    vm: &mut Runtime,
    e: &Shared,
    names: &[&str],
    arity: usize,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Clone + Send + Sync + 'static,
) {
    on(vm, e, "UnityEngine.Mesh", names, arity, false, f.clone());
    for name in names {
        modern_mono::bind(vm, e, name, arity, f.clone());
    }
}

pub(super) fn install_tracked_uploads(vm: &mut Runtime, e: &Shared) {
    modern_index_buffer::install_tracked(vm, e);
    modern_submesh_buffer::install_tracked(vm, e);
    modern_vertex_layout::install_tracked(vm, e);
    modern_vertex_upload::install_tracked(vm, e);
}

/// `CombineMeshes(CombineInstance[], mergeSubMeshes, useMatrices)`.
fn combine(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let merge = bool_arg(&a[2])?;
    let use_matrices = bool_arg(&a[3])?;
    let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
    let mut out = MeshData::default();
    let mut merged = SubMesh { topology: 0, indices: Vec::new(), base_vertex: 0 };
    for item in items {
        // Through 4.0 the struct holds the Mesh itself.
        let source = match super::physics::member(vm, &item, "m_MeshInstanceID") {
            Ok(id) => super::entity_ids::decode(vm, &id)?,
            Err(_) => {
                let held = super::physics::member(vm, &item, "m_Mesh")?;
                e.world()?.try_id(&held).unwrap_or(0)
            }
        };
        let sub = super::physics::member(vm, &item, "m_SubMeshIndex")?.as_i32()?.max(0) as usize;
        let matrix = if use_matrices { e.layouts.mat4(vm, &super::physics::member(vm, &item, "m_Transform")?)? } else { glam::Mat4::IDENTITY };
        if source == 0 {
            continue;
        }
        let src = mesh(e, source)?;
        let Some(s) = src.submeshes.get(sub) else { continue };
        let base = out.positions.len() as u32;
        let normal = glam::Mat3::from_mat4(matrix).inverse().transpose();
        let used: Vec<u32> = s.indices.iter().map(|&i| i + s.base_vertex).collect();
        let n = src.positions.len();
        out.positions.extend(src.positions.iter().map(|&p| matrix.transform_point3(p)));
        // A channel is kept only when every combined mesh has it.
        let fill = |dst: &mut Vec<Vec4>, srcv: &[Vec4], first: bool| if srcv.len() == n && (first || !dst.is_empty()) { dst.extend_from_slice(srcv) } else { dst.clear() };
        let first = base == 0;
        if src.normals.len() == n && (first || !out.normals.is_empty()) {
            out.normals.extend(src.normals.iter().map(|&v| (normal * v).normalize_or_zero()));
        } else {
            out.normals.clear();
        }
        if src.tangents.len() == n && (first || !out.tangents.is_empty()) {
            out.tangents.extend(src.tangents.iter().map(|t| (glam::Mat3::from_mat4(matrix) * t.truncate()).normalize_or_zero().extend(t.w)));
        } else {
            out.tangents.clear();
        }
        if src.colors.len() == n && (first || !out.colors.is_empty()) { out.colors.extend_from_slice(&src.colors) } else { out.colors.clear() }
        for k in 0..8 {
            fill(&mut out.uv[k], &src.uv[k], first);
        }
        let indices: Vec<u32> = used.iter().map(|&i| i + base).collect();
        if merge {
            merged.topology = s.topology;
            merged.indices.extend(indices);
        } else {
            out.submeshes.push(SubMesh { topology: s.topology, indices, base_vertex: 0 });
        }
    }
    if merge {
        out.submeshes.push(merged);
    }
    out.recalculate_bounds();
    e.gfx()?.store_mesh(id, out);
    Ok(None)
}

pub(super) use modern_triangle_readback::ArrayCapsule;

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> Option<ArrayCapsule> {
    legacy3::install(vm, e);
    static_batch::install(vm,e);
    skin_channels::install(vm, e);
    upload::install(vm, e);
    modern_array::install(vm, e);
    modern_channel_readback::install(vm, e);
    modern_indices::install(vm, e);
    modern_index_buffer::install(vm, e);
    let array_capsule = modern_triangle_readback::install(vm, e);
    modern_descriptor_list::install(vm, e, array_capsule.as_ref());
    if let Some(list) = modern_descriptor_list::vector_list(vm, e, array_capsule.as_ref()) {
        super::particles::custom::install_wrapped(vm, e, list);
    }
    modern_skin_readback::install(vm, e, array_capsule.as_ref());
    modern_index_queries::install(vm, e, array_capsule.as_ref());
    modern_native_geometry::install(vm, e);
    modern_skin_rig::install(vm, e);
    modern_vertex_layout::install(vm, e);
    modern_vertex_upload::install(vm, e);
    modern_submesh::install(vm, e);
    modern_submesh_buffer::install(vm, e);
    lod::install(vm, e, array_capsule.as_ref());
    const M: &str = "UnityEngine.Mesh";
    on(vm, e, M, &["Internal_Create"], 1, true, |e, vm, a| {
        let obj = a[0].as_object()?;
        if e.world()?.try_id(&a[0]).is_some() {
            return Ok(None);
        }
        let ty = vm.runtime_type(&a[0])?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let verified_procedural_lod = modern_submesh_buffer::original_constructor_has_base_lod(vm, e, &ty);
        w.insert(vm, id, obj, CLASS_MESH, ty, String::new(), Kind::Asset(world::Asset { source: None, fields: None }))?;
        drop(w);
        e.gfx()?.store_mesh(id, MeshData { verified_procedural_lod, ..Default::default() });
        Ok(None)
    });
    original(vm, e, &["ClearImpl", "Clear"], 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let keep = bool_arg(&a[1])?;
        if keep {
            buffers::retain_vertex_layout(e, id)?;
        }
        update(e, id, |m| {
            let subs = m.submeshes.len();
            let format = m.index_format;
            *m = MeshData {
                index_format: format,
                dynamic: m.dynamic,
                script_access_disabled: m.script_access_disabled,
                verified_procedural_lod: m.verified_procedural_lod,
                ..Default::default()
            };
            if keep {
                m.submeshes = vec![SubMesh::default(); subs];
            }
        })?;
        if keep {
            buffers::clear_indices(e, id)?;
        } else {
            e.gfx()?.mesh_buffers.remove(&id);
        }
        Ok(None)
    });
    // The eighth operand of 2020 is MeshUpdateFlags, hints which skip work.
    for arity in [5, 7, 8] {
        on(vm, e, M, &["SetArrayForChannelImpl"], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let ch = a[1].as_i32()?;
            let size = a[5].as_i32()?.max(0) as usize;
            let start = if arity >= 7 { a[6].as_i32()?.max(0) as usize } else { 0 };
            let count = if arity >= 7 { a[7].as_i32()?.max(0) as usize } else { size };
            // From 6000.5 the values arrive as the bytes of their array.
            if matches!(a[4], Value::Struct(_)) {
                let bytes = vm.span_image(&a[4])?;
                return buffers::write_channel(e, id, [ch, a[2].as_i32()?, a[3].as_i32()?], &bytes, start, count).map(|()| None);
            }
            set_channel(e, vm, id, ch, &a[4], count, start)?;
            Ok(None)
        });
    }
    fn has_kind(m: &MeshData, kind: u8, set: usize) -> bool {
        match kind {
            0 => !m.positions.is_empty(),
            1 => !m.normals.is_empty(),
            2 => !m.tangents.is_empty(),
            3 => !m.colors.is_empty(),
            _ => !m.uv[set].is_empty(),
        }
    }
    on(vm, e, M, &["HasChannel"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (kind, set) = channel(e, a[1].as_i32()?);
        Ok(Some(Value::I32(i32::from(has_kind(&*mesh(e, id)?, kind, set)))))
    });
    // VertexAttribute: Position, Normal, Tangent, Color, TexCoord0-7, BlendWeight, BlendIndices.
    original(vm, e, &["HasVertexAttribute"], 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = mesh(e, id)?;
        let present = match a[1].as_i32()? {
            n @ 0..=3 => has_kind(&m, n as u8, 0),
            n @ 4..=11 => has_kind(&m, 4, (n - 4) as usize),
            12 | 13 => m.skin.as_ref().is_some_and(|s| !s.weights.is_empty()),
            _ => false,
        };
        Ok(Some(Value::I32(i32::from(present))))
    });
    original(vm, e, &["PrintErrorCantAccessChannel"], 1, |e, vm, a| {
        let name = { let w = e.world()?; w.obj(w.id(&a[0])?)?.name.clone() };
        let _ = vm;
        e.warn(format!("Not allowed to access vertex attribute {} of mesh '{name}' (the mesh is not readable)", a[1].as_i32()?));
        Ok(None)
    });
    on(vm, e, M, &["CombineMeshesImpl"], 4, false, combine);
    on(vm, e, M, &["GetAllocArrayFromChannelImpl"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (ch, format, dim) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?.max(1) as usize);
        let (name, rows) = get_channel(e, vm, id, ch, dim, format == 2)?;
        let ty = e.layouts.get(vm, &name)?.ty;
        let mut values = Vec::with_capacity(rows.len());
        for r in rows {
            values.push(e.layouts.make(vm, &name, &r)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });
    on(vm, e, M, &["GetArrayFromChannelImpl"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (ch, format, dim) = (a[1].as_i32()?, a[2].as_i32()?, a[3].as_i32()?.max(1) as usize);
        let (name, rows) = get_channel(e, vm, id, ch, dim, format == 2)?;
        let mut values = Vec::with_capacity(rows.len());
        for r in rows {
            values.push(e.layouts.make(vm, &name, &r)?);
        }
        let ObjectData::Array { elements, .. } = vm.heap.get_mut(a[4].as_object()?)? else { return Err(host("channel array")) };
        let n = values.len().min(elements.len());
        elements.write_range(0, &values[..n])?;
        Ok(None)
    });
    // SetIndicesImpl: 2017.4 (submesh, topology, indices, size, bounds, base)
    // and 2019.4 (submesh, topology, format, indices, start, size, bounds, base).
    for arity in [6, 8] {
        on(vm, e, M, &["SetIndicesImpl"], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let sub = a[1].as_i32()?.max(0) as usize;
            let topology = a[2].as_i32()?;
            let (array, start, size, base) = if arity == 6 {
                (&a[3], 0, a[4].as_i32()?, a[6].as_i32()?)
            } else {
                (&a[4], a[5].as_i32()?.max(0) as usize, a[6].as_i32()?, a[8].as_i32()?)
            };
            let recalculate = bool_arg(&a[if arity == 6 {5} else {7}])?;
            let indices = if matches!(array, Value::Struct(_)) {
                let elem = if a[3].as_i32()? == 0 { 2 } else { 4 };
                let bytes = vm.span_image(array)?;
                let from = start * elem;
                let part = bytes.get(from..from + size.max(0) as usize * elem).ok_or_else(|| host("mesh index span range"))?;
                buffers::indices_from(part, elem)
            } else if array.is_null() { Vec::new() } else { ints(vm, array, start, size.max(0) as usize)? };
            update(e, id, |m| {
                if m.submeshes.len() <= sub {
                    m.submeshes.resize(sub + 1, SubMesh::default());
                }
                m.submeshes[sub] = SubMesh { topology, indices, base_vertex: base.max(0) as u32 };
                m.index_starts.clear();
                if recalculate { m.recalculate_bounds(); }
            })?;
            buffers::repack_existing(e,id)?;
            Ok(None)
        });
    }
    for name in ["GetIndicesImpl", "GetTrianglesImpl"] {
        on(vm, e, M, &[name], 2, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let sub = a[1].as_i32()?.max(0) as usize;
            let base = bool_arg(&a[2])?;
            let m = mesh(e, id)?;
            let s = m.submeshes.get(sub).cloned().unwrap_or_default();
            let values = s.indices.iter().map(|&i| Value::I32((i + if base { s.base_vertex } else { 0 }) as i32)).collect();
            let ty = vm.builtin("System.Int32");
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
    on(vm, e, M, &["GetIndexCountImpl", "GetTrianglesCountImpl"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = mesh(e, id)?;
        Ok(Some(Value::I32(m.submeshes.get(a[1].as_i32()?.max(0) as usize).map_or(0, |s| s.indices.len()) as i32)))
    });
    for (name,base) in [("GetIndexStartImpl",false),("GetBaseVertexImpl",true)] {
        on(vm,e,M,&[name],1,false,move |e,_,a| {
            let id=e.world()?.id(&a[0])?; let m=mesh(e,id)?;
            let i=usize::try_from(a[1].as_i32()?).map_err(|_|host("negative submesh index"))?;
            let sub=m.submeshes.get(i).ok_or_else(||host("submesh index out of range"))?;
            Ok(Some(Value::I32(if base {sub.base_vertex} else {m.index_start(i)} as i32)))
        });
    }
    on(vm, e, M, &["GetTopologyImpl"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(mesh(e, id)?.submeshes.get(a[1].as_i32()?.max(0) as usize).map_or(0, |s| s.topology))))
    });
    original(vm, e, &["get_vertexCount"], 0, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(mesh(e, id)?.positions.len() as i32)))
    });
    on(vm, e, M, &["get_subMeshCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(mesh(e, id)?.submeshes.len().max(1) as i32)))
    });
    on(vm, e, M, &["set_subMeshCount"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let n = a[1].as_i32()?.max(0) as usize;
        update(e, id, |m| {
            m.submeshes.resize(n, SubMesh::default());
            m.index_starts.truncate(n);
        })?;
        buffers::truncate_descriptors(e, id, n)?;
        Ok(None)
    });
    on(vm, e, M, &["RecalculateBoundsImpl", "RecalculateBounds"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, MeshData::recalculate_bounds)?;
        Ok(None)
    });
    original(vm, e, &["RecalculateBoundsImpl"], 1, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, MeshData::recalculate_bounds)?;
        Ok(None)
    });
    for (name, tangents) in [("RecalculateNormalsImpl", false), ("RecalculateTangentsImpl", true)] {
        for arity in [0, 1] {
            on(vm, e, M, &[name], arity, false, move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                update(e, id, |m| recalculate_surface(m, tangents))?;
                Ok(None)
            });
        }
    }
    for name in ["Optimize", "OptimizeIndexBuffers", "OptimizeReorderVertexBuffer"] {
        for arity in [0, 1] {
            on(vm, e, M, &[name], arity, false, |_, _, _| Ok(None));
        }
    }
    // Texture streaming's UV distribution metric: total triangle area over
    // total area in the UV channel (0 without UV area).
    on(vm, e, M, &["GetUVDistributionMetric"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let m = mesh(e, id)?;
        let channel = a[1].as_i32()?.clamp(0, 7) as usize;
        let uv = &m.uv[channel];
        let (mut area, mut uv_area) = (0f64, 0f64);
        for s in m.submeshes.iter().filter(|s| s.topology == 0) {
            for t in s.indices.chunks_exact(3) {
                let i = [t[0], t[1], t[2]].map(|i| (i + s.base_vertex) as usize);
                let (Some(p0), Some(p1), Some(p2)) = (m.positions.get(i[0]), m.positions.get(i[1]), m.positions.get(i[2])) else { continue };
                let (p0, p1, p2) = (Vec3::from(*p0), Vec3::from(*p1), Vec3::from(*p2));
                area += f64::from((p1 - p0).cross(p2 - p0).length() * 0.5);
                if let (Some(a), Some(b), Some(c)) = (uv.get(i[0]), uv.get(i[1]), uv.get(i[2])) {
                    let (a, b, c) = (a.truncate().truncate(), b.truncate().truncate(), c.truncate().truncate());
                    uv_area += f64::from((b - a).perp_dot(c - a).abs() * 0.5);
                }
            }
        }
        Ok(Some(Value::F32(if uv_area > 0. { (area / uv_area) as f32 } else { 0. })))
    });
    original(vm, e, &["get_bounds_Injected", "INTERNAL_get_bounds"], 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (c, x) = mesh(e, id)?.bounds;
        let value = bounds_value(e, vm, c, x)?;
        crate::native::math::put(vm, &a[1], value)?;
        Ok(None)
    });
    original(vm, e, &["set_bounds_Injected","INTERNAL_set_bounds"], 1,|e,vm,a|{
        let id=e.world()?.id(&a[0])?;
        let bounds = read_bounds(e, vm, &a[1])?;
        update(e, id, |m| m.bounds = bounds)?;
        Ok(None)
    });
    for (name, streams) in [("get_vertexBufferCount",true),("GetVertexAttributeCountImpl",false)] {
        original(vm, e, &[name], 0,move |e,_,a|{
            let id=e.world()?.id(&a[0])?;
            let layout=buffers::layout(e,id)?;
            let n=if streams {layout.iter().map(|a|a.stream+1).max().unwrap_or(0)} else {layout.len() as i32};
            Ok(Some(Value::I32(n)))
        });
    }
    original(vm, e, &["get_indexFormat"], 0,|e,_,a| {
        let id=e.world()?.id(&a[0])?; Ok(Some(Value::I32(mesh(e,id)?.index_format)))
    });
    original(vm, e, &["set_indexFormat"], 1,|e,_,a| {
        let id=e.world()?.id(&a[0])?;let format=a[1].as_i32()?;
        if !matches!(format,0|1){return Err(host("invalid mesh index format"));}
        if mesh(e,id)?.index_format != format {
            update(e,id,|m| {m.index_format=format; m.lods=None; m.submeshes=vec![SubMesh::default()]; m.index_starts.clear();})?;
            buffers::clear_indices(e,id)?;
        }
        Ok(None)
    });

    const NA: &str = "UnityEngine.NoAllocHelpers";
    on(vm, e, NA, &["ExtractArrayFromList"], 1, true, |_, vm, a| {
        if a[0].is_null() {
            return Ok(Some(Value::Null));
        }
        let (array, _) = vm.list_backing(a[0].as_object()?)?;
        Ok(Some(Value::Object(array)))
    });
    on(vm, e, NA, &["ResizeList", "Internal_ResizeList"], 2, true, |_, vm, a| {
        let n = a[1].as_i32()?.max(0) as usize;
        vm.list_resize(a[0].as_object()?, n)?;
        Ok(None)
    });
    let _: Option<TypeHandle> = None;
    buffers::install(vm, e);
    public_api::install(vm, e);
    array_capsule
}
