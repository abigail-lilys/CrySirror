// SPDX-License-Identifier: MPL-2.0
//! Mesh skin and blend-shape APIs shared by imported and runtime meshes.
use super::{mesh, on, update};
use crate::native::{
    Engine, R, Shared,
    gfx::{MeshData, MeshSkin},
    host,
    math::f32_arg,
    text,
};
use crate::unity6::{BlendDelta, BlendShape};
use crysirror_dotnet::clr::{Runtime, Value, value::ObjectData};
use std::sync::Arc;

const M: &str = "UnityEngine.Mesh";
const BONE_WEIGHT: &str = "UnityEngine.BoneWeight";
const MAT: &str = "UnityEngine.Matrix4x4";

fn skin_mut(m: &mut MeshData) -> &mut MeshSkin {
    Arc::make_mut(m.skin.get_or_insert_with(Arc::default))
}
/// Keep transform/animation queries from copying vertices, indices and UVs each tick.
pub(super) fn mesh_skin(e: &Engine, id: i32) -> R<(usize, Option<Arc<MeshSkin>>)> {
    if let Some(m) = e.gfx()?.meshes.get(&id) {
        return Ok((m.positions.len(), m.skin.clone()));
    }
    let m = mesh(e, id)?;
    Ok((m.positions.len(), m.skin.clone()))
}
fn shape(s: Option<&MeshSkin>, i: i32) -> R<&BlendShape> {
    s.and_then(|s| s.shapes.get(i as usize))
        .ok_or_else(|| host(format!("invalid blend shape index {i}")))
}
fn frame(s: &BlendShape, i: i32) -> R<&(f32, Vec<BlendDelta>)> {
    s.frames
        .get(i as usize)
        .ok_or_else(|| host(format!("invalid blend frame index {i}")))
}

fn read_delta(
    e: &Engine,
    vm: &mut Runtime,
    array: &Value,
    count: usize,
    required: bool,
) -> R<Vec<[f32; 3]>> {
    if array.is_null() && !required {
        return Ok(vec![]);
    }
    let rows = vm.array_values(array)?;
    if rows.len() != count {
        return Err(host("blend shape delta array does not match vertexCount"));
    }
    rows.iter()
        .map(|v| Ok(e.layouts.vec3(vm, v)?.to_array()))
        .collect()
}
fn write_array(vm: &mut Runtime, array: &Value, values: Vec<Value>) -> R<()> {
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(array.as_object()?)? else {
        return Err(host("mesh destination must be an array"));
    };
    if values.len() > elements.len() {
        return Err(host("mesh destination array is too small"));
    }
    elements.write_range(0, &values)?;

    Ok(())
}

fn add_frame(m: &mut MeshData, name: String, weight: f32, d: Vec<BlendDelta>) -> R<()> {
    if name.is_empty() || !weight.is_finite() {
        return Err(host("invalid blend shape name or frame weight"));
    }
    let shapes = &mut skin_mut(m).shapes;
    if let Some(i) = shapes.iter().position(|s| s.name == name) {
        // Frames may be appended only to the latest shape, in increasing weight order.
        if i + 1 != shapes.len() {
            return Err(host("can append only to the latest blend shape"));
        }
        let shape = shapes
            .get_mut(i)
            .filter(|s| s.frames.last().is_none_or(|f| f.0 < weight))
            .ok_or_else(|| host("blend shape frame weights must increase"))?;
        shape.frames.push((weight, d));
    } else {
        shapes.push(BlendShape {
            name,
            frames: vec![(weight, d)],
        });
    }
    Ok(())
}

pub(super) fn influence_count(skin: &MeshSkin) -> usize {
    if skin.packed_weights.is_empty() {
        skin.weights.iter().flatten().filter(|&&w| w > 0.).count()
    } else {
        skin.packed_weights.len().saturating_sub(skin.weights.len() + 1)
    }
}

/// Native `BoneWeight1` rows (weight f32, bone i32; heaviest first, zero
/// weights left out) and per-vertex counts of a mesh's skin, kept while
/// their mesh revision is unchanged. No gathering or hashing on a second read.
pub(super) fn skin_view(e: &Engine, vm: &mut Runtime, id: i32) -> R<(usize, usize)> {
    let m = mesh(e, id)?;
    let revision = m.revision;
    if let Some((r, weights, counts)) = e.gfx()?.skin_views.get(&id).copied()
        && revision == r
    {
        return Ok((weights, counts));
    }
    if let Some((_, weights, counts)) = e.gfx()?.skin_views.remove(&id) {
        vm.release_domain_storage(weights)?;
        vm.release_domain_storage(counts)?;
    }
    let Some(skin) = &m.skin else { return Ok((0, 0)) };
    if skin.weights.is_empty() { return Ok((0, 0)); }
    let mut rows = Vec::new();
    let mut counts = Vec::with_capacity(skin.weights.len());
    if !skin.packed_weights.is_empty() {
        let n = skin.weights.len();
        let table = &skin.packed_weights;
        if table.len() <= n || table[0] as usize != n + 1 || table[n] as usize != table.len() {
            return Err(host("stale packed skin weights"));
        }
        counts.extend(table[..=n].windows(2).map(|r| (r[1] - r[0]) as u8));
        for &v in &table[n+1..] {
            let w = (v >> 16) as f32 * (1.0 / 65535.);
            rows.extend_from_slice(&w.to_le_bytes());
            rows.extend_from_slice(&(v & 65535).to_le_bytes());
        }
    } else {
        for (w, j) in skin.weights.iter().zip(&skin.joints) {
            let mut pairs: Vec<(f32, u16)> = w.iter().copied().zip(j.iter().copied()).filter(|(w, _)| *w > 0.).collect();
            pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
            counts.push(pairs.len() as u8);
            for (w, b) in pairs {
                rows.extend_from_slice(&w.to_le_bytes());
                rows.extend_from_slice(&i32::from(b).to_le_bytes());
            }
        }
    }
    let weights = publish(vm, &rows)?;
    let per_vertex = match publish(vm, &counts) {
        Ok(p) => p,
        Err(err) => {
            vm.release_domain_storage(weights)?;
            return Err(err);
        }
    };
    e.gfx()?.skin_views.insert(id, (revision, weights, per_vertex));
    Ok((weights, per_vertex))
}

fn publish(vm: &mut Runtime, bytes: &[u8]) -> R<usize> {
    let address = vm.allocate_domain_storage(bytes.len().max(1), 16)?;
    if let Err(err) = vm.write_native(address, bytes) {
        vm.release_domain_storage(address)?;
        return Err(err);
    }
    Ok(address)
}

fn bind_pose_view(e: &Engine, vm: &mut Runtime, id: i32) -> R<usize> {
    let m = mesh(e, id)?;
    if let Some((r, address)) = e.gfx()?.bind_pose_views.get(&id).copied()
        && r == m.revision
    {
        return Ok(address);
    }
    if let Some((_, address)) = e.gfx()?.bind_pose_views.remove(&id) {
        vm.release_domain_storage(address)?;
    }
    let Some(skin) = &m.skin else { return Ok(0) };
    let bytes: Vec<u8> = skin.bind_poses.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    let address = publish(vm, &bytes)?;
    e.gfx()?.bind_pose_views.insert(id, (m.revision, address));
    Ok(address)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, M, &["GetBindposesArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::NativeInt(bind_pose_view(e, vm, id)? as isize)))
    });
    on(vm, e, M, &["GetAllBoneWeightsArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::NativeInt(skin_view(e, vm, id)?.0 as isize)))
    });
    on(vm, e, M, &["GetBonesPerVertexArray"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::NativeInt(skin_view(e, vm, id)?.1 as isize)))
    });
    for name in [
        "get_blendShapeCount",
        "GetBindposeCount",
        "GetBoneWeightCount",
        "HasBoneWeights",
        "GetAllBoneWeightsArraySize",
    ] {
        on(vm, e, M, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (_, skin) = mesh_skin(e, id)?;
            let n = skin.as_deref().map_or(0, |s| match name {
                "get_blendShapeCount" => s.shapes.len(),
                "GetBindposeCount" => s.bind_poses.len(),
                "GetBoneWeightCount" => s.weights.len(),
                "HasBoneWeights" => usize::from(!s.weights.is_empty()),
                _ => influence_count(s),
            });
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(vm, e, M, &["ClearBlendShapes"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        update(e, id, |m| {
            if let Some(s) = m.skin.as_mut() {
                Arc::make_mut(s).shapes.clear();
            }
        })?;
        Ok(None)
    });
    on(vm, e, M, &["GetBlendShapeIndex"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = text(vm, &a[1])?;
        let index = mesh_skin(e, id)?
            .1
            .as_deref()
            .and_then(|s| s.shapes.iter().position(|s| s.name == name));
        Ok(Some(Value::I32(index.map_or(-1, |i| i as i32))))
    });
    for (name, arity) in [
        ("GetBlendShapeName", 1),
        ("GetBlendShapeFrameCount", 1),
        ("GetBlendShapeFrameWeight", 2),
        ("GetBlendShapeFrameVertices", 5),
    ] {
        on(vm, e, M, &[name], arity, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (vertices, skin) = mesh_skin(e, id)?;
            let s = shape(skin.as_deref(), a[1].as_i32()?)?;
            match name {
                "GetBlendShapeName" => e.string(vm, &s.name),
                "GetBlendShapeFrameCount" => Ok(Some(Value::I32(s.frames.len() as i32))),
                "GetBlendShapeFrameWeight" => Ok(Some(Value::F32(frame(s, a[2].as_i32()?)?.0))),
                _ => {
                    let (_, d) = frame(s, a[2].as_i32()?)?;
                    for (ch, output) in a[3..6].iter().enumerate() {
                        if output.is_null() && ch != 0 {
                            continue;
                        }
                        let mut rows = vec![[0.; 3]; vertices];
                        for delta in d {
                            let row = rows
                                .get_mut(delta.index as usize)
                                .ok_or_else(|| host("blend delta vertex out of range"))?;
                            *row = match ch {
                                0 => delta.position,
                                1 => delta.normal,
                                _ => delta.tangent,
                            };
                        }
                        let values = rows
                            .into_iter()
                            .map(|r| e.layouts.new_vec3(vm, r.into()))
                            .collect::<R<_>>()?;
                        write_array(vm, output, values)?;
                    }
                    Ok(None)
                }
            }
        });
    }
    on(vm, e, M, &["AddBlendShapeFrame"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut m = std::sync::Arc::unwrap_or_clone(mesh(e, id)?);
        let n = m.positions.len();
        let name = text(vm, &a[1])?;
        let weight = f32_arg(&a[2])?;
        let pos = read_delta(e, vm, &a[3], n, true)?;
        let norm = read_delta(e, vm, &a[4], n, false)?;
        let tan = read_delta(e, vm, &a[5], n, false)?;
        let mut sparse = Vec::new();
        for (i, position) in pos.into_iter().enumerate() {
            let normal = norm.get(i).copied().unwrap_or_default();
            let tangent = tan.get(i).copied().unwrap_or_default();
            if position != [0.; 3] || normal != [0.; 3] || tangent != [0.; 3] {
                sparse.push(BlendDelta {
                    index: i as u32,
                    position,
                    normal,
                    tangent,
                });
            }
        }
        add_frame(&mut m, name, weight, sparse)?;
        e.gfx()?.store_mesh(id, m);
        Ok(None)
    });
    for (names, ty) in [
        (&["get_bindposes", "GetBindposesNonAllocImpl"][..], MAT),
        (
            &[
                "get_boneWeights",
                "GetBoneWeightsImpl",
                "GetBoneWeightsNonAllocImpl",
            ][..],
            BONE_WEIGHT,
        ),
    ] {
        for &name in names {
            let nonalloc = name.contains("NonAlloc");
            on(
                vm,
                e,
                M,
                &[name],
                usize::from(nonalloc),
                false,
                move |e, vm, a| {
                    let id = e.world()?.id(&a[0])?;
                    let (_, skin) = mesh_skin(e, id)?;
                    let mut values = Vec::new();
                    if let Some(s) = skin.as_deref() {
                        if ty == MAT {
                            for mat in &s.bind_poses {
                                values.push(e.layouts.make(vm, ty, mat)?);
                            }
                        } else {
                            for (w, j) in s.weights.iter().zip(&s.joints) {
                                values.push(e.layouts.make(
                                    vm,
                                    ty,
                                    &[
                                        w[0],
                                        w[1],
                                        w[2],
                                        w[3],
                                        j[0] as f32,
                                        j[1] as f32,
                                        j[2] as f32,
                                        j[3] as f32,
                                    ],
                                )?);
                            }
                        }
                    }
                    if nonalloc {
                        write_array(vm, &a[1], values)?;
                        Ok(None)
                    } else {
                        let ty = e.layouts.get(vm, ty)?.ty;
                        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
                    }
                },
            );
        }
    }
    on(vm, e, M, &["set_bindposes"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let values = vm
            .array_values(&a[1])?
            .iter()
            .map(|v| Ok(e.layouts.mat4(vm, v)?.to_cols_array()))
            .collect::<R<_>>()?;
        update(e, id, |m| skin_mut(m).bind_poses = values)?;
        Ok(None)
    });
    on(
        vm,
        e,
        M,
        &["set_boneWeights", "SetBoneWeightsImpl"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut m = std::sync::Arc::unwrap_or_clone(mesh(e, id)?);
            let values = vm.array_values(&a[1])?;
            if !values.is_empty() && values.len() != m.positions.len() {
                return Err(host("bone weight array must match vertexCount"));
            }
            let mut weights = Vec::with_capacity(values.len());
            let mut joints = Vec::with_capacity(values.len());
            for v in &values {
                let row = e.layouts.read(vm, BONE_WEIGHT, v)?;
                let [a, b, c, d, i, j, k, l] = row[..] else {
                    return Err(host("unexpected BoneWeight layout"));
                };
                let w = [a, b, c, d];
                let mut indices = [0; 4];
                for (s, bone) in [i, j, k, l].into_iter().enumerate() {
                    if !(0. ..=f32::from(u16::MAX)).contains(&bone) {
                        return Err(host("bone index out of range"));
                    }
                    indices[s] = bone as u16;
                }
                weights.push(w);
                joints.push(indices);
            }
            let s = skin_mut(&mut m);
            s.joints = joints;
            s.weight_layout = None;
            s.packed_weights = Default::default();
            s.weights = weights;
            e.gfx()?.store_mesh(id, m);
            Ok(None)
        },
    );
}
