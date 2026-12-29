// SPDX-License-Identifier: MPL-2.0
//! UnityEngine.MeshSubsetCombineUtility supplies a complete transformed
//! vertex stream separately from the material-sorted submesh index list.
use super::*;
use crate::native::bind::{material, physics::member, props};
use glam::{Mat3, Mat4};
/// The class was `StaticBatchingUtility` itself before 2017.
const OWNERS: [&str; 2] = ["UnityEngine.StaticBatchingHelper", "UnityEngine.StaticBatchingUtility"];
fn channel<T: Copy>(
    dest: &mut Vec<T>,
    src: &[T],
    start: usize,
    count: usize,
    default: T,
    mut map: impl FnMut(T) -> T,
) -> R<()> {
    if src.is_empty() {
        if !dest.is_empty() {
            dest.resize(start + count, default)
        }
        return Ok(());
    }
    if src.len() != count {
        return Err(host("static batch channel length mismatch"));
    }
    dest.resize(start, default);
    dest.extend(src.iter().copied().map(&mut map));
    Ok(())
}
fn append(
    dst: &mut MeshData,
    src: &MeshData,
    extra: Option<&MeshData>,
    matrix: Mat4,
    atlas: [Option<Vec4>; 2],
) -> R<()> {
    let base = dst.positions.len();
    let n = src.positions.len();
    if base.saturating_add(n) > 16_777_216 || !matrix.is_finite() {
        return Err(host("invalid static batch geometry"));
    }
    let extra = extra.unwrap_or(src);
    let linear = Mat3::from_mat4(matrix);
    let normal = linear.inverse().transpose();
    let sign = linear.determinant().signum();
    macro_rules! stream {
        ($field:ident) => {
            if !extra.$field.is_empty() {
                &extra.$field
            } else {
                &src.$field
            }
        };
    }
    channel(
        &mut dst.positions,
        stream!(positions),
        base,
        n,
        Vec3::ZERO,
        |v| matrix.transform_point3(v),
    )?;
    channel(
        &mut dst.normals,
        stream!(normals),
        base,
        n,
        Vec3::ZERO,
        |v| (normal * v).normalize_or_zero(),
    )?;
    channel(
        &mut dst.tangents,
        stream!(tangents),
        base,
        n,
        Vec4::ZERO,
        |v| {
            (linear * v.truncate())
                .normalize_or_zero()
                .extend(sign * v.w)
        },
    )?;
    channel(&mut dst.colors, stream!(colors), base, n, [1.; 4], |c| c)?;
    for i in 0..8 {
        let transform = match i {
            1 => atlas[0],
            2 => atlas[1],
            _ => None,
        };
        let mut uv = if !extra.uv[i].is_empty() {
            &extra.uv[i]
        } else {
            &src.uv[i]
        };
        if uv.is_empty() && transform.is_some() {
            uv = if i == 2 && !src.uv[1].is_empty() {
                &src.uv[1]
            } else {
                &src.uv[0]
            };
        }
        channel(&mut dst.uv[i], uv, base, n, Vec4::ZERO, |mut v| {
            if let Some(t) = transform {
                v.x = v.x * t.x + t.z;
                v.y = v.y * t.y + t.w;
            }
            v
        })?;
    }
    Ok(())
}
fn offset(source: &SubMesh, base: i32, limit: usize, flip: bool) -> R<SubMesh> {
    let mut indices = source
        .indices
        .iter()
        .map(|&idx| {
            let i = i64::from(base) + i64::from(source.base_vertex) + i64::from(idx);
            if i < 0 || i >= limit as i64 {
                return Err(host("static batch index outside vertices"));
            }
            Ok(i as u32)
        })
        .collect::<R<Vec<_>>>()?;
    if flip {
        match source.topology {
            0 => {
                for tri in indices.chunks_exact_mut(3) {
                    tri.swap(1, 2)
                }
            }
            2 => {
                for quad in indices.chunks_exact_mut(4) {
                    quad.swap(1, 3)
                }
            }
            _ => {}
        }
    }
    Ok(SubMesh {
        indices,
        topology: source.topology,
        base_vertex: 0,
    })
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for owner in OWNERS {
        install_owner(vm, e, owner);
    }
}

fn install_owner(vm: &mut Runtime, e: &Shared, owner: &str) {
    on(
        vm,
        e,
        owner,
        &["InternalCombineVertices"],
        2,
        true,
        |e, vm, a| {
            let mut data = MeshData::default();
            for item in vm.array_values(&a[0])? {
                let src = mesh(e, source_mesh(e, vm, &item)?)?;
                let matrix = e.layouts.mat4(vm, &member(vm, &item, "transform")?)?;
                // Before 5.0 the caller always passes the renderer's
                // lightmap offset, the identity one when it has no lightmap.
                if let Ok(offset) = member(vm, &item, "lightmapTilingOffset") {
                    let offset = e.layouts.vec4(vm, &offset)?;
                    let atlas = (offset != Vec4::new(1., 1., 0., 0.)).then_some(offset);
                    append(&mut data, &src, None, matrix, [atlas, None])?;
                    continue;
                }
                let stream =
                    crate::native::bind::entity_ids::field(vm, &item, &["additionalVertexStreamsMeshInstanceID"])?;
                let extra = if stream != 0 {
                    Some(mesh(e, stream)?)
                } else {
                    None
                };
                let renderer = crate::native::bind::entity_ids::field(vm, &item, &["rendererInstanceID"])?;
                let mut atlas = [None; 2];
                for (i, (key, name)) in [
                    ("m_LightmapIndex", "lightmapScaleOffset"),
                    ("m_LightmapIndexDynamic", "realtimeLightmapScaleOffset"),
                ]
                .into_iter()
                .enumerate()
                {
                    if renderer != 0
                        && (0.0..65534.).contains(&props::get_num(e, renderer, key, 65535.)?)
                    {
                        atlas[i] = Some(e.layouts.vec4(vm, &member(vm, &item, name)?)?);
                    }
                }
                append(&mut data, &src, extra.as_deref(), matrix, atlas)?;
            }
            data.recalculate_bounds();
            data.index_format = i32::from(data.positions.len() > 65535);
            let name = crate::native::text(vm, &a[1])?;
            let ty = e.managed_type(vm, "UnityEngine.Mesh")?;
            let obj = vm.new_object(&ty)?;
            let id = material::new_asset(e, vm, obj, CLASS_MESH, &name, Default::default())?;
            e.gfx()?.store_mesh(id, data);
            Ok(Some(Value::Object(obj)))
        },
    );
    on(vm, e, owner, &["IsMeshBatchable"], 1, true, |e, _, a| {
        let id = e.world()?.try_id(&a[0]);
        Ok(crate::native::math::boolean(match id {
            Some(id) => !mesh(e, id)?.script_access_disabled,
            None => false,
        }))
    });
    on(vm, e, owner, &["InternalCombineIndices"], 2, true, |e, vm, a| {
        combine_indices(e, vm, &a[0], &a[1])
    });
    // Through 4.0 the mesh is passed by reference with a strip request,
    // which selects an index encoding for the same triangles.
    on(vm, e, owner, &["InternalCombineIndices"], 3, true, |e, vm, a| {
        let combined = crate::native::math::deref(vm, &a[2])?;
        combine_indices(e, vm, &a[0], &combined)
    });
}

/// The source mesh: an instance ID, or the object itself through 4.0.
fn source_mesh(e: &Engine, vm: &mut Runtime, item: &Value) -> R<i32> {
    match member(vm, item, "meshInstanceID") {
        Ok(id) => crate::native::bind::entity_ids::decode(vm, &id),
        Err(_) => {
            let object = member(vm, item, "mesh")?;
            e.world()?.id(&object)
        }
    }
}

fn combine_indices(e: &Engine, vm: &mut Runtime, items: &Value, combined: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(combined)?;
    let mut dst = mesh(e, id)?;
    let mut groups = Vec::new();
    for item in vm.array_values(items)? {
        let src = mesh(e, source_mesh(e, vm, &item)?)?;
        let sub = member(vm, &item, "subMeshIndex")?.as_i32()? as usize;
        let flip = match member(vm, &item, "reverseCullOrder") {
            Ok(flip) => crate::native::math::bool_arg(&flip)?,
            Err(_) => e.layouts.mat4(vm, &member(vm, &item, "transform")?)?.determinant() < 0.,
        };
        let base = member(vm, &item, "vertexOffset")?.as_i32()?;
        let source = src.submeshes.get(sub).ok_or_else(|| host("invalid static batch submesh"))?;
        groups.push(offset(source, base, dst.positions.len(), flip)?);
    }
    let data = std::sync::Arc::make_mut(&mut dst);
    data.submeshes = groups;
    data.index_starts.clear();
    e.gfx()?.store_mesh(id, dst);
    Ok(None)
}
#[test]
fn additional_stream_and_mirrored_indices() -> anyhow::Result<()> {
    let mut d = MeshData::default();
    let mut src = MeshData::default();
    src.positions = vec![Vec3::ZERO, Vec3::X, Vec3::Y];
    src.uv[0] = vec![Vec4::ONE; 3];
    let mut aux = MeshData::default();
    aux.colors = vec![[0.; 4]; 3];
    append(&mut d, &src, None, Mat4::IDENTITY, [None; 2])?;
    append(
        &mut d,
        &src,
        Some(&aux),
        Mat4::from_scale(Vec3::new(-2., 1., 1.)),
        [Some(Vec4::new(0.25, 0.5, 0.1, 0.2)), None],
    )?;
    assert_eq!(d.colors[0], [1.; 4]);
    assert_eq!(d.colors[5], [0.; 4]);
    assert_eq!(d.positions[4].x, -2.);
    assert_eq!(d.uv[1][4].x, 0.35);
    let s = SubMesh {
        indices: vec![0, 1, 2],
        ..Default::default()
    };
    assert_eq!(offset(&s, 3, 6, true)?.indices, [3, 5, 4]);
    assert!(offset(&s, 4, 6, false).is_err());
    Ok(())
}
