// SPDX-License-Identifier: MPL-2.0
//! Skeletal animation: keyframe sampling, multi-clip blending, hierarchy
//! evaluation and joint palettes (glTF 2.0 semantics). Device-free.
use crate::pbr::{ChannelPath, Clip, Interpolation, PbrModel, Trs};
use std::sync::Arc;
use glam::{Mat4, Quat, Vec3, Vec4};

pub const MAX_JOINTS: usize = 256;

fn sample(times: &[f32], t: f32) -> (usize, usize, f32) {
    if t <= times[0] {
        return (0, 0, 0.);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return (last, last, 0.);
    }
    let i = times.partition_point(|x| *x <= t) - 1;
    let span = (times[i + 1] - times[i]).max(1e-9);
    (i, i + 1, (t - times[i]) / span)
}
fn cubic(v0: Vec4, b0: Vec4, a1: Vec4, v1: Vec4, s: f32, dt: f32) -> Vec4 {
    let (s2, s3) = (s * s, s * s * s);
    v0 * (2. * s3 - 3. * s2 + 1.)
        + b0 * dt * (s3 - 2. * s2 + s)
        + v1 * (-2. * s3 + 3. * s2)
        + a1 * dt * (s3 - s2)
}

/// Local node transforms for one clip at time `t` (seconds, already wrapped).
pub fn sample_clip(model: &PbrModel, clip: &Clip, t: f32, out: &mut [Trs]) {
    for c in &clip.channels {
        let Some(node) = out.get_mut(c.node) else {
            continue;
        };
        let (i, j, f) = sample(&c.times, t);
        let v = match c.interpolation {
            Interpolation::Step => Vec4::from_array(c.values[i]),
            Interpolation::Linear => {
                let (a, b) = (Vec4::from_array(c.values[i]), Vec4::from_array(c.values[j]));
                if c.path == ChannelPath::Rotation {
                    let q = Quat::from_vec4(a).slerp(Quat::from_vec4(b), f);
                    Vec4::from(q)
                } else {
                    a.lerp(b, f)
                }
            }
            Interpolation::CubicSpline => {
                let k = |n: usize, m: usize| Vec4::from_array(c.values[n * 3 + m]);
                let dt = c.times[j] - c.times[i];
                let r = cubic(k(i, 1), k(i, 2), k(j, 0), k(j, 1), f, dt);
                if c.path == ChannelPath::Rotation {
                    r.normalize()
                } else {
                    r
                }
            }
        };
        match c.path {
            ChannelPath::Translation => node.translation = v.truncate(),
            ChannelPath::Scale => node.scale = v.truncate(),
            ChannelPath::Rotation => node.rotation = Quat::from_vec4(v).normalize(),
        }
    }
    let _ = model;
}

/// One weighted clip contribution.
#[derive(Clone, Copy, Debug)]
pub struct Layer {
    pub clip: usize,
    pub time: f32,
    pub weight: f32,
}

/// Blend clips into local transforms (weights normalized; rest pose when
/// no layer is given) and evaluate global node matrices.
pub fn pose(model: &PbrModel, layers: &[Layer]) -> Vec<Mat4> {
    let bound: Vec<(&Clip, f32, f32)> = layers
        .iter()
        .filter_map(|l| model.animations.get(l.clip).map(|c| (c, l.time, l.weight)))
        .collect();
    global_pose(model, &local_pose(model, &bound))
}

/// One clip contribution to a local pose.
#[derive(Clone, Debug)]
pub struct PoseLayer<C> {
    pub clip: C,
    /// Seconds; wrapped when `looping`, else clamped to the clip.
    pub time: f32,
    pub weight: f32,
    pub looping: bool,
    /// Priority layer (Unity legacy `AnimationState.layer`): per node, higher
    /// layers take their (normalized, at most 1) weight first and lower
    /// layers share the remainder.
    pub layer: u32,
    /// The clip holds local deltas applied on top of the blended pose:
    /// per animated node, rotation `base · slerp(I, delta, w)`, translation
    /// `base + w · delta`, scale `base · lerp(1, delta, w)`. Additive
    /// layers take no part in the weight normalisation of the others.
    pub additive: bool,
}

/// Blend looping layer-0 clips (see [`local_pose_layered`]).
pub fn local_pose(model: &PbrModel, layers: &[(&Clip, f32, f32)]) -> Vec<Trs> {
    let layers: Vec<PoseLayer<&Clip>> =
        layers.iter().map(|&(clip, time, weight)| PoseLayer { clip, time, weight, looping: true, layer: 0, additive: false }).collect();
    local_pose_layered(model, &layers)
}

/// Blend clips whose channels already address `model`'s nodes (its own, or
/// [`retarget`]ed) into local transforms. A clip contributes only to the
/// nodes it has channels for; per node, layers are taken from the highest
/// priority down, each normalized when its weights exceed 1, until the
/// weight is used up; the result is normalized. Nodes no clip animates keep
/// their rest transform. Additive layers then apply their deltas (see
/// [`PoseLayer::additive`]).
pub fn local_pose_layered(model: &PbrModel, layers: &[PoseLayer<&Clip>]) -> Vec<Trs> {
    local_pose_with_joint_deltas(model, layers, &[])
}

/// An opt-in delta is local to the preceding base joint, not an offset
/// in parent space on the final result. Ordered consecutive offsets are
/// one layer in the outer blend: they share its mask and outer weight.
/// Each index identifies a full-strength offset in its base's chain.
pub fn local_pose_with_joint_deltas(
    model: &PbrModel, layers: &[PoseLayer<&Clip>], joint_deltas: &[usize],
) -> Vec<Trs> {
    local_pose_with_joint_delta_mixes(model, layers, joint_deltas, &[])
}

/// Pre-compose ordered offsets and explicit sibling transitions. A mix
/// item is indexed by the second offset; its two values are incoming
/// child weight then total strength against identity after interpolation.
pub fn local_pose_with_joint_delta_mixes(
    model: &PbrModel, layers: &[PoseLayer<&Clip>], joint_deltas: &[usize],
    mixes: &[(usize, [f32; 2])],
) -> Vec<Trs> {
    local_pose_with_ordered_crossfades(model, layers, joint_deltas, mixes, &[])
}

/// Evaluate a left-associated sequence of binary fades instead of normalising
/// every weight together. Each `(layer index, incoming fraction)` blends the
/// complete current result into one incoming base clip (with its own local
/// joint offsets already composed). Omit this metadata for ordinary layers.
pub fn local_pose_with_ordered_crossfades(
    model: &PbrModel, layers: &[PoseLayer<&Clip>], joint_deltas: &[usize],
    mixes: &[(usize, [f32; 2])], crossfades: &[(usize, f32)],
) -> Vec<Trs> {
    let mut base = Vec::with_capacity(layers.len());
    let mut base_crossfades = Vec::with_capacity(crossfades.len());
    let mut additive = Vec::new();
    let mut pairs = Vec::with_capacity(joint_deltas.len());
    let mut local_to = None;
    for (i, layer) in layers.iter().enumerate() {
        if !layer.additive {
            local_to = Some(base.len());
            if let Some((_, fraction)) = crossfades.iter().find(|(input, _)| *input == i) {
                base_crossfades.push((base.len(), *fraction));
            }
            base.push(layer.clone());
        } else if let Some(index) = local_to.filter(|_| joint_deltas.contains(&i)) {
            pairs.push((index, i, layer));
        } else {
            local_to = None;
            additive.push(layer);
        }
    }
    let mut pose = blend_layers(model, &base, &pairs, mixes, &base_crossfades);
    for l in additive.into_iter().filter(|l| l.weight > 1e-6) {
        let w = l.weight.min(1.);
        let mut delta: Vec<Trs> = model.nodes.iter().map(|n| n.rest).collect();
        sample_clip(model, l.clip, clip_time(l), &mut delta);
        let mut animated = vec![false; pose.len()];
        for c in &l.clip.channels {
            if let Some(a) = animated.get_mut(c.node) {
                *a = true;
            }
        }
        for (node, p) in pose.iter_mut().enumerate().filter(|(n, _)| animated[*n]) {
            let d = delta[node];
            p.rotation = (p.rotation * Quat::IDENTITY.slerp(d.rotation, w)).normalize();
            p.translation += d.translation * w;
            p.scale *= Vec3::ONE.lerp(d.scale, w);
        }
    }
    pose
}

fn clip_time<C>(l: &PoseLayer<C>) -> f32
where
    C: std::ops::Deref<Target = Clip>,
{
    let d = l.clip.duration;
    if d > 0. {
        if l.looping { l.time.rem_euclid(d) } else { l.time.clamp(0., d) }
    } else {
        0.
    }
}

fn mix_joint_delta(a: Trs, b: Trs, w: f32) -> Trs {
    // Match the outer blender: align hemispheres before normalizing.
    let q = if a.rotation.dot(b.rotation) < 0. { -b.rotation } else { b.rotation };
    let r = Vec4::from(a.rotation).lerp(Vec4::from(q), w).normalize();
    Trs {
        translation: a.translation.lerp(b.translation, w),
        rotation: Quat::from_vec4(r),
        scale: a.scale.lerp(b.scale, w),
    }
}

fn blend_layers(
    model: &PbrModel, layers: &[PoseLayer<&Clip>], pairs: &[(usize, usize, &PoseLayer<&Clip>)],
    mixes: &[(usize, [f32; 2])], crossfades: &[(usize, f32)],
) -> Vec<Trs> {
    let rest: Vec<Trs> = model.nodes.iter().map(|n| n.rest).collect();
    if layers.iter().all(|l| l.weight <= 1e-6) {
        return rest;
    }
    let n = rest.len();
    let mut samples = Vec::with_capacity(layers.len());
    for l in layers {
        let mut p = rest.clone();
        let mut mask = vec![false; n];
        sample_clip(model, l.clip, clip_time(l), &mut p);
        for c in &l.clip.channels {
            if let Some(m) = mask.get_mut(c.node) {
                *m = true;
            }
        }
        samples.push((p, mask));
    }
    let identity = Trs { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };
    let sample_delta = |layer: &PoseLayer<&Clip>| {
        // Unkeyed channels of a delta use identity, never the node rest.
        let mut offset = vec![identity; n];
        sample_clip(model, layer.clip, clip_time(layer), &mut offset);
        offset
    };
    let mut pending = pairs.iter().peekable();
    while let Some(&(index, original_i, layer)) = pending.next() {
        let mut delta = sample_delta(layer);
        if let Some(&&(next_index, next_i, incoming)) = pending.peek()
            && index == next_index && next_i == original_i + 1
            && let Some((_, [child_mix, strength])) = mixes.iter().find(|(i, _)| *i == next_i)
        {
            pending.next();
            for (old, new) in delta.iter_mut().zip(sample_delta(incoming)) {
                *old = mix_joint_delta(identity, mix_joint_delta(*old, new, *child_mix), *strength);
            }
        }
        // Delta-only joints have no base to transform.
        let (p, mask) = &mut samples[index];
        for ((joint, active), d) in p.iter_mut().zip(mask).zip(delta) {
            if *active {
                joint.translation += joint.rotation * (joint.scale * d.translation);
                joint.rotation = (joint.rotation * d.rotation).normalize();
                joint.scale *= d.scale;
            }
        }
    }
    if !crossfades.is_empty() && crossfades.len() + 1 == samples.len()
        && crossfades.iter().enumerate().all(|(i, (child, fraction))|
            *child == i + 1 && (0. ..=1.).contains(fraction))
    {
        let mut children = samples.into_iter();
        let (mut tree, mut mask) = children.next().expect("complete crossfade has a base");
        for ((incoming, available), (_, fraction)) in children.zip(crossfades) {
            for (((joint, present), next), has_next) in tree.iter_mut().zip(&mut mask)
                .zip(incoming).zip(available)
            {
                if has_next {
                    if *present {
                        joint.rotation = joint.rotation.slerp(next.rotation, *fraction);
                        joint.translation = joint.translation.lerp(next.translation, *fraction);
                        joint.scale = joint.scale.lerp(next.scale, *fraction);
                    } else {
                        *joint = next;
                        *present = true;
                    }
                }
            }
        }
        return tree;
    }
    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(layers[*i].layer));
    let mut weights = vec![0f32; layers.len()];
    (0..n)
        .map(|node| {
            weights.iter_mut().for_each(|w| *w = 0.);
            let mut remaining = 1f32;
            let mut k = 0;
            while k < order.len() && remaining > 1e-6 {
                let layer = layers[order[k]].layer;
                let group: Vec<usize> = order[k..].iter().copied().take_while(|i| layers[*i].layer == layer).collect();
                k += group.len();
                let sum: f32 = group.iter().filter(|i| samples[**i].1[node]).map(|i| layers[*i].weight.max(0.)).sum();
                if sum <= 1e-6 {
                    continue;
                }
                let scale = if sum > 1. { 1. / sum } else { 1. };
                for i in group.iter().filter(|i| samples[**i].1[node]) {
                    weights[*i] = layers[*i].weight.max(0.) * scale * remaining;
                }
                remaining -= sum.min(1.) * remaining;
            }
            let total: f32 = weights.iter().sum();
            if total <= 1e-6 {
                return rest[node];
            }
            let (mut t, mut sc, mut r) = (Vec3::ZERO, Vec3::ZERO, Vec4::ZERO);
            let mut first: Option<Quat> = None;
            for (i, w) in weights.iter().enumerate().filter(|(_, w)| **w > 0.) {
                let x = samples[i].0[node];
                let w = w / total;
                t += x.translation * w;
                sc += x.scale * w;
                // Keep quaternions in one hemisphere before averaging.
                let q = match first {
                    Some(f) if f.dot(x.rotation) < 0. => -x.rotation,
                    Some(_) => x.rotation,
                    None => {
                        first = Some(x.rotation);
                        x.rotation
                    }
                };
                r += Vec4::from(q) * w;
            }
            Trs { translation: t, rotation: Quat::from_vec4(r).normalize(), scale: sc }
        })
        .collect()
}

/// Global node matrices of the default scene for the given local transforms.
pub fn global_pose(model: &PbrModel, local: &[Trs]) -> Vec<Mat4> {
    if let Some(rig) = &model.joint_rig {
        return crate::rig::global_pose(model, rig, local);
    }
    let mut global = vec![Mat4::IDENTITY; local.len()];
    let mut stack: Vec<(usize, Mat4)> = model.roots.iter().map(|r| (*r, Mat4::IDENTITY)).collect();
    let mut guard = 0;
    while let Some((n, parent)) = stack.pop() {
        guard += 1;
        if guard > 100_000 || n >= local.len() {
            break;
        }
        let g = parent * local[n].matrix();
        global[n] = g;
        for c in &model.nodes[n].children {
            stack.push((*c, g));
        }
    }
    global
}

/// `clip` of `source` with its channels bound to the same-named nodes of
/// `target`. Channels of nodes `target` lacks are omitted.
pub fn retarget(source: &PbrModel, clip: &Clip, target: &PbrModel) -> Clip {
    let names: std::collections::HashMap<&str, usize> = target
        .nodes
        .iter()
        .enumerate()
        .rev()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();
    Clip {
        name: clip.name.clone(),
        duration: clip.duration,
        channels: clip
            .channels
            .iter()
            .filter_map(|c| {
                let name = source.nodes.get(c.node)?.name.as_str();
                let node = *names.get(name)?;
                Some(crate::pbr::Channel { node, ..c.clone() })
            })
            .collect(),
    }
}

/// Ride `model`'s root nodes on `leader`'s `node` (a part parented to a bone
/// at load time in the rest pose): roots are premultiplied by the node's
/// current global transform times the inverse of its rest global transform.
/// An unknown node leaves the pose unchanged.
pub fn attach(model: &PbrModel, local: &mut [Trs], leader: &PbrModel, leader_local: &[Trs], node: &str) {
    let Some(n) = leader.nodes.iter().position(|x| x.name == node) else { return };
    let rest: Vec<Trs> = leader.nodes.iter().map(|x| x.rest).collect();
    let (now, then) = (global_pose(leader, leader_local), global_pose(leader, &rest));
    let (Some(now), Some(then)) = (now.get(n), then.get(n)) else { return };
    let m = *now * then.inverse();
    for r in &model.roots {
        if let Some(t) = local.get_mut(*r) {
            let (scale, rotation, translation) = (m * t.matrix()).to_scale_rotation_translation();
            *t = Trs { translation, rotation: rotation.normalize(), scale };
        }
    }
}

/// Copy translation and rotation of `leader`'s same-named nodes onto
/// `local` (a character part bound to a shared skeleton). Scale is kept.
pub fn follow(model: &PbrModel, local: &mut [Trs], leader: &PbrModel, leader_local: &[Trs]) {
    let names: std::collections::HashMap<&str, usize> = leader
        .nodes
        .iter()
        .enumerate()
        .rev()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();
    for (i, node) in model.nodes.iter().enumerate() {
        if let (Some(&j), Some(dst)) = (names.get(node.name.as_str()), local.get_mut(i)) {
            if let Some(src) = leader_local.get(j) {
                dst.translation = src.translation;
                dst.rotation = src.rotation;
            }
        }
    }
}

/// Replace the named nodes' local components (procedural bones).
pub fn override_nodes<'a>(
    model: &PbrModel,
    local: &mut [Trs],
    poses: impl IntoIterator<Item = (&'a str, &'a crysirror_scene::components::NodePose)>,
) {
    let names: std::collections::HashMap<&str, usize> = model
        .nodes
        .iter()
        .enumerate()
        .rev()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();
    for (name, pose) in poses {
        let Some(t) = names.get(name).and_then(|i| local.get_mut(*i)) else {
            continue;
        };
        if let Some(v) = pose.translation {
            t.translation = Vec3::from_array(v);
        }
        if let Some(q) = pose.rotation {
            t.rotation = Quat::from_array(q).normalize();
        }
        if let Some(v) = pose.scale {
            t.scale = Vec3::from_array(v);
        }
    }
}

/// Joint matrices for `skin`, in the space of the skinned mesh node.
pub fn palette(model: &PbrModel, skin: usize, mesh_node: usize, global: &[Mat4]) -> Vec<Mat4> {
    let s = &model.skins[skin];
    let inv_mesh = global[mesh_node].inverse();
    s.joints
        .iter()
        .zip(&s.inverse_bind)
        .map(|(j, ibm)| inv_mesh * global[*j] * *ibm)
        .collect()
}

/// Linear-blend transform for one vertex. CPU mesh consumers use the
/// same four weighted joint matrices as the PBR and ray-geometry shaders.
pub fn skin_matrix(palette: &[Mat4], joints: [u16; 4], weights: [f32; 4]) -> Option<Mat4> {
    let mut blended = Mat4::ZERO;
    let mut used = false;
    for (joint, weight) in joints.into_iter().zip(weights) {
        if weight == 0. { continue; }
        if !weight.is_finite() || weight < 0. { return None; }
        blended += *palette.get(usize::from(joint))? * weight;
        used = true;
    }
    used.then_some(blended)
}

pub fn clip_index(model: &PbrModel, name: &str) -> Option<usize> {
    model.animations.iter().position(|c| c.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pbr::{Channel, SceneNode, Skin};
    fn two_bone() -> PbrModel {
        let rest = |y: f32| Trs {
            translation: Vec3::new(0., y, 0.),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        PbrModel {
            nodes: vec![
                SceneNode {
                    name: "root".into(),
                    children: vec![1],
                    mesh: None,
                    skin: None,
                    rest: rest(0.),
                },
                SceneNode {
                    name: "tip".into(),
                    children: vec![],
                    mesh: None,
                    skin: None,
                    rest: rest(1.),
                },
            ],
            roots: vec![0],
            skins: vec![Skin {
                joints: vec![0, 1],
                inverse_bind: vec![
                    Mat4::IDENTITY,
                    Mat4::from_translation(Vec3::new(0., -1., 0.)),
                ],
            }],
            animations: vec![Clip {
                name: "bend".into(),
                duration: 1.,
                channels: vec![Channel {
                    node: 0,
                    path: ChannelPath::Rotation,
                    interpolation: Interpolation::Linear,
                    times: vec![0., 1.],
                    values: vec![
                        Quat::IDENTITY.to_array(),
                        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array(),
                    ],
                }],
            }],
            ..Default::default()
        }
    }
    #[test]
    fn hierarchy_sampling_blending_and_palette() {
        let m = two_bone();
        // Rest pose: tip at y=1, palette identity.
        let g = pose(&m, &[]);
        assert!((g[1].w_axis.truncate() - Vec3::Y).length() < 1e-5);
        let p = palette(&m, 0, 0, &g);
        assert!(p.iter().all(|x| x.abs_diff_eq(Mat4::IDENTITY, 1e-5)));
        // Half-way: 45 degrees about Z moves the tip to (-sin45, cos45).
        let g = pose(
            &m,
            &[Layer {
                clip: 0,
                time: 0.5,
                weight: 1.,
            }],
        );
        let tip = g[1].w_axis.truncate();
        assert!(
            (tip - Vec3::new(-0.70710677, 0.70710677, 0.)).length() < 1e-4,
            "{tip}"
        );
        // 50/50 blend of t=0 and t=1 equals the half-way pose.
        let b = pose(
            &m,
            &[
                Layer {
                    clip: 0,
                    time: 0.,
                    weight: 1.,
                },
                Layer {
                    clip: 0,
                    time: 0.999_999,
                    weight: 1.,
                },
            ],
        );
        assert!((b[1].w_axis.truncate() - tip).length() < 1e-3);
        assert_eq!(clip_index(&m, "bend"), Some(0));
    }

    #[test]
    fn additive_layers_add_deltas_without_normalising() {
        let m = two_bone();
        let bend = &m.animations[0];
        let layer = |time: f32, weight: f32, additive: bool| PoseLayer { clip: bend, time, weight, looping: false, layer: 0, additive };
        // Base at 45 degrees plus half of a 90-degree delta: 90 degrees.
        let local = local_pose_layered(&m, &[layer(0.5, 1., false), layer(1., 0.5, true)]);
        let expected = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        assert!(local[0].rotation.abs_diff_eq(expected, 1e-4), "{:?}", local[0].rotation);
        // The additive layer leaves the base weights alone and nodes its
        // clip does not animate keep their pose.
        let base = local_pose_layered(&m, &[layer(0.5, 1., false)]);
        assert_eq!(local[1], base[1]);
        // Additive only: applied to the rest pose.
        let only = local_pose_layered(&m, &[layer(1., 1., true)]);
        assert!(only[0].rotation.abs_diff_eq(expected, 1e-4));
    }

    #[test]
    fn joint_offset_is_composed_before_fading_and_cannot_create_a_joint() {
        let m = two_bone();
        let bend = &m.animations[0];
        let mut delta = bend.clone();
        let mut dx = delta.channels[0].clone();
        dx.path = ChannelPath::Translation;
        dx.values = vec![[1., 0., 0., 0.]; 2];
        delta.channels = vec![dx.clone(), Channel { node: 1, ..dx }];
        let base = PoseLayer {clip: bend, time: 1., weight: 0.25, looping: false, layer: 0, additive: false};
        let layers = [
            base.clone(),
            PoseLayer { clip: &delta, additive: true, ..base.clone() },
            PoseLayer { time: 0., weight: 0.75, ..base },
        ];
        let composed = local_pose_with_joint_deltas(&m, &layers, &[1]);
        assert!(composed[0].translation.abs_diff_eq(Vec3::Y * 0.25, 1e-5));
        assert_eq!(composed[1], m.nodes[1].rest);
        let legacy = local_pose_layered(&m, &layers);
        assert!(legacy[0].translation.abs_diff_eq(Vec3::X * 0.25, 1e-5));
        assert_ne!(legacy[1].translation, composed[1].translation);
        assert!(legacy[0].rotation.abs_diff_eq(composed[0].rotation, 1e-5));
    }

    #[test]
    fn consecutive_joint_offsets_share_the_mask_and_compose_in_tree_order() {
        let m = two_bone();
        let bend = &m.animations[0];
        let mut q = bend.clone();
        let mut tr = q.channels[0].clone();
        tr.path = ChannelPath::Translation;
        tr.values = vec![[1., 0., 0., 0.]; 2];
        q.channels = vec![tr.clone(), Channel { node: 1, ..tr }];
        let base = PoseLayer {clip: bend, time: 0., weight: 0.5, looping: false, layer: 0, additive: false};
        let turn = PoseLayer {time: 1., additive: true, ..base.clone()};
        let offset = PoseLayer {clip: &q, additive: true, ..base.clone()};
        let other = base.clone();
        let forward = local_pose_with_joint_deltas(&m,
            &[base.clone(), turn.clone(), offset.clone(), other.clone()], &[1, 2]);
        let reverse = local_pose_with_joint_deltas(&m, &[base, offset, turn, other], &[1, 2]);
        assert!(forward[0].translation.abs_diff_eq(Vec3::Y * 0.5, 1e-5));
        assert!(reverse[0].translation.abs_diff_eq(Vec3::X * 0.5, 1e-5));
        assert_eq!(forward[1], m.nodes[1].rest);
        assert_eq!(reverse[1], m.nodes[1].rest);
    }

    #[test]
    fn binary_crossfade_matches_nested_sparse_stock_pose() {
        let mut m = two_bone();
        m.nodes.push(m.nodes[1].clone());
        m.nodes.push(m.nodes[1].clone());
        let original = &m.animations[0];
        let variant = |q: Quat, t: [f32; 3], sc: [f32; 3], exclusive: usize| {
            let channel = |node, path, value| Channel { node, path, values: vec![value; 2],
                ..original.channels[0].clone() };
            let mut clip = original.clone();
            clip.channels = [0, exclusive].into_iter().flat_map(|node| [
                channel(node, ChannelPath::Rotation, q.to_array()),
                channel(node, ChannelPath::Translation, Vec3::from_array(t).extend(1.).to_array()),
                channel(node, ChannelPath::Scale, Vec3::from_array(sc).extend(1.).to_array()),
            ]).collect();
            clip
        };
        let a = variant(Quat::from_rotation_x(1.3), [10.,4.,-3.], [3.,2.,1.], 1);
        let b = variant(-Quat::from_rotation_y(1.8), [-2.,5.,8.], [1.,5.,2.], 2);
        let c = variant(Quat::from_rotation_z(2.2), [-6.,4.,-2.], [4.,7.,3.], 2);
        let layers: Vec<_> = [&a,&b,&c].into_iter().map(|clip| PoseLayer {
            clip, time: 0., weight: 1., looping: false, layer: 0, additive: false
        }).collect();
        let nested = local_pose_with_ordered_crossfades(&m, &layers, &[], &[], &[(1,0.55),(2,0.27)]);
        // BCUS98103 original SPU command 32, mode 1: same result with either
        // in-place destination. Do not flatten the retained outgoing tree.
        assert!(nested[0].rotation.abs_diff_eq(Quat::from_xyzw(
            0.26165769,0.40621454,0.30375293,0.82114643),2e-5));
        assert!(nested[0].translation.abs_diff_eq(Vec3::new(0.86200005,4.4015002,1.6865001),2e-5));
        assert!(nested[0].scale.abs_diff_eq(Vec3::new(2.467,4.5545,1.9415001),2e-5));
        assert_eq!(nested[1], local_pose_layered(&m, &layers[..1])[1]);
        assert_eq!(nested[3], m.nodes[3].rest);
        let flat = local_pose_layered(&m, &[
            PoseLayer {weight: 0.45*0.73, ..layers[0].clone()},
            PoseLayer {weight: 0.55*0.73, ..layers[1].clone()},
            PoseLayer {weight: 0.27, ..layers[2].clone()},
        ]);
        assert!(!nested[0].rotation.abs_diff_eq(flat[0].rotation, 0.004));
    }

    #[test]
    fn sibling_offsets_mix_before_outer_strength_without_chaining_rotations() {
        let m = two_bone();
        let original = &m.animations[0];
        let variant = |q: Quat, t: Vec3| {
            let mut a = original.clone();
            a.channels[0].values = vec![q.to_array(); 2];
            let mut tr = a.channels[0].clone();
            tr.path = ChannelPath::Translation;
            tr.values = vec![t.extend(0.).to_array(); 2];
            a.channels.push(tr);
            a
        };
        let x = Quat::from_rotation_x(1.);
        let y = Quat::from_rotation_y(2.);
        let (out, incoming) = (variant(x, Vec3::X), variant(y, Vec3::Y * 2.));
        let base = PoseLayer {clip:original, time:1., weight:1., looping:false, layer:0, additive:false};
        let layers = [base.clone(), PoseLayer {clip:&out, additive:true, ..base.clone()},
            PoseLayer {clip:&incoming, additive:true, ..base.clone()}];
        let (cross, strength) = (0.3, 0.4);
        let result = local_pose_with_joint_delta_mixes(&m, &layers, &[1,2], &[(2,[cross,strength])]);
        let identity = Vec4::from(Quat::IDENTITY);
        let children = (Vec4::from(x) * 0.7 + Vec4::from(y) * 0.3).normalize();
        let local = Quat::from_vec4((identity * 0.6 + children * 0.4).normalize());
        let base_pose = local_pose_layered(&m, &[base]);
        let expected = base_pose[0].rotation * local;
        assert!(result[0].rotation.abs_diff_eq(expected,1e-6));
        let translation = base_pose[0].rotation * Vec3::new(0.28,0.24,0.);
        assert!(result[0].translation.abs_diff_eq(translation,1e-6));
        assert!(!result[0].rotation.abs_diff_eq(
            local_pose_with_joint_deltas(&m,&layers,&[1,2])[0].rotation,1e-3));
        assert_eq!(result[1],base_pose[1]);
    }

    #[test]
    fn retargeted_clips_follow_and_overrides_bind_by_name() {
        let library = two_bone();
        // A part: different node order, an extra node, the same bone names.
        let mut part = two_bone();
        part.animations.clear();
        part.nodes.swap(0, 1);
        part.nodes[1].children = vec![0];
        part.nodes.push(SceneNode {
            name: "ribbon".into(),
            children: vec![],
            mesh: None,
            skin: None,
            rest: Trs { translation: Vec3::X, rotation: Quat::IDENTITY, scale: Vec3::ONE },
        });
        part.roots = vec![1, 2];
        let clip = retarget(&library, &library.animations[0], &part);
        assert_eq!(clip.channels[0].node, 1);
        let mut local = local_pose(&part, &[(&clip, 0.5, 1.)]);
        let expected = local_pose(&library, &[(&library.animations[0], 0.5, 1.)]);
        assert!(local[1].rotation.abs_diff_eq(expected[0].rotation, 1e-6));
        // Following copies rotation/translation of same-named nodes.
        let mut follower = local_pose(&part, &[]);
        follow(&part, &mut follower, &library, &expected);
        assert!(follower[1].rotation.abs_diff_eq(expected[0].rotation, 1e-6));
        assert_eq!(follower[2].translation, Vec3::X);
        // Procedural poses replace only the given components.
        let pose = crysirror_scene::components::NodePose {
            scale: Some([2., 2., 2.]),
            ..Default::default()
        };
        override_nodes(&part, &mut local, [("tip", &pose)]);
        assert_eq!(local[0].scale, Vec3::splat(2.));
        assert_eq!(local[0].translation, Vec3::Y);
        let global = global_pose(&part, &local);
        assert!(global[0].abs_diff_eq(global[1] * local[0].matrix(), 1e-5));
    }
}

/// Evaluate independent character poses on engine CPU workers. Results preserve
/// request order; hierarchy/blend evaluation within a character is unchanged.
pub fn poses_parallel(
    pool: &crysirror_tasks::TaskPool,
    requests: &[(std::sync::Arc<PbrModel>, Vec<Layer>)],
) -> anyhow::Result<Vec<Vec<Mat4>>> {
    let mut out = Vec::with_capacity(requests.len());
    let batch = pool.stats().workers.max(1) * 2;
    for chunk in requests.chunks(batch) {
        let jobs = chunk
            .iter()
            .map(|(model, layers)| {
                let model = model.clone();
                let layers = layers.clone();
                pool.spawn(move |cancel| {
                    cancel.check()?;
                    Ok(pose(&model, &layers))
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        for job in jobs {
            out.push(job.wait()?);
        }
    }
    Ok(out)
}

/// One character's local-pose request: model and its bound clip layers.
pub type LocalPoseRequest = (Arc<PbrModel>, Vec<PoseLayer<Arc<Clip>>>);

/// [`local_pose`] for independent characters on engine CPU workers; results
/// preserve request order.
pub fn local_poses_parallel(
    pool: &crysirror_tasks::TaskPool,
    requests: &[LocalPoseRequest],
) -> anyhow::Result<Vec<Vec<Trs>>> {
    local_poses_parallel_with_joint_deltas(pool, requests, &[])
}

/// As above, with the pre-blend composition indices for each request.
/// An empty list retains ordinary additive semantics for every request.
pub fn local_poses_parallel_with_joint_deltas(
    pool: &crysirror_tasks::TaskPool,
    requests: &[LocalPoseRequest],
    joint_deltas: &[Vec<usize>],
) -> anyhow::Result<Vec<Vec<Trs>>> {
    local_poses_parallel_with_joint_delta_mixes(pool, requests, joint_deltas, &[])
}

/// Parallel evaluation retaining the same nested mixes as the direct CPU pose.
pub fn local_poses_parallel_with_joint_delta_mixes(
    pool: &crysirror_tasks::TaskPool,
    requests: &[LocalPoseRequest],
    joint_deltas: &[Vec<usize>],
    mixes: &[Vec<(usize, [f32; 2])>],
) -> anyhow::Result<Vec<Vec<Trs>>> {
    local_poses_parallel_with_ordered_crossfades(pool, requests, joint_deltas, mixes, &[])
}

pub fn local_poses_parallel_with_ordered_crossfades(
    pool: &crysirror_tasks::TaskPool,
    requests: &[LocalPoseRequest],
    joint_deltas: &[Vec<usize>],
    mixes: &[Vec<(usize, [f32; 2])>],
    crossfades: &[Vec<(usize, f32)>],
) -> anyhow::Result<Vec<Vec<Trs>>> {
    anyhow::ensure!((joint_deltas.is_empty() || joint_deltas.len() == requests.len())
        && (mixes.is_empty() || mixes.len() == requests.len())
        && (crossfades.is_empty() || crossfades.len() == requests.len()), "pose request count mismatch");
    let mut out = Vec::with_capacity(requests.len());
    let batch = pool.stats().workers.max(1) * 2;
    for chunk in requests.chunks(batch) {
        let jobs = chunk
            .iter()
            .enumerate()
            .map(|(index, (model, layers))| {
                let offsets = joint_deltas.get(out.len() + index).cloned().unwrap_or_default();
                let mixes = mixes.get(out.len() + index).cloned().unwrap_or_default();
                let fades = crossfades.get(out.len() + index).cloned().unwrap_or_default();
                let model = model.clone();
                let layers = layers.clone();
                pool.spawn(move |cancel| {
                    cancel.check()?;
                    let bound: Vec<PoseLayer<&Clip>> = layers
                        .iter()
                        .map(|l| PoseLayer { clip: l.clip.as_ref(), time: l.time, weight: l.weight, looping: l.looping, layer: l.layer, additive: l.additive })
                        .collect();
                    Ok(local_pose_with_ordered_crossfades(&model, &bound, &offsets, &mixes, &fades))
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        for job in jobs {
            out.push(job.wait()?);
        }
    }
    Ok(out)
}
