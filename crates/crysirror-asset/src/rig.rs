// SPDX-License-Identifier: MPL-2.0
//! Data-driven joint rigs evaluated after the sampled local pose: driver
//! angles read from joint rotations, piecewise-cubic channel curves, driven
//! rotations and vectors, constant joint fields, hierarchy composition with
//! optional segment-scale compensation and blended position/rotation
//! constraints. A rig replaces glTF hierarchy composition for its joints;
//! other nodes keep glTF semantics under their (possibly rigged) parents.
//! Device-free.
//!
//! Joint state per rig joint is a local scale, rotation and translation and
//! a world record `{basis, translation, scale}`: `basis` is the composed
//! 3 × 3 without the joint's own scale. The palette matrix of a joint is
//! `[basis · diag(scale) | translation]`.
use crate::pbr::{PbrModel, Trs};
use anyhow::{Result, ensure};
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};

/// Tait-Bryan order `R = R_a · R_b · R_c` for the letters `abc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EulerOrder {
    Xyz,
    Xzy,
    Yxz,
    Yzx,
    Zxy,
    Zyx,
}
impl EulerOrder {
    fn axes(self) -> [usize; 3] {
        match self {
            Self::Xyz => [0, 1, 2],
            Self::Xzy => [0, 2, 1],
            Self::Yxz => [1, 0, 2],
            Self::Yzx => [1, 2, 0],
            Self::Zxy => [2, 0, 1],
            Self::Zyx => [2, 1, 0],
        }
    }
    /// Rotation for per-axis angles (`angles[0]` about X …).
    pub fn rotation(self, angles: [f32; 3]) -> Quat {
        let axis = |i: usize| match i {
            0 => Quat::from_rotation_x(angles[0]),
            1 => Quat::from_rotation_y(angles[1]),
            _ => Quat::from_rotation_z(angles[2]),
        };
        let [a, b, c] = self.axes();
        axis(a) * axis(b) * axis(c)
    }
    /// Per-axis angles of `q` in this order (inverse of [`Self::rotation`]
    /// away from gimbal lock).
    pub fn angles(self, q: Quat) -> [f32; 3] {
        let m = Mat3::from_quat(q);
        let e = |r: usize, c: usize| m.col(c)[r];
        let [a, b, c] = self.axes();
        let sign = if (b + 3 - a) % 3 == 1 { 1. } else { -1. };
        let mut out = [0.; 3];
        out[b] = (sign * e(a, c)).clamp(-1., 1.).asin();
        out[a] = (-sign * e(b, c)).atan2(e(c, c));
        out[c] = (-sign * e(a, b)).atan2(e(a, a));
        out
    }
}

/// A joint field written by constants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Field {
    Scale,
    Rotation,
    Translation,
}

/// One lane of a driven vector.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lane {
    Channel(usize),
    Constant(f32),
}

/// `channels[outputs[i]] = angle i of order.angles(conj(reference) · rotation(joint) · post)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub joint: usize,
    pub order: EulerOrder,
    pub reference: [f32; 4],
    pub post: [f32; 4],
    /// Output channel per axis X, Y, Z.
    pub outputs: [Option<usize>; 3],
}

/// Piecewise cubic `y = ((d·t + c)·t + b)·t + y0` of a clamped channel.
/// Segment `s` starts at `starts[s]` (ascending); the input clamps to
/// `[starts[0], end]` and `t` is measured from the segment start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub input: usize,
    pub output: usize,
    pub starts: Vec<f32>,
    pub end: f32,
    /// `[d, c, b, y0]` per segment.
    pub coefficients: Vec<[f32; 4]>,
    /// Add to the output channel instead of replacing it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub additive: bool,
}

/// `rotation(joint) = pre · order.rotation(inputs) · post`; absent inputs are 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrivenRotation {
    pub joint: usize,
    pub order: EulerOrder,
    pub inputs: [Option<usize>; 3],
    pub pre: [f32; 4],
    pub post: [f32; 4],
}

/// Scale or translation of `joint` from channels and constants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DrivenVector {
    pub joint: usize,
    pub field: Field,
    pub lanes: [Lane; 3],
}

/// A field value (`[x, y, z, w]`; vectors ignore `w`) or a copy of the
/// same field of another joint, applied in list order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constant {
    pub joint: usize,
    pub field: Field,
    pub value: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_from: Option<usize>,
}

/// World of `joint` from its local pose and `parent` (`None`: the rig
/// root, identity with unit scale). With `compensate_scale` the parent's
/// scale affects only the child's translation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub joint: usize,
    pub parent: Option<usize>,
    pub compensate_scale: bool,
}

/// Local translation of `joint` = world point `offset` of `source`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParentPosition {
    pub joint: usize,
    pub source: Option<usize>,
    pub offset: [f32; 3],
}

/// Weighted sum of source world positions, written to `joint`'s translation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointTarget {
    pub joint: usize,
    pub source: Option<usize>,
    pub weight: f32,
}

/// Contribution `weight · rotation(space world) · rotation(source local) · offset`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotationTarget {
    pub joint: usize,
    pub space: Option<usize>,
    pub source: usize,
    pub offset: [f32; 4],
    pub weight: f32,
}

/// The normalized target sum of `joint`, multiplied by `post`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RotationOutput {
    pub joint: usize,
    pub post: [f32; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Drivers(Vec<Driver>),
    Curves(Vec<Curve>),
    DrivenRotations(Vec<DrivenRotation>),
    DrivenVectors(Vec<DrivenVector>),
    Constants(Vec<Constant>),
    Hierarchy(Vec<Link>),
    ParentPositions(Vec<ParentPosition>),
    Points(Vec<PointTarget>),
    Rotations { targets: Vec<RotationTarget>, outputs: Vec<RotationOutput> },
}

/// A rig over model nodes `nodes[joint]`, with `channels` float channels
/// (zero at the start of every evaluation).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JointRig {
    pub nodes: Vec<usize>,
    /// Joints after `nodes` that exist only inside the rig (pivots),
    /// starting from the identity pose.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub internal_joints: usize,
    pub channels: usize,
    pub steps: Vec<Step>,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

#[derive(Clone, Copy)]
struct World {
    basis: Mat3,
    translation: Vec3,
    scale: Vec3,
}
const ROOT: World = World { basis: Mat3::IDENTITY, translation: Vec3::ZERO, scale: Vec3::ONE };

fn quat(v: [f32; 4]) -> Quat {
    Quat::from_xyzw(v[0], v[1], v[2], v[3])
}

/// Rotation of a 3 × 3 basis (Shepperd; exact for orthonormal input).
fn basis_rotation(m: Mat3) -> Quat {
    let e = |r: usize, c: usize| m.col(c)[r];
    let trace = e(0, 0) + e(1, 1) + e(2, 2);
    let v = if trace > 0. {
        let s = (trace + 1.).sqrt() * 2.;
        Vec4::new((e(2, 1) - e(1, 2)) / s, (e(0, 2) - e(2, 0)) / s, (e(1, 0) - e(0, 1)) / s, s / 4.)
    } else {
        let i = if e(0, 0) >= e(1, 1) && e(0, 0) >= e(2, 2) { 0 } else if e(1, 1) >= e(2, 2) { 1 } else { 2 };
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let s = (1. + e(i, i) - e(j, j) - e(k, k)).max(0.).sqrt() * 2.;
        let mut q = [0.; 4];
        q[i] = s / 4.;
        q[j] = (e(j, i) + e(i, j)) / s;
        q[k] = (e(k, i) + e(i, k)) / s;
        q[3] = (e(k, j) - e(j, k)) / s;
        Vec4::from_array(q)
    };
    Quat::from_vec4(v)
}

impl Curve {
    pub fn evaluate(&self, x: f32) -> f32 {
        let x = x.clamp(self.starts[0], self.end.max(self.starts[0]));
        let segment = self.starts[1..].iter().take_while(|s| **s <= x).count();
        let [d, c, b, y] = self.coefficients[segment];
        let t = x - self.starts[segment];
        ((d * t + c) * t + b) * t + y
    }
}

impl JointRig {
    pub fn validate(&self, node_count: usize) -> Result<()> {
        let joints = self.nodes.len() + self.internal_joints;
        ensure!(self.internal_joints <= 4096, "joint rig internal joint count");
        ensure!(self.nodes.iter().all(|n| *n < node_count), "joint rig node out of range");
        let joint = |j: usize| -> Result<()> { ensure!(j < joints, "joint rig joint {j} out of range"); Ok(()) };
        let parent = |j: Option<usize>| j.map_or(Ok(()), joint);
        let channel = |c: usize| -> Result<()> { ensure!(c < self.channels, "joint rig channel {c} out of range"); Ok(()) };
        for step in &self.steps {
            match step {
                Step::Drivers(v) => for d in v { joint(d.joint)?; d.outputs.iter().flatten().try_for_each(|c| channel(*c))?; },
                Step::Curves(v) => for c in v {
                    channel(c.input)?; channel(c.output)?;
                    ensure!(!c.starts.is_empty() && c.coefficients.len() == c.starts.len()
                        && c.starts.windows(2).all(|w| w[0] <= w[1]) && c.starts.iter().chain([&c.end]).all(|v| v.is_finite()),
                        "joint rig curve segments");
                },
                Step::DrivenRotations(v) => for d in v { joint(d.joint)?; d.inputs.iter().flatten().try_for_each(|c| channel(*c))?; },
                Step::DrivenVectors(v) => for d in v {
                    joint(d.joint)?;
                    ensure!(d.field != Field::Rotation, "joint rig driven vector targets a rotation");
                    for lane in d.lanes { if let Lane::Channel(c) = lane { channel(c)?; } }
                },
                Step::Constants(v) => for c in v { joint(c.joint)?; c.copy_from.map_or(Ok(()), joint)?; },
                Step::Hierarchy(v) => for l in v { joint(l.joint)?; parent(l.parent)?; },
                Step::ParentPositions(v) => for p in v { joint(p.joint)?; parent(p.source)?; },
                Step::Points(v) => for p in v { joint(p.joint)?; parent(p.source)?; },
                Step::Rotations { targets, outputs } => {
                    for t in targets { joint(t.joint)?; joint(t.source)?; parent(t.space)?; }
                    for o in outputs { joint(o.joint)?; }
                }
            }
        }
        Ok(())
    }

    /// Run the rig on the local pose of the model nodes; returns the
    /// palette-space world matrix of each node-backed rig joint that a
    /// hierarchy step composed (`None` for the others).
    pub fn evaluate(&self, local: &[Trs]) -> Vec<Option<Mat4>> {
        let n = self.nodes.len() + self.internal_joints;
        let identity = Trs { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };
        let mut pose: Vec<Trs> = self.nodes.iter().map(|&i| local.get(i).copied().unwrap_or(identity))
            .chain(std::iter::repeat_n(identity, self.internal_joints)).collect();
        let mut world: Vec<Option<World>> = vec![None; n];
        let mut channels = vec![0f32; self.channels];
        let get = |world: &[Option<World>], j: Option<usize>| j.map_or(ROOT, |j| world[j].unwrap_or(ROOT));
        for step in &self.steps {
            match step {
                Step::Drivers(v) => for d in v {
                    let q = quat(d.reference).conjugate() * pose[d.joint].rotation * quat(d.post);
                    let angles = d.order.angles(q);
                    for (axis, out) in d.outputs.iter().enumerate() {
                        if let Some(c) = out { channels[*c] = angles[axis]; }
                    }
                },
                Step::Curves(v) => for c in v {
                    let y = c.evaluate(channels[c.input]);
                    if c.additive { channels[c.output] += y } else { channels[c.output] = y }
                },
                Step::DrivenRotations(v) => for d in v {
                    let angles = d.inputs.map(|c| c.map_or(0., |c| channels[c]));
                    pose[d.joint].rotation = quat(d.pre) * d.order.rotation(angles) * quat(d.post);
                },
                Step::DrivenVectors(v) => for d in v {
                    let value = Vec3::from_array(d.lanes.map(|l| match l { Lane::Channel(c) => channels[c], Lane::Constant(v) => v }));
                    match d.field {
                        Field::Scale => pose[d.joint].scale = value,
                        _ => pose[d.joint].translation = value,
                    }
                },
                Step::Constants(v) => for c in v {
                    if let Some(source) = c.copy_from {
                        let s = pose[source];
                        match c.field {
                            Field::Scale => pose[c.joint].scale = s.scale,
                            Field::Rotation => pose[c.joint].rotation = s.rotation,
                            Field::Translation => pose[c.joint].translation = s.translation,
                        }
                        continue;
                    }
                    match c.field {
                        Field::Scale => pose[c.joint].scale = Vec3::new(c.value[0], c.value[1], c.value[2]),
                        Field::Rotation => pose[c.joint].rotation = quat(c.value),
                        Field::Translation => pose[c.joint].translation = Vec3::new(c.value[0], c.value[1], c.value[2]),
                    }
                },
                Step::Hierarchy(v) => for l in v {
                    let p = get(&world, l.parent);
                    let local = pose[l.joint];
                    let rotation = Mat3::from_quat(local.rotation);
                    let basis = if l.compensate_scale { p.basis * rotation } else { p.basis * Mat3::from_diagonal(p.scale) * rotation };
                    world[l.joint] = Some(World {
                        basis,
                        translation: p.translation + p.basis * (p.scale * local.translation),
                        scale: local.scale,
                    });
                },
                Step::ParentPositions(v) => for p in v {
                    let s = get(&world, p.source);
                    pose[p.joint].translation = s.translation + s.basis * (s.scale * Vec3::from_array(p.offset));
                },
                Step::Points(v) => {
                    let mut sums: Vec<(usize, Vec3)> = Vec::new();
                    for p in v {
                        let value = get(&world, p.source).translation * p.weight;
                        match sums.iter_mut().find(|(j, _)| *j == p.joint) {
                            Some((_, s)) => *s += value,
                            None => sums.push((p.joint, value)),
                        }
                    }
                    for (j, s) in sums { pose[j].translation = s; }
                }
                Step::Rotations { targets, outputs } => {
                    let mut sums: Vec<(usize, Vec4)> = Vec::new();
                    for t in targets {
                        let q = basis_rotation(get(&world, t.space).basis) * pose[t.source].rotation * quat(t.offset);
                        let value = Vec4::from(q) * t.weight;
                        match sums.iter_mut().find(|(j, _)| *j == t.joint) {
                            Some((_, s)) => *s += value,
                            None => sums.push((t.joint, value)),
                        }
                    }
                    for o in outputs {
                        if let Some((_, s)) = sums.iter().find(|(j, _)| *j == o.joint) && s.length_squared() > 0. {
                            pose[o.joint].rotation = Quat::from_vec4(s.normalize()) * quat(o.post);
                        }
                    }
                }
            }
        }
        world.iter().take(self.nodes.len()).map(|w| w.map(|w| {
            let m = w.basis * Mat3::from_diagonal(w.scale);
            Mat4::from_cols(m.x_axis.extend(0.), m.y_axis.extend(0.), m.z_axis.extend(0.), w.translation.extend(1.))
        })).collect()
    }
}

/// Global node matrices with `rig` composing its joints; other nodes use
/// glTF composition under their parents' final matrices.
pub fn global_pose(model: &PbrModel, rig: &JointRig, local: &[Trs]) -> Vec<Mat4> {
    let mut by_node = vec![None; local.len()];
    for (joint, matrix) in rig.evaluate(local).into_iter().enumerate() {
        if let Some(slot) = by_node.get_mut(rig.nodes[joint]) { *slot = matrix; }
    }
    let mut global = vec![Mat4::IDENTITY; local.len()];
    let mut stack: Vec<(usize, Mat4)> = model.roots.iter().map(|r| (*r, Mat4::IDENTITY)).collect();
    let mut guard = 0;
    while let Some((n, parent)) = stack.pop() {
        guard += 1;
        if guard > 100_000 || n >= local.len() {
            break;
        }
        let g = by_node[n].unwrap_or_else(|| parent * local[n].matrix());
        global[n] = g;
        for c in &model.nodes[n].children {
            stack.push((*c, g));
        }
    }
    global
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn euler_angles_invert_rotation_in_every_order() {
        for order in [EulerOrder::Xyz, EulerOrder::Xzy, EulerOrder::Yxz, EulerOrder::Yzx, EulerOrder::Zxy, EulerOrder::Zyx] {
            let angles = [0.3, -0.7, 1.1];
            let back = order.angles(order.rotation(angles));
            for (a, b) in angles.iter().zip(back) { assert!((a - b).abs() < 1e-5, "{order:?} {angles:?} {back:?}"); }
        }
    }

    #[test]
    fn compensated_child_keeps_its_own_scale_but_moves_with_parent_scale() {
        let rig = JointRig {
            nodes: vec![0, 1],
            internal_joints: 0,
            channels: 0,
            steps: vec![Step::Hierarchy(vec![
                Link { joint: 0, parent: None, compensate_scale: true },
                Link { joint: 1, parent: Some(0), compensate_scale: true },
            ])],
        };
        let trs = |t: Vec3, s: Vec3| Trs { translation: t, rotation: Quat::IDENTITY, scale: s };
        let out = rig.evaluate(&[trs(Vec3::ZERO, Vec3::splat(2.)), trs(Vec3::X, Vec3::ONE)]);
        let child = out[1].unwrap();
        assert!(child.w_axis.truncate().abs_diff_eq(Vec3::X * 2., 1e-6));
        assert!(child.x_axis.truncate().abs_diff_eq(Vec3::X, 1e-6));
        let inherit = JointRig { steps: vec![Step::Hierarchy(vec![
            Link { joint: 0, parent: None, compensate_scale: true },
            Link { joint: 1, parent: Some(0), compensate_scale: false },
        ])], ..rig };
        let child = inherit.evaluate(&[trs(Vec3::ZERO, Vec3::splat(2.)), trs(Vec3::X, Vec3::ONE)])[1].unwrap();
        assert!(child.x_axis.truncate().abs_diff_eq(Vec3::X * 2., 1e-6));
    }

    #[test]
    fn curves_clamp_and_pick_segments() {
        let c = Curve { input: 0, output: 1, starts: vec![0., 1.], end: 2., coefficients: vec![[0., 0., 1., 0.], [0., 0., 0., 5.]], additive: false };
        assert_eq!(c.evaluate(-1.), 0.);
        assert_eq!(c.evaluate(0.5), 0.5);
        assert_eq!(c.evaluate(1.5), 5.);
        assert_eq!(c.evaluate(9.), 5.);
    }
}
