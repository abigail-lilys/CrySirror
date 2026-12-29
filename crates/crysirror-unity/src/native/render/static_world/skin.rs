// SPDX-License-Identifier: MPL-2.0
//! A renderer's ordered bone palette and live hierarchy. The GLB keeps the
//! inverse bind matrices and weights; only the local pose changes each tick.
pub(crate) mod buffers;
use super::{Engine, Runtime, gltf};
use crate::{
    managed::{Fields, Value as Field},
    native::{bind::props, gfx::MeshSkin, loader},
    unity6::{BlendShape, Mesh6},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_scene::components::{AnimationState, MAX_NODE_POSES, NodePose};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Default)]
pub(super) struct Rig {
    nodes: Vec<(i32, Option<i32>)>,
    pub bones: Vec<Option<i32>>,
}
fn name(id: i32) -> String {
    format!("unity-bone-{id}")
}

pub(super) fn capture(
    e: &Engine,
    vm: &mut Runtime,
    fields: &Fields,
    file: Option<usize>,
    skin: &MeshSkin,
) -> Result<(Rig, AnimationState)> {
    let mut rig = Rig::default();
    for bone in fields.array("m_Bones").unwrap_or_default() {
        let Field::PPtr(p) = bone else {
            bail!("invalid renderer bone reference")
        };
        let id = if p.is_null() {
            None
        } else if p.file_id == props::INSTANCE_FILE {
            Some(i32::try_from(p.path_id)?)
        } else if let Some(f) = file {
            let o = loader::load_pptr(e, vm, f, *p)?;
            e.world()?.try_id(&o)
        } else {
            None
        };
        rig.bones.push(id);
    }
    ensure!(
        rig.bones.len() == skin.bind_poses.len(),
        "renderer has {} bones and {} inverse bind matrices",
        rig.bones.len(),
        skin.bind_poses.len()
    );
    let mut included = BTreeSet::new();
    let mut pose = AnimationState::default();
    let w = e.world()?;
    for &id in rig.bones.iter().flatten() {
        let mut chain = Vec::new();
        let mut curr = Some(id);
        while let Some(t) = curr {
            if !included.insert(t) {
                break;
            }
            ensure!(
                included.len() <= MAX_NODE_POSES,
                "renderer bone hierarchy exceeds {MAX_NODE_POSES} nodes"
            );
            let tr = w.tr(t)?;
            chain.push((t, tr.parent));
            curr = tr.parent;
        }
        for (t, parent) in chain.into_iter().rev() {
            let tr = w.tr(t)?;
            rig.nodes.push((t, parent));
            let node = NodePose {
                translation: Some(gltf::mirror_point(w.local_position(t)?.to_array())),
                rotation: Some(gltf::mirror_quat(tr.rotation.normalize().to_array())),
                scale: Some(tr.scale.to_array()),
            };
            node.validate()
                .with_context(|| format!("invalid transform on bone {t}: {node:?}"))?;
            pose.nodes.insert(name(t), node);
        }
    }
    let raw = props::floats(fields.get("m_BlendShapeWeights"), 0).unwrap_or_default();
    pose.morphs = morph_weights(&skin.shapes, &raw)?;
    Ok((rig, pose))
}

fn morph_name(channel: usize, frame: usize) -> String {
    format!("unity-shape-{channel}-{frame}")
}

/// Interpolate authored frame deltas, including the zero-delta neutral
/// pose at weight 0. Standalone frame deltas (glTF targets) combine linearly.
fn morph_weights(shapes: &[BlendShape], weights: &[f32]) -> Result<BTreeMap<String, f32>> {
    Ok(frame_weights(shapes, weights)?.into_iter().map(|(c, f, w)| (morph_name(c, f), w)).collect())
}

/// Nonzero (channel, frame, weight) of [`morph_weights`].
pub(crate) fn frame_weights(shapes: &[BlendShape], weights: &[f32]) -> Result<Vec<(usize, usize, f32)>> {
    let mut out = Vec::new();
    for (i, s) in shapes.iter().enumerate() {
        let w = weights.get(i).copied().unwrap_or(0.);
        ensure!(w.is_finite(), "nonfinite blend shape weight");
        if w == 0. || s.frames.is_empty() {
            continue;
        }
        let mut keys = vec![(0., None)];
        keys.extend(s.frames.iter().enumerate().map(|(n, (k, _))| (*k, Some(n))));
        keys.sort_by(|a, b| a.0.total_cmp(&b.0));
        ensure!(
            keys.windows(2)
                .all(|p| p[0].0.is_finite() && p[1].0.is_finite() && p[0].0 < p[1].0),
            "invalid blend shape frame weights"
        );
        let next = keys.partition_point(|k| k.0 < w).clamp(1, keys.len() - 1);
        let (a, b) = (keys[next - 1], keys[next]);
        let t = (w - a.0) / (b.0 - a.0);
        for (id, f) in [(a.1, 1. - t), (b.1, t)] {
            if let Some(id) = id
                && f != 0.
            {
                out.push((i, id, f));
            }
        }
    }
    Ok(out)
}

pub(super) fn add_mesh(
    b: &mut gltf::GlbBuilder,
    node: usize,
    mesh: &mut Mesh6,
    materials: &[Option<usize>],
    rig: &Rig,
    skin: &MeshSkin,
    pose: &AnimationState,
) -> Result<Option<usize>> {
    let mut joint_nodes = BTreeMap::new();
    for &(id, parent) in &rig.nodes {
        let rest = &pose.nodes[&name(id)];
        // NodePose uses engine coordinates; the writer accepts Unity coordinates.
        let n = b.node(
            &name(id),
            parent.map(|p| joint_nodes[&p]),
            gltf::mirror_point(rest.translation.unwrap()),
            gltf::mirror_quat(rest.rotation.unwrap()),
            rest.scale.unwrap(),
        )?;
        joint_nodes.insert(id, n);
    }
    let skinned = !rig.bones.is_empty();
    if skinned {
        ensure!(
            mesh.positions.len() == skin.joints.len() && skin.weights.len() == mesh.positions.len(),
            "mesh skin influence count"
        );
        ensure!(
            skin.joints.iter().zip(&skin.weights).all(|(j, w)| w
                .iter()
                .all(|v| v.is_finite() && *v >= 0.)
                && w.iter().sum::<f32>() > 0.
                && j.iter().zip(w).all(|(&idx, &weight)| weight == 0.
                    || rig.bones.get(idx as usize).is_some_and(Option::is_some))),
            "mesh has weighted missing bone"
        );
        // The shader fetches all four palette entries before multiplication,
        // so padding indices must also be valid when their weight is zero.
        mesh.joints = skin
            .joints
            .iter()
            .zip(&skin.weights)
            .map(|(j, w)| std::array::from_fn(|i| if w[i] == 0. { 0 } else { j[i] }))
            .collect();
        mesh.weights = skin.weights.clone();
    }
    for (i, shape) in skin.shapes.iter().enumerate() {
        for (j, frame) in shape.frames.iter().enumerate() {
            mesh.blend_shapes.push(BlendShape {
                name: morph_name(i, j),
                frames: vec![frame.clone()],
            });
        }
    }
    ensure!(
        mesh.blend_shapes.len() <= crysirror_asset::pbr::MAX_MORPH_TARGETS,
        "too many blend shape frames for the shared renderer"
    );
    ensure!(
        skinned || !mesh.blend_shapes.is_empty(),
        "skinned renderer without a usable palette or blend shapes"
    );
    let Some(index) = b.mesh6_full(
        node,
        mesh,
        0..mesh.submeshes.len(),
        materials,
        skinned,
        !mesh.blend_shapes.is_empty(),
    )?
    else {
        return Ok(None);
    };
    if skinned {
        let joints = rig
            .bones
            .iter()
            .map(|id| id.map_or(node, |id| joint_nodes[&id]))
            .collect();
        b.bind_mesh_skin(node, index, joints, &skin.bind_poses)?;
    }
    Ok(Some(index))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blend_frames_interpolate_relative_to_neutral_and_each_other() {
        let shapes = [BlendShape {
            name: "Smile".into(),
            frames: vec![(50., vec![]), (100., vec![])],
        }];
        let w = morph_weights(&shapes, &[75.]).unwrap();
        assert_eq!(w["unity-shape-0-0"], 0.5);
        assert_eq!(w["unity-shape-0-1"], 0.5);
        assert_eq!(
            morph_weights(&shapes, &[25.]).unwrap()["unity-shape-0-0"],
            0.5
        );
        assert!(morph_weights(&shapes, &[0.]).unwrap().is_empty());
    }
}

/// Object space used when the actual draw publishes a skinned palette.
pub(super) fn draw_space(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    has_bones: bool,
    renderer_world: glam::Mat4,
) -> Result<glam::Mat4> {
    Ok(match props::object_id(e, vm, id, "m_RootBone")? {
        Some(root) if has_bones => e.world()?.world_matrix(root)?,
        _ => renderer_world,
    })
}

/// The bone palette of a renderer into the space of `root` (world matrix):
/// `root⁻¹ · bone · bindpose`, zero for a missing bone.
pub(super) fn palette(e: &Engine, rig: &Rig, skin: &MeshSkin, root: glam::Mat4) -> Result<Vec<[f32; 16]>> {
    let w = e.world()?;
    let from_root = root.inverse();
    ensure!(from_root.is_finite(), "singular skinned renderer root");
    rig.bones
        .iter()
        .zip(&skin.bind_poses)
        .map(|(joint, bind)| {
            Ok(match joint {
                Some(id) => (from_root * w.world_matrix(*id)? * glam::Mat4::from_cols_array(bind)).to_cols_array(),
                None => [0.; 16],
            })
        })
        .collect()
}

/// Snapshot in renderer-local coordinates, including blend shapes before
/// the bone palette. Discard skin attributes on the baked destination.
pub(crate) fn bake_mesh(
    e: &Engine,
    vm: &mut Runtime,
    renderer: i32,
    mut data: crate::native::gfx::MeshData,
) -> Result<crate::native::gfx::MeshData> {
    let Some(skin) = data.skin.take() else {
        bail!("BakeMesh source has no skin or blend shapes")
    };
    let (fields, file) = props::component_fields(e, renderer)?;
    let (rig, pose) = capture(e, vm, &fields, file, &skin)?;
    let w = e.world()?;
    let tr = w.transform_of(w.owner(renderer)?)?;
    let from_world = w.world_matrix(tr)?.inverse();
    ensure!(from_world.is_finite(), "BakeMesh singular transform");
    let mut palette = Vec::with_capacity(rig.bones.len());
    for (joint, bind) in rig.bones.iter().zip(&skin.bind_poses) {
        palette.push(match joint {
            Some(id) => from_world * w.world_matrix(*id)? * glam::Mat4::from_cols_array(bind),
            None => glam::Mat4::ZERO,
        });
    }
    drop(w);
    bake_pose(&mut data, &skin, &rig, &pose, &palette)?;
    data.recalculate_bounds();
    Ok(data)
}

fn bake_pose(
    data: &mut crate::native::gfx::MeshData,
    skin: &MeshSkin,
    rig: &Rig,
    pose: &AnimationState,
    palette: &[glam::Mat4],
) -> Result<()> {
    for (i, s) in skin.shapes.iter().enumerate() {
        for (j, (_, deltas)) in s.frames.iter().enumerate() {
            let Some(&w) = pose.morphs.get(&morph_name(i, j)) else {
                continue;
            };
            for delta in deltas {
                let k = delta.index as usize;
                *data
                    .positions
                    .get_mut(k)
                    .context("blend shape vertex out of range")? +=
                    glam::Vec3::from(delta.position) * w;
                if let Some(n) = data.normals.get_mut(k) {
                    *n += glam::Vec3::from(delta.normal) * w;
                }
                if let Some(t) = data.tangents.get_mut(k) {
                    *t += glam::Vec3::from(delta.tangent).extend(0.) * w;
                }
            }
        }
    }
    if !palette.is_empty() {
        ensure!(
            data.positions.len() == skin.joints.len() && data.positions.len() == skin.weights.len(),
            "BakeMesh influence count mismatch"
        );
        for (i, (indices, weights)) in skin.joints.iter().zip(&skin.weights).enumerate() {
            ensure!(
                indices
                    .iter()
                    .zip(weights)
                    .all(|(&j, &w)| w == 0.
                        || rig.bones.get(j as usize).is_some_and(Option::is_some)),
                "missing weighted bone"
            );
            let k = crysirror_asset::anim::skin_matrix(palette, *indices, *weights)
                .context("invalid mesh skin influences")?;
            // The blended matrix need not be affine for imperfectly
            // normalized weights. Use the shader's homogeneous multiply.
            data.positions[i] = (k * data.positions[i].extend(1.)).truncate();
            if let Some(n) = data.normals.get_mut(i) {
                *n = (k * n.extend(0.)).truncate();
            }
            if let Some(t) = data.tangents.get_mut(i) {
                *t = (k * t.truncate().extend(0.))
                    .truncate()
                    .normalize_or_zero()
                    .extend(t.w);
            }
        }
    }
    for n in &mut data.normals {
        *n = n.normalize_or_zero();
    }
    Ok(())
}

#[cfg(test)]
mod pose_tests {
    use super::super::{Geometry, UnityMaterial, model};
    use super::*;
    use crate::native::gfx::{MeshData, SubMesh};
    use glam::{Mat4, Vec3};
    use std::sync::Arc;

    // Distinct renderer, root and child positions catch accidental bind-pose
    // copies, palette index swaps, and applying the renderer transform twice.
    fn fixture() -> (MeshData, Geometry, AnimationState) {
        let mut p = MeshData {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            normals: vec![Vec3::Z; 3],
            submeshes: vec![SubMesh {
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            ..Default::default()
        };
        p.skin = Some(Arc::new(MeshSkin {
            weight_layout: None,
            packed_weights: Default::default(),
            joints: vec![[0, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0]],
            weights: vec![[1., 0., 0., 0.], [1., 0., 0., 0.], [0.25, 0.75, 0., 0.]],
            bind_poses: vec![
                Mat4::IDENTITY.to_cols_array(),
                Mat4::from_translation(Vec3::NEG_X).to_cols_array(),
            ],
            shapes: vec![BlendShape {
                name: "Test".into(),
                frames: vec![(
                    100.,
                    vec![crate::unity6::BlendDelta {
                        index: 1,
                        position: [0., 0., 2.],
                        normal: [0., 0.5, 0.],
                        ..Default::default()
                    }],
                )],
            }],
        }));
        let rig = Rig {
            nodes: vec![(10, None), (20, Some(10))],
            bones: vec![Some(10), Some(20)],
        };
        let mut a = AnimationState::default();
        for (id, v) in [(10, Vec3::new(0., 0., 4.)), (20, Vec3::new(1., 2., 0.))] {
            a.nodes.insert(
                name(id),
                NodePose {
                    translation: Some(gltf::mirror_point(v.to_array())),
                    rotation: Some([0., 0., 0., 1.]),
                    scale: Some([1.; 3]),
                },
            );
        }
        a.morphs.insert(morph_name(0, 0), 0.5);
        let g = Geometry {
            atlas: None,
            mesh: 1,
            revision: 1,
            level: 0,
            batch: None,
            materials: vec![Some(UnityMaterial {
                shader: "Unlit/Color".into(),
                ..Default::default()
            })],
            rig: Some(rig),
            textures: Vec::new(),
            residual: Mat4::IDENTITY,
        };
        (p, g, a)
    }

    #[test]
    fn skinned_glb_palette_and_morph_match_cpu_bake_and_respond_to_pose_changes() {
        let (mut d, g, a) = fixture();
        let bytes = model::build("mesh", &d, &g, Some(&a), |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default()))
            .unwrap()
            .unwrap();
        let pbr = crysirror_asset::pbr::load_pbr(&bytes, |_| unreachable!()).unwrap();
        let node = pbr.nodes.iter().position(|n| n.mesh.is_some()).unwrap();
        let s = pbr.nodes[node].skin.unwrap();
        let glb_primitive = &pbr.meshes[0][0];
        let bind = pbr.rest_world();
        let mut current = pbr.nodes.iter().map(|n| n.rest).collect::<Vec<_>>();
        let mut moved = a.clone();
        moved.nodes.get_mut(&name(20)).unwrap().translation = Some([-1., 5., 0.]);
        crysirror_asset::anim::override_nodes(
            &pbr,
            &mut current,
            moved.nodes.iter().map(|(k, v)| (k.as_str(), v)),
        );
        let animated = crysirror_asset::anim::global_pose(&pbr, &current);
        let original_palette = crysirror_asset::anim::palette(&pbr, s, node, &bind);
        let animated_palette = crysirror_asset::anim::palette(&pbr, s, node, &animated);
        assert_ne!(original_palette[1], animated_palette[1]);
        let cpu_palette = [
            Mat4::from_translation(Vec3::Z * 4.),
            Mat4::from_translation(Vec3::new(0., 5., 4.)),
        ];
        let skin = d.skin.take().unwrap();
        bake_pose(&mut d, &skin, g.rig.as_ref().unwrap(), &moved, &cpu_palette).unwrap();
        assert_eq!(
            d.positions,
            [
                Vec3::new(0., 0., 4.),
                Vec3::new(1., 5., 5.),
                Vec3::new(0., 4.75, 4.)
            ]
        );
        let morphed = glb_primitive
            .morphed(|n| moved.morphs.get(n).copied().unwrap_or(0.))
            .unwrap();
        let weights = glb_primitive.skin_attrs.as_ref().unwrap();
        for (idx, (attr, v)) in weights.iter().zip(&morphed).enumerate() {
            let sk = crysirror_asset::anim::skin_matrix(&animated_palette, attr.0, attr.1).unwrap();
            assert!(
                sk.transform_point3(v.position.into())
                    .abs_diff_eq(gltf::mirror_point(d.positions[idx].to_array()).into(), 1e-5)
            );
            assert!(
                Vec3::from_array(v.normal)
                    .abs_diff_eq(gltf::mirror_point(d.normals[idx].to_array()).into(), 1e-5)
            );
        }
    }

    #[test]
    #[ignore = "requires CRYSIRROR_UNITY_TEST_PLAYER and a working graphics device"]
    fn desktop_gpu_moves_pixels_when_only_the_bone_pose_changes() -> anyhow::Result<()> {
        use crate::native::render::static_world::tests::{
            geometry, gpu_frame, pixel, serialized_triangle, textured_triangle,
        };
        let mut d = crate::native::bind::mesh::from_mesh6(&crate::unity6::mesh(
            &serialized_triangle(),
            &|_| None,
        )?);
        for p in &mut d.positions {
            *p *= 0.5;
        }
        d.skin = Some(Arc::new(MeshSkin {
            weight_layout: None,
            packed_weights: Default::default(),
            joints: vec![[0, 60000, 60000, 60000]; 3],
            weights: vec![[1., 0., 0., 0.]; 3],
            bind_poses: vec![Mat4::IDENTITY.to_cols_array()],
            shapes: vec![],
        }));
        let mut g = geometry();
        g.rig = Some(Rig {
            nodes: vec![(10, None)],
            bones: vec![Some(10)],
        });
        let mut a = AnimationState::default();
        a.nodes.insert(
            name(10),
            NodePose {
                translation: Some([0.8, 0., 4.]),
                rotation: Some([0., 0., 0., 1.]),
                scale: Some([1.; 3]),
            },
        );
        let glb = textured_triangle(&d, &g, Some(&a))?;
        let image1 = gpu_frame(&glb, Default::default(), Some(&a))?;
        a.nodes.get_mut(&name(10)).unwrap().translation = Some([-0.8, 0., 4.]);
        let image2 = gpu_frame(&glb, Default::default(), Some(&a))?;
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let a1 = pixel(&image1, 41, 64);
        let b1 = pixel(&image1, 87, 64);
        assert!(
            (a1 == red && b1 == blue) || (a1 == blue && b1 == red),
            "{a1:?}, {b1:?}"
        );
        assert_eq!(a1, pixel(&image2, 87, 64));
        assert_eq!(b1, pixel(&image2, 41, 64));
        Ok(())
    }

    #[test]
    fn missing_weighted_joint_is_never_drawn_as_a_rigid_model() {
        let (d, mut g, a) = fixture();
        g.rig.as_mut().unwrap().bones[1] = None;
        assert!(
            model::build("missing-joint", &d, &g, Some(&a), |_| unreachable!(), &mut model::ModelImages::embedded(&mut Default::default()))
                .unwrap_err()
                .to_string()
                .contains("missing bone")
        );
    }
}
