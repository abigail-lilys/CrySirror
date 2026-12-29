// SPDX-License-Identifier: MPL-2.0
//! Six-axis joint: every axis of the frame is locked, free or limited, with
//! an optional spring at the limit and an optional drive.
use crate::{shapes::*, BodyHandle, JointHandle, Motor, PhysicsWorld, Pose};
use anyhow::{ensure, Result};
use glam::{Quat, Vec3};
use rapier3d::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum AxisMotion {
    #[default]
    Locked,
    Free,
    /// `spring` is `[stiffness, damping]`; without one the limit is rigid.
    Limited { range: [f32; 2], spring: Option<[f32; 2]> },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisDrive {
    pub motor: Motor,
    /// Stiffness and damping scale with the driven mass.
    pub acceleration: bool,
}

/// Axes are the frames' X, Y, Z translations, then rotations about X, Y, Z.
/// Coordinates are those of the second frame seen from the first.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisJoint {
    pub frames: [Pose; 2],
    pub motion: [AxisMotion; 6],
    pub drives: [Option<AxisDrive>; 6],
    /// Limited translations bound one distance, by the first one's range.
    /// A rigid range has no lower bound then.
    pub radial: bool,
    /// Limited rotations about Y and Z bound one swing angle.
    pub cone: bool,
    pub contacts_enabled: bool,
}

impl Default for AxisJoint {
    fn default() -> Self {
        Self {
            frames: [Pose::default(); 2],
            motion: Default::default(),
            drives: [None; 6],
            radial: false,
            cone: false,
            contacts_enabled: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AxisJointState {
    /// Metres and radians.
    pub position: [f32; 6],
    pub velocity: [f32; 6],
}

pub(crate) struct Kept {
    desc: AxisJoint,
    /// World force of a sprung distance on the first body in the last step.
    pull: Vec3,
}

const AXES: [JointAxis; 6] =
    [JointAxis::LinX, JointAxis::LinY, JointAxis::LinZ, JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ];

fn mask(axes: impl Iterator<Item = usize>) -> JointAxesMask {
    axes.fold(JointAxesMask::empty(), |m, i| m | JointAxesMask::from(AXES[i]))
}

impl AxisJoint {
    fn validate(&self) -> Result<()> {
        for frame in self.frames {
            validate_pose(frame)?;
        }
        for motion in self.motion {
            if let AxisMotion::Limited { range: [lo, hi], spring } = motion {
                ensure!(lo.is_finite() && hi.is_finite() && lo <= hi, "invalid joint limits");
                ensure!(spring.unwrap_or_default().iter().all(|v| v.is_finite() && *v >= 0.), "invalid joint limit spring");
            }
        }
        for AxisDrive { motor: m, .. } in self.drives.into_iter().flatten() {
            ensure!(
                m.target_position.is_finite() && m.target_velocity.is_finite() && m.stiffness.is_finite() && m.damping.is_finite()
                    && m.stiffness >= 0. && m.damping >= 0. && m.max_force >= 0.,
                "invalid joint motor"
            );
        }
        Ok(())
    }

    fn limited(&self, axes: std::ops::Range<usize>) -> impl Iterator<Item = usize> + '_ {
        axes.filter(|&i| matches!(self.motion[i], AxisMotion::Limited { .. }))
    }

    /// Translations that share one distance. The solver cannot drive an axis
    /// of such a group, so a drive leaves the axes with their own ranges.
    fn coupled(&self) -> Vec<usize> {
        let axes: Vec<usize> = self.limited(0..3).collect();
        if self.radial && axes.len() > 1 && axes.iter().all(|&i| self.drives[i].is_none()) { axes } else { Vec::new() }
    }

    fn soft(&self) -> bool {
        self.motion.iter().any(|m| matches!(m, AxisMotion::Limited { spring: Some(_), .. }))
    }

    /// The solver's joint for the bodies' current coordinates: a sprung
    /// limit acts only while it is exceeded.
    fn native(&self, at: [f32; 6]) -> GenericJoint {
        let mut data = GenericJoint::new(mask((0..6).filter(|&i| self.motion[i] == AxisMotion::Locked)));
        data.set_local_frame1(iso(self.frames[0])).set_local_frame2(iso(self.frames[1]));
        data.set_contacts_enabled(self.contacts_enabled);
        for (i, drive) in self.drives.iter().enumerate() {
            if let Some(AxisDrive { motor: m, acceleration }) = drive {
                data.set_motor_model(AXES[i], if *acceleration { MotorModel::AccelerationBased } else { MotorModel::ForceBased });
                data.set_motor(AXES[i], m.target_position, m.target_velocity, m.stiffness, m.damping);
                data.set_motor_max_force(AXES[i], m.max_force);
            }
        }
        let coupled = self.coupled();
        for i in self.limited(0..6) {
            let AxisMotion::Limited { range, spring } = self.motion[i] else { continue };
            let radial = coupled.contains(&i);
            let Some([stiffness, damping]) = spring else {
                if !radial || i == coupled[0] {
                    data.set_limits(AXES[i], range);
                }
                continue;
            };
            // A sprung distance is `pull_axis_joint`'s.
            let target = at[i].clamp(range[0], range[1]);
            if target != at[i] && !radial {
                data.set_motor_model(AXES[i], MotorModel::ForceBased);
                data.set_motor(AXES[i], target, 0., stiffness, damping);
                data.set_motor_max_force(AXES[i], f32::MAX);
            }
        }
        let swing: Vec<usize> = self.limited(4..6).collect();
        let rigid_cone = self.cone
            && swing.len() == 2
            && swing.iter().all(|&i| self.drives[i].is_none() && matches!(self.motion[i], AxisMotion::Limited { spring: None, .. }));
        data.coupled_axes = mask(coupled.into_iter().chain(swing.into_iter().filter(|_| rigid_cone)));
        data
    }
}

fn angle(q: Quat, axis: usize) -> f32 {
    let q = if q.w < 0. { -q } else { q };
    2. * [q.x, q.y, q.z][axis].atan2(q.w)
}

impl PhysicsWorld {
    pub fn create_axis_joint(&mut self, a: BodyHandle, b: BodyHandle, desc: &AxisJoint) -> Result<JointHandle> {
        desc.validate()?;
        let (a, b) = (self.native_handle(a)?, self.native_handle(b)?);
        ensure!(a != b, "self joint is invalid");
        self.pending_changes = true;
        let h = self.impulse_joints.insert(a, b, desc.native([0.; 6]), true);
        self.joint_bodies.insert(h, (a, b));
        self.axis_joints.insert(h, Kept { desc: *desc, pull: Vec3::ZERO });
        let at = self.axis_state(h).position;
        self.impulse_joints.get_mut(h).unwrap().data = desc.native(at);
        let (index, generation) = h.into_raw_parts();
        Ok(JointHandle { client: self.client, world: self.nonce, index, generation })
    }

    /// Replaces the description, waking both bodies when it changed.
    pub fn update_axis_joint(&mut self, h: JointHandle, desc: &AxisJoint) -> Result<()> {
        let h = self.native_joint(h)?;
        if self.axis_joints.get(&h).is_some_and(|k| k.desc == *desc) {
            return Ok(());
        }
        desc.validate()?;
        self.axis_joints.insert(h, Kept { desc: *desc, pull: Vec3::ZERO });
        let at = self.axis_state(h).position;
        self.impulse_joints.get_mut(h).unwrap().data = desc.native(at);
        self.pending_changes = true;
        let (a, b) = self.joint_bodies[&h];
        self.bodies[a].wake_up(true);
        self.bodies[b].wake_up(true);
        Ok(())
    }

    fn axis_state(&self, h: ImpulseJointHandle) -> AxisJointState {
        let Some(Kept { desc, .. }) = self.axis_joints.get(&h) else { return AxisJointState::default() };
        let (a, b) = self.joint_bodies[&h];
        let world = |body: RigidBodyHandle, frame: Pose| {
            let p = pose(self.bodies[body].position());
            Pose { translation: p.translation + p.rotation * frame.translation, rotation: p.rotation * frame.rotation }
        };
        let (fa, fb) = (world(a, desc.frames[0]), world(b, desc.frames[1]));
        let back = fa.rotation.inverse();
        let linear = back * (fb.translation - fa.translation);
        let turn = (back * fb.rotation).normalize();
        // Measured at the second anchor, in the first body's moving frame.
        let at = |body: RigidBodyHandle| vec3(self.bodies[body].velocity_at_point(&point(fb.translation)));
        let velocity = back * (at(b) - at(a));
        let spin = back * (vec3(*self.bodies[b].angvel()) - vec3(*self.bodies[a].angvel()));
        AxisJointState {
            position: [linear.x, linear.y, linear.z, angle(turn, 0), angle(turn, 1), angle(turn, 2)],
            velocity: [velocity.x, velocity.y, velocity.z, spin.x, spin.y, spin.z],
        }
    }

    pub fn axis_joint_state(&self, h: JointHandle) -> Result<AxisJointState> {
        Ok(self.axis_state(self.native_joint(h)?))
    }

    /// Per-axis motor efforts on the second body, excluding limit and lock
    /// impulses. As in joint_reaction, the solver retains its last substep.
    pub fn axis_motor_efforts(&self, h: JointHandle) -> Result<[f32; 6]> {
        let h = self.native_joint(h)?;
        let data = &self.impulse_joints.get(h).unwrap().data;
        // Rapier 0.22's one- and two-body rows both *subtract* the
        // signed impulse from body 2 (Joint*BodyConstraint::solve_generic).
        let scale = -(self.integration.num_solver_iterations.get() as f32) / self.integration.dt;
        Ok(std::array::from_fn(|i| {
            if data.motor_axes.contains(JointAxesMask::from(AXES[i])) {
                data.motors[i].impulse * scale
            } else {
                0.
            }
        }))
    }

    /// World force and torque the joint put on its first body in the last step.
    pub fn joint_reaction(&self, h: JointHandle) -> Result<(Vec3, Vec3)> {
        let h = self.native_joint(h)?;
        let joint = &self.impulse_joints.get(h).unwrap();
        let (a, _) = self.joint_bodies[&h];
        let data = &joint.data;
        let axis = |i: usize| {
            let bit = JointAxesMask::from(AXES[i]);
            let mut sum = if data.locked_axes.contains(bit) { joint.impulses[i] } else { 0. };
            if data.limit_axes.contains(bit) {
                sum += data.limits[i].impulse;
            }
            if data.motor_axes.contains(bit) {
                sum += data.motors[i].impulse;
            }
            sum
        };
        let mut linear = Vec3::new(axis(0), axis(1), axis(2));
        let angular = Vec3::new(axis(3), axis(4), axis(5));
        let mut pull = Vec3::ZERO;
        if let Some(kept) = self.axis_joints.get(&h) {
            pull = kept.pull;
            let coupled = kept.desc.coupled();
            if let Some(&first) = coupled.first() {
                // One row along the line between the anchors.
                let at = self.axis_state(h).position;
                let mut along = Vec3::ZERO;
                coupled.iter().for_each(|&i| along[i] = at[i]);
                let row = std::mem::take(&mut linear[first]);
                linear += along.normalize_or_zero() * row;
            }
        }
        let rotation = pose(self.bodies[a].position()).rotation * pose(&data.local_frame1).rotation;
        // The rows hold the impulse of the last of the solver's substeps, and
        // act on the second body.
        let scale = -(self.integration.num_solver_iterations.get() as f32) / self.integration.dt;
        Ok((rotation * linear * scale + pull, rotation * angular * scale))
    }

    /// Re-evaluate sprung limits at the poses this step starts from.
    pub(crate) fn refresh_axis_joints(&mut self) {
        let soft: Vec<_> = self.axis_joints.iter().filter(|(_, k)| k.desc.soft()).map(|(&h, k)| (h, k.desc)).collect();
        for (h, desc) in soft {
            let (a, b) = self.joint_bodies[&h];
            let idle = |b: &RigidBody| !b.is_dynamic() || b.is_sleeping() || !b.is_enabled();
            if idle(&self.bodies[a]) && idle(&self.bodies[b]) {
                continue;
            }
            let state = self.axis_state(h);
            let data = desc.native(state.position);
            if let Some(joint) = self.impulse_joints.get_mut(h) {
                joint.data = data;
            }
            let pull = self.pull_axis_joint((a, b), &desc, &state);
            if let Some(kept) = self.axis_joints.get_mut(&h) {
                kept.pull = pull;
            }
        }
    }

    /// Semi-implicit spring along the line between the anchors, while their
    /// distance is out of range. Returns the force on the first body.
    fn pull_axis_joint(&mut self, (a, b): (RigidBodyHandle, RigidBodyHandle), desc: &AxisJoint, state: &AxisJointState) -> Vec3 {
        let coupled = desc.coupled();
        let Some(&first) = coupled.first() else { return Vec3::ZERO };
        let AxisMotion::Limited { range, spring: Some([stiffness, damping]) } = desc.motion[first] else { return Vec3::ZERO };
        let (mut offset, mut velocity) = (Vec3::ZERO, Vec3::ZERO);
        for &i in &coupled {
            offset[i] = state.position[i];
            velocity[i] = state.velocity[i];
        }
        let distance = offset.length();
        let excess = distance - distance.clamp(range[0], range[1]);
        if excess == 0. || distance < 1e-6 {
            return Vec3::ZERO;
        }
        let from = pose(self.bodies[a].position());
        let along = from.rotation * desc.frames[0].rotation * (offset / distance);
        let speed = velocity.dot(offset / distance);
        let anchor = |body: RigidBodyHandle, frame: Pose| {
            let p = pose(self.bodies[body].position());
            p.translation + p.rotation * frame.translation
        };
        let at = [anchor(a, desc.frames[0]), anchor(b, desc.frames[1])];
        let inverse_mass: f32 = [(a, at[0]), (b, at[1])]
            .into_iter()
            .filter(|(h, _)| self.bodies[*h].is_dynamic())
            .map(|(h, p)| {
                let props = self.bodies[h].mass_properties();
                let arm = (p - vec3(props.world_com.coords)).cross(along);
                let turn = props.effective_world_inv_inertia_sqrt * vector(arm);
                along.dot(vec3(props.effective_inv_mass) * along) + turn.norm_squared()
            })
            .sum();
        let dt = self.integration.dt;
        let force = (stiffness * (excess + speed * dt) + damping * speed) / (1. + dt * (damping + stiffness * dt) * inverse_mass);
        let force = along * force;
        for (h, p, push) in [(a, at[0], force), (b, at[1], -force)] {
            if self.bodies[h].is_dynamic() {
                self.bodies[h].apply_impulse_at_point(vector(push * dt), point(p), true);
            }
        }
        force
    }
}
