// SPDX-License-Identifier: MPL-2.0
//! ArticulationBody (2020.1–6000.7): bodies of the shared simulation tied to
//! their parent link by a six-axis joint, plus analytical reduced-space
//! Jacobian, generalized gravity/Coriolis/drive force queries and anchor matching.
use super::*;
use crate::managed::Value as Field;
use crate::native::{bind::{on, props}, math::{boolean, deref, f32_arg, put}, world::{ARTICULATION, Kind, World}};
use crysirror_dotnet::clr::Value;

mod acceleration;
mod inverse;
mod modern;
pub(super) use acceleration::{StepState, publish_step, velocities};
#[cfg(test)]
mod lts_tests;

pub(super) const BODY: &str = "UnityEngine.ArticulationBody";

/// Links of the articulation `id` belongs to, parents first.
fn links(w: &World, id: i32) -> R<Vec<i32>> {
    let mut root = id;
    while let Some(parent) = joints::parent_link(w, w.owner(root)?)? {
        root = parent;
    }
    let mut out = Vec::new();
    let mut stack = vec![w.transform_of(w.owner(root)?)?];
    while let Some(tr) = stack.pop() {
        let t = w.tr(tr)?;
        out.extend(w.go(t.go)?.components.iter().copied().filter(|c| w.objects.get(c).is_some_and(|o| o.class == ARTICULATION)));
        stack.extend(t.children.iter().rev());
    }
    Ok(out)
}

fn is_root(w: &World, id: i32) -> R<bool> {
    Ok(joints::parent_link(w, w.owner(id)?)?.is_none())
}

fn freedoms(e: &Engine, id: i32) -> R<Vec<usize>> {
    if is_root(&*e.world()?, id)? {
        return Ok(Vec::new());
    }
    props::with_fields(e, id, |f, _| joints::freedoms(f))
}

/// Joint positions or velocities along the freedoms of `id`.
fn read(e: &Engine, vm: &mut Runtime, id: i32, velocity: bool) -> R<Vec<f32>> {
    let axes = freedoms(e, id)?;
    if axes.is_empty() {
        return Ok(Vec::new());
    }
    joints::with_joints(e, vm, |sim| {
        let Some(l) = sim.joints.get(&id) else { return Ok(vec![0.; axes.len()]) };
        let state = sim.world.axis_joint_state(l.joint).map_err(anyhow_err)?;
        let from = if velocity { state.velocity } else { state.position };
        Ok(axes.iter().map(|&i| from[i]).collect())
    })
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Position,
    Velocity,
    Force,
}

fn write(e: &Engine, vm: &mut Runtime, id: i32, what: What, values: &[f32]) -> R<()> {
    let axes = freedoms(e, id)?;
    if axes.is_empty() || !values.iter().all(|v| v.is_finite()) {
        return Ok(());
    }
    let moved = joints::with_joints(e, vm, |sim| {
        let Some(l) = sim.joints.get(&id) else { return Ok(None) };
        let ([own, parent], [frame, base]) = (l.ends, l.frames);
        let at = |h| sim.world.state(h).map_err(anyhow_err);
        let (own_state, parent_state) = (at(own)?, at(parent)?);
        let from = joints::compose(parent_state.pose, base);
        let (mut linear, mut angular) = (Vec3::ZERO, Vec3::ZERO);
        for (&axis, &v) in axes.iter().zip(values) {
            if axis < 3 { linear[axis] = v } else { angular[axis - 3] = v }
        }
        match what {
            What::Position => {
                let turn = angular.to_array();
                // Each angle is 2·atan2(qᵢ, qw), as they are read.
                let half = Vec3::from(turn.map(|a| (a * 0.5).clamp(-1.57, 1.57).tan()));
                let rotation = glam::Quat::from_xyzw(half.x, half.y, half.z, 1.).normalize();
                let pose = joints::compose(joints::compose(from, Pose { translation: linear, rotation }), joints::inverse(frame));
                let transform = sim.bodies[&id].transform;
                Ok(Some((transform, pose)))
            }
            What::Velocity => {
                let spin = parent_state.angular_velocity + from.rotation * angular;
                let arm = own_state.pose.translation - from.translation;
                let speed = sim.world.point_velocity(parent, from.translation).map_err(anyhow_err)? + from.rotation * linear + spin.cross(arm);
                sim.world.set_velocity(own, speed, spin, true).map_err(anyhow_err)?;
                Ok(None)
            }
            What::Force => {
                let other = sim.bodies.iter().find(|(_, b)| b.handle == parent).map(|(&id, _)| id);
                for (body, sign) in [(Some(id), 1.), (other, -1.)] {
                    let Some(body) = body else { continue };
                    for (vector, torque) in [(from.rotation * linear, false), (from.rotation * angular, true)] {
                        if vector != Vec3::ZERO {
                            sim.pending.push((body, Effort { vector: vector * sign, mode: 0, torque, position: (!torque).then_some(from.translation) }));
                        }
                    }
                }
                sim.world.wake(own).map_err(anyhow_err)?;
                Ok(None)
            }
        }
    })?;
    // Child links follow with their transforms.
    if let Some((tr, pose)) = moved {
        let mut w = e.world()?;
        w.set_world_position(tr, pose.translation)?;
        w.set_world_rotation(tr, pose.rotation)?;
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 1) {
        return;
    }
    use props::P;
    props::table(vm, e, BODY, &[
        ("jointType", "m_ArticulationJointType", P::Int(0)),
        ("anchorPosition", "m_AnchorPosition", P::Vec3([0.; 3])),
        ("anchorRotation", "m_AnchorRotation", P::Quat),
        ("parentAnchorPosition", "m_ParentAnchorPosition", P::Vec3([0.; 3])),
        ("parentAnchorRotation", "m_ParentAnchorRotation", P::Quat),
        ("computeParentAnchor", "m_ComputeParentAnchor", P::Bool(true)),
        ("matchAnchors", "m_MatchAnchors", P::Bool(true)),
        ("linearLockX", "m_LinearX", P::Int(0)),
        ("linearLockY", "m_LinearY", P::Int(0)),
        ("linearLockZ", "m_LinearZ", P::Int(0)),
        ("swingYLock", "m_SwingY", P::Int(0)),
        ("swingZLock", "m_SwingZ", P::Int(0)),
        ("twistLock", "m_Twist", P::Int(0)),
        ("immovable", "m_Immovable", P::Bool(false)),
        ("useGravity", "m_UseGravity", P::Bool(true)),
        ("mass", "m_Mass", P::Float(1.)),
        ("linearDamping", "m_LinearDamping", P::Float(0.05)),
        ("angularDamping", "m_AngularDamping", P::Float(0.05)),
        ("jointFriction", "m_JointFriction", P::Float(0.05)),
        ("collisionDetectionMode", "m_CollisionDetectionMode", P::Int(0)),
        ("automaticCenterOfMass", "m_ImplicitCom", P::Bool(true)),
        ("automaticInertiaTensor", "m_ImplicitTensor", P::Bool(true)),
        // Solver settings, kept for the script.
        ("sleepThreshold", "m_SleepThreshold", P::Float(0.005)),
        ("solverIterations", "m_SolverIterations", P::Int(6)),
        ("solverVelocityIterations", "m_SolverVelocityIterations", P::Int(1)),
        ("maxAngularVelocity", "m_MaxAngularVelocity", P::Float(50.)),
        ("maxLinearVelocity", "m_MaxLinearVelocity", P::Float(1e16)),
        ("maxJointVelocity", "m_MaxJointVelocity", P::Float(100.)),
        ("maxDepenetrationVelocity", "m_MaxDepenetrationVelocity", P::Float(10.)),
    ]);
    // Both act on a body of the shared simulation, by component.
    for (name, arity) in [
        ("AddForce_Injected", 2), ("AddRelativeForce_Injected", 2), ("AddTorque_Injected", 2), ("AddRelativeTorque_Injected", 2),
        ("GetAccumulatedForce_Injected", 2), ("GetAccumulatedTorque_Injected", 2),
        ("AddForceAtPosition_Injected", 3), ("Sleep", 0), ("WakeUp", 0), ("IsSleeping", 0),
        ("GetPointVelocity_Injected", 2), ("GetRelativePointVelocity_Injected", 2), ("ResetCenterOfMass", 0), ("ResetInertiaTensor", 0),
        ("get_velocity_Injected", 1), ("set_velocity_Injected", 1), ("get_angularVelocity_Injected", 1), ("set_angularVelocity_Injected", 1),
        ("get_worldCenterOfMass_Injected", 1), ("get_centerOfMass_Injected", 1), ("set_centerOfMass_Injected", 1),
        ("get_inertiaTensor_Injected", 1), ("set_inertiaTensor_Injected", 1),
        ("get_inertiaTensorRotation_Injected", 1), ("set_inertiaTensorRotation_Injected", 1),
    ] {
        let Some(call) = crate::native::bind::generated_wrappers::shared(vm, e, OWNER, name, arity, false) else { continue };
        if name.starts_with("Add") {
            // Before 2021.1 there is no force mode argument.
            let plain = call.clone();
            on(vm, e, BODY, &[name], arity - 1, false, move |_, vm, a| {
                let mut args = a.to_vec();
                args.push(Value::I32(0));
                plain(vm, &args)
            });
        }
        on(vm, e, BODY, &[name], arity, false, move |_, vm, a| call(vm, a));
    }
    on(vm, e, BODY, &["GetClosestPoint_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let p = e.layouts.vec3(vm, &a[1])?;
        let (closest, _) = access(e, vm, id, |w, b, _| w.closest_collider_bounds(b.handle, p).map_err(anyhow_err))?;
        e.layouts.put_vec3(vm, &a[2], closest)?;
        Ok(None)
    });
    on(vm, e, BODY, &["TeleportRoot_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (p, q) = (e.layouts.vec3(vm, &a[1])?, e.layouts.quat(vm, &a[2])?.normalize());
        let mut w = e.world()?;
        if is_root(&w, id)? {
            let tr = { let go = w.owner(id)?; w.transform_of(go)? };
            w.set_world_position(tr, p)?;
            w.set_world_rotation(tr, q)?;
        }
        Ok(None)
    });
    on(vm, e, BODY, &["get_isRoot"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        Ok(boolean(is_root(&w, id)?))
    });
    on(vm, e, BODY, &["get_index"], 0, false, |e, _, a| {
        let w = e.world()?;
        let id = w.id(&a[0])?;
        Ok(Some(Value::I32(links(&w, id)?.iter().position(|&l| l == id).map_or(-1, |i| i as i32))))
    });
    on(vm, e, BODY, &["get_dofCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(freedoms(e, id)?.len() as i32)))
    });
    reduced(vm, e);
    drives(vm, e);
    dynamics_queries(vm, e);
    acceleration::install(vm, e);
    inverse::install(vm, e);
    modern::install(vm,e);
}

/// Reduced-space accessors of one link, and lists over the articulation.
fn reduced(vm: &mut Runtime, e: &Shared) {
    for (property, list, what) in [
        ("jointPosition", "JointPositions", What::Position),
        ("jointVelocity", "JointVelocities", What::Velocity),
        ("jointForce", "JointForces", What::Force),
    ] {
        on(vm, e, BODY, &[&format!("get_{property}_Injected")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = if what == What::Force { vec![0.; freedoms(e, id)?.len()] } else { read(e, vm, id, what == What::Velocity)? };
            put_reduced(e, vm, &a[1], &values)?;
            Ok(None)
        });
        on(vm, e, BODY, &[&format!("set_{property}_Injected")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = get_reduced(e, vm, &a[1])?;
            write(e, vm, id, what, &values)?;
            Ok(None)
        });
        on(vm, e, BODY, &[&format!("Get{list}")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let all = { let w = e.world()?; links(&w, id)? };
            let mut out = Vec::new();
            for link in all {
                let values = if what == What::Force { vec![0.; freedoms(e, link)?.len()] } else { read(e, vm, link, what == What::Velocity)? };
                out.extend(values.into_iter().map(Value::F32));
            }
            let count = out.len();
            vm.list_assign(a[1].as_object()?, out)?;
            Ok(Some(Value::I32(count as i32)))
        });
        on(vm, e, BODY, &[&format!("Set{list}")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut values = floats(vm, &a[1])?.into_iter();
            let all = { let w = e.world()?; links(&w, id)? };
            for link in all {
                let own: Vec<f32> = values.by_ref().take(freedoms(e, link)?.len()).collect();
                write(e, vm, link, what, &own)?;
            }
            Ok(None)
        });
    }
    on(vm, e, BODY, &["GetDofStartIndices"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let all = { let w = e.world()?; links(&w, id)? };
        let (mut out, mut next) = (Vec::new(), 0);
        for link in all {
            out.push(Value::I32(next));
            next += freedoms(e, link)?.len() as i32;
        }
        vm.list_assign(a[1].as_object()?, out)?;
        Ok(Some(Value::I32(next)))
    });
}

fn floats(vm: &mut Runtime, list: &Value) -> R<Vec<f32>> {
    vm.list_values(list.as_object()?)?.iter().map(f32_arg).collect()
}

fn drives(vm: &mut Runtime, e: &Shared) {
    fn set(e: &Engine, id: i32, drive: &str, key: &str, value: f32) -> R<()> {
        // A drive a script stored has plain names, a serialized one too.
        props::update_fields(e, id, |f| {
            let path = format!("m_{}{}", drive[..1].to_uppercase(), &drive[1..]);
            let name = match props::field(f, &path) {
                Some(Field::Struct(s)) => s.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(key)).map_or(key.to_owned(), |(n, _)| n.clone()),
                _ => key.to_owned(),
            };
            props::set_field(f, &format!("{path}.{name}"), Field::Float(f64::from(value)));
        })
    }
    const DRIVES: [&str; 3] = ["xDrive", "yDrive", "zDrive"];
    for (name, keys) in [
        ("SetDriveTarget", &["target"][..]),
        ("SetDriveTargetVelocity", &["targetVelocity"]),
        ("SetDriveStiffness", &["stiffness"]),
        ("SetDriveDamping", &["damping"]),
        ("SetDriveForceLimit", &["forceLimit"]),
        ("SetDriveLimits", &["lowerLimit", "upperLimit"]),
    ] {
        on(vm, e, BODY, &[name], 1 + keys.len(), false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let drive = usize::try_from(a[1].as_i32()?).ok().and_then(|i| DRIVES.get(i)).ok_or_else(|| host("articulation drive axis"))?;
            for (key, v) in keys.iter().zip(&a[2..]) {
                set(e, id, drive, key, f32_arg(v)?)?;
            }
            Ok(None)
        });
    }
    for (name, key) in [("DriveTargets", "target"), ("DriveTargetVelocities", "targetVelocity")] {
        // The lists use radians, the drives degrees.
        on(vm, e, BODY, &[&format!("Get{name}")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let all = { let w = e.world()?; links(&w, id)? };
            let mut out = Vec::new();
            for link in all {
                for axis in freedoms(e, link)? {
                    let v = props::with_fields(e, link, |f, _| joints::part(f, joints::drive_of(f, axis), key, 0.))?;
                    out.push(Value::F32(if axis < 3 { v } else { v.to_radians() }));
                }
            }
            let count = out.len();
            vm.list_assign(a[1].as_object()?, out)?;
            Ok(Some(Value::I32(count as i32)))
        });
        on(vm, e, BODY, &[&format!("Set{name}")], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let mut values = floats(vm, &a[1])?.into_iter();
            let all = { let w = e.world()?; links(&w, id)? };
            for link in all {
                for axis in freedoms(e, link)? {
                    let Some(v) = values.next() else { return Ok(None) };
                    let drive = props::with_fields(e, link, |f, _| joints::drive_of(f, axis))?;
                    set(e, link, drive, key, if axis < 3 { v } else { v.to_degrees() })?;
                }
            }
            Ok(None)
        });
    }
}

const REDUCED: &str = "UnityEngine.ArticulationReducedSpace";

/// `ArticulationReducedSpace { fixed float x[3]; int dofCount }`.
fn put_reduced(e: &Engine, vm: &mut Runtime, out: &Value, values: &[f32]) -> R<()> {
    let ty = e.managed_type(vm, REDUCED)?;
    let size = vm.unmanaged_size(&ty)?.filter(|n| *n >= 16).ok_or_else(|| host("ArticulationReducedSpace layout"))?;
    let mut image = vec![0; size];
    for (slot, v) in image.chunks_exact_mut(4).zip(values.iter().take(3)) {
        slot.copy_from_slice(&v.to_le_bytes());
    }
    image[12..16].copy_from_slice(&(values.len() as i32).to_le_bytes());
    let value = vm.native_value_from_image(&ty, &image)?;
    put(vm, out, value)
}

fn get_reduced(e: &Engine, vm: &mut Runtime, value: &Value) -> R<Vec<f32>> {
    let ty = e.managed_type(vm, REDUCED)?;
    let value = deref(vm, value)?;
    let image = vm.native_value_image(&ty, &value)?;
    let count = image.get(12..16).map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap())).clamp(0, 3) as usize;
    Ok(image.chunks_exact(4).take(count).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect())
}

/// Whether a link stays where it is: only an immovable root does.
pub(super) fn kinematic(w: &World, id: i32) -> R<bool> {
    let Kind::Component(c) = &w.obj(id)?.kind else { return Ok(false) };
    Ok(c.fields.bool("m_Immovable").unwrap_or(false) && is_root(w, id)?)
}

struct LinkKinematics {
    id: i32,
    anchor: Vec3,
    inertia: glam::Mat3,
    parent: Option<usize>,
    pos: Vec3,
    rot: glam::Quat,
    mass: f32,
    axes: Vec<usize>,
}

fn tree_kinematics(e: &Engine, id: i32) -> R<(bool, Vec<LinkKinematics>)> {
    let (immovable_root, raw) = {
        let w = e.world()?;
        let all = links(&w, id)?;
        let immovable_root = all
            .first()
            .is_some_and(|&r| kinematic(&w, r).unwrap_or(false));
        let mut index_of = std::collections::HashMap::with_capacity(all.len());
        for (i, &lid) in all.iter().enumerate() {
            index_of.insert(lid, i);
        }
        let mut raw = Vec::with_capacity(all.len());
        for &lid in &all {
            let go = w.owner(lid)?;
            let tr = w.transform_of(go)?;
            let pos = w.world_position(tr)?;
            let rot = w.world_rotation(tr)?;
            let parent = joints::parent_link(&w, go)?.and_then(|p| index_of.get(&p).copied());
            raw.push((lid, parent, pos, rot));
        }
        (immovable_root, raw)
    };
    let mut out = Vec::with_capacity(raw.len());
    for (lid, parent, pos, rot) in raw {
        let (mass, axes) = if parent.is_none() {
            let m = props::get_num(e, lid, "m_Mass", 1.0).unwrap_or(1.0) as f32;
            (m.max(1e-4), Vec::new())
        } else {
            let m = props::get_num(e, lid, "m_Mass", 1.0).unwrap_or(1.0) as f32;
            let ax = props::with_fields(e, lid, |f, _| joints::freedoms(f))?;
            (m.max(1e-4), ax)
        };
        out.push(LinkKinematics {
            id: lid,
            anchor: pos,
            inertia: glam::Mat3::ZERO,
            parent,
            pos,
            rot,
            mass,
            axes,
        });
    }
    Ok((immovable_root, out))
}

fn is_ancestor(nodes: &[LinkKinematics], ancestor: usize, mut node: usize) -> bool {
    loop {
        if node == ancestor {
            return true;
        }
        match nodes[node].parent {
            Some(p) => node = p,
            None => return false,
        }
    }
}

/// Analytical dense spatial Jacobian J (rows = 6 * tracked_links, cols = total_dofs)
/// mapping generalized velocities `dq` to per-link `[linear_v; angular_w]`.
fn compute_jacobian(immovable_root: bool, nodes: &[LinkKinematics]) -> (usize, usize, Vec<f32>) {
    let root_dofs = if immovable_root { 0 } else { 6 };
    let joint_dofs: usize = nodes.iter().map(|n| n.axes.len()).sum();
    let cols = root_dofs + joint_dofs;
    let first_row_link = usize::from(immovable_root);
    let tracked = nodes.len().saturating_sub(first_row_link);
    let rows = tracked * 6;
    let mut data = vec![0.0f32; rows * cols];
    if rows == 0 || cols == 0 {
        return (rows, cols, data);
    }
    let root_pos = nodes[0].pos;
    let basis = [Vec3::X, Vec3::Y, Vec3::Z];

    for (r_idx, link_idx) in (first_row_link..nodes.len()).enumerate() {
        let p = nodes[link_idx].pos;
        let row_base = r_idx * 6;
        // Floating-base root 6-DOF columns.
        if !immovable_root {
            let r = p - root_pos;
            for axis in 0..3 {
                let a = basis[axis];
                // Linear velocity from root translation.
                data[(row_base + axis) * cols + axis] = 1.0;
                // Linear & angular velocity from root rotation.
                let lin = a.cross(r);
                data[row_base * cols + (3 + axis)] = lin.x;
                data[(row_base + 1) * cols + (3 + axis)] = lin.y;
                data[(row_base + 2) * cols + (3 + axis)] = lin.z;
                data[(row_base + 3 + axis) * cols + (3 + axis)] = 1.0;
            }
        }
        // Joint DOF columns.
        let mut col = root_dofs;
        for (j_idx, joint_node) in nodes.iter().enumerate() {
            let active = is_ancestor(nodes, j_idx, link_idx);
            let r = p - joint_node.anchor;
            for &axis in &joint_node.axes {
                if active {
                    if axis < 3 {
                        let a = joint_node.rot * basis[axis];
                        data[row_base * cols + col] = a.x;
                        data[(row_base + 1) * cols + col] = a.y;
                        data[(row_base + 2) * cols + col] = a.z;
                    } else {
                        let a = joint_node.rot * basis[axis - 3];
                        let lin = a.cross(r);
                        data[row_base * cols + col] = lin.x;
                        data[(row_base + 1) * cols + col] = lin.y;
                        data[(row_base + 2) * cols + col] = lin.z;
                        data[(row_base + 3) * cols + col] = a.x;
                        data[(row_base + 4) * cols + col] = a.y;
                        data[(row_base + 5) * cols + col] = a.z;
                    }
                }
                col += 1;
            }
        }
    }
    (rows, cols, data)
}

fn physics_gravity(e: &Engine) -> Vec3 {
    crate::native::bind::auto::static_fields(e, "UnityEngine.Physics")
        .ok()
        .and_then(|(f, _)| f.components("m_Gravity"))
        .filter(|v| v.len() >= 3)
        .map(|v| Vec3::new(v[0], v[1], v[2]))
        .unwrap_or(Vec3::new(0.0, -9.81, 0.0))
}

fn dynamics_queries(vm: &mut Runtime, e: &Shared) {
    // 2020/21 allocate a missing matrixData natively (f488db/d360eb).
    // 2022.3 does this in its public wrapper, so keep that IL. All three
    // return rows * cols (f488ce/d360de/d1e61b), not the row count.
    let lts = matches!(e.unity_version.as_str(), "2020.3.49f1" | "2021.3.45f2" | "2022.3.62f3");
    let internal = vm.assemblies().any(|(asm, _)| vm.find_method(asm, BODY, "GetDenseJacobian_Internal", 1).is_ok());
    let solver = lts || modern::verified(vm,e);
    let names: &[&str] = if internal { &["GetDenseJacobian_Internal"] } else { &["GetDenseJacobian", "GetDenseJacobian_Injected"] };
    on(vm, e, BODY, names, 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (immovable_root, nodes) = if solver {
            inverse::solver_tree(e, vm, id)?
        } else {
            tree_kinematics(e, id)?
        };
        let (rows, cols, data) = compute_jacobian(immovable_root, &nodes);
        let jacobian = deref(vm, &a[1])?;
        if !lts || !data.is_empty() {
            let list_val = crate::native::bind::extras::get_field(vm, &jacobian, "matrixData")?;
            let list = if lts && !internal && list_val == Value::Null {
                let mut ty = vm.builtin("System.Collections.Generic.List`1");
                ty.generic_args = vec![vm.builtin("System.Single")].into();
                let obj = vm.new_object(&ty)?;
                crate::native::bind::extras::put_fields(vm, &a[1], &[("matrixData", Value::Object(obj))])?;
                Some(obj)
            } else {
                list_val.as_object().ok()
            };
            if let Some(obj) = list {
                vm.list_assign(obj, data.into_iter().map(Value::F32).collect())?;
            }
        }
        crate::native::bind::extras::put_fields(
            vm,
            &a[1],
            &[
                ("rowsCount", Value::I32(rows as i32)),
                ("colsCount", Value::I32(cols as i32)),
            ],
        )?;
        let count = if lts || internal { rows * cols } else { rows };
        Ok(Some(Value::I32(count as i32)))
    });
    on(vm, e, BODY, &["GetJointGravityForces"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (immovable_root, nodes) = tree_kinematics(e, id)?;
        let (rows, cols, jac) = compute_jacobian(immovable_root, &nodes);
        let gravity = physics_gravity(e);
        let first_row_link = usize::from(immovable_root);
        let mut forces = vec![0.0f32; cols];
        if rows > 0 && cols > 0 {
            for (r_idx, link_idx) in (first_row_link..nodes.len()).enumerate() {
                let fg = gravity * nodes[link_idx].mass;
                let row_base = r_idx * 6;
                for c in 0..cols {
                    // Generalized gravity torque resisting gravity: -J_v^T * (m * g)
                    let jx = jac[row_base * cols + c];
                    let jy = jac[(row_base + 1) * cols + c];
                    let jz = jac[(row_base + 2) * cols + c];
                    forces[c] -= jx * fg.x + jy * fg.y + jz * fg.z;
                }
            }
        }
        let count = forces.len();
        vm.list_assign(a[1].as_object()?, forces.into_iter().map(Value::F32).collect())?;
        Ok(Some(Value::I32(count as i32)))
    });
    if e.unity_version != "2022.3.62f3" && !modern::verified(vm,e) {
        estimated_drive_forces(vm, e);
    }
    for name in [
        "GetJointCoriolisCentrifugalForces",
        "GetJointForcesForVolume",
    ] {
        on(vm, e, BODY, &[name], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (_, nodes) = tree_kinematics(e, id)?;
            let count: usize = nodes.iter().map(|n| n.axes.len()).sum();
            vm.list_assign(a[1].as_object()?, vec![Value::F32(0.0); count])?;
            Ok(Some(Value::I32(count as i32)))
        });
    }
    on(vm, e, BODY, &["GetJointExternalForces"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (_, nodes) = tree_kinematics(e, id)?;
        let count: usize = nodes.iter().map(|n| n.axes.len()).sum();
        vm.list_assign(a[1].as_object()?, vec![Value::F32(0.0); count])?;
        Ok(Some(Value::I32(count as i32)))
    });
    on(vm, e, BODY, &["SnapAnchorToClosestContact", "MatchAnchors"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let rel = {
            let w = e.world()?;
            let go = w.owner(id)?;
            if let Some(parent) = joints::parent_link(&w, go)? {
                let p_tr = w.transform_of(w.owner(parent)?)?;
                let c_tr = w.transform_of(go)?;
                let p_pos = w.world_position(p_tr)?;
                let p_rot = w.world_rotation(p_tr)?;
                let c_pos = w.world_position(c_tr)?;
                let c_rot = w.world_rotation(c_tr)?;
                Some((p_rot.inverse() * (c_pos - p_pos), p_rot.inverse() * c_rot))
            } else {
                None
            }
        };
        if let Some((pos, rot)) = rel {
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_ParentAnchorPosition", Field::Floats(pos.to_array().to_vec()));
                props::set_field(f, "m_ParentAnchorRotation", Field::Floats(rot.to_array().to_vec()));
            })?;
        }
        Ok(None)
    });
}

fn estimated_drive_forces(vm: &mut Runtime, e: &Shared) {
    on(vm, e, BODY, &["GetDriveForces"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let all = { let w = e.world()?; links(&w, id)? };
        let mut out = Vec::new();
        for link in all {
            let axes = freedoms(e, link)?;
            if axes.is_empty() {
                continue;
            }
            let pos = read(e, vm, link, false)?;
            let vel = read(e, vm, link, true)?;
            for (idx, &axis) in axes.iter().enumerate() {
                let (kp, kd, target, target_vel, limit) = props::with_fields(e, link, |f, _| {
                    let d = joints::drive_of(f, axis);
                    let target = joints::part(f, d, "target", 0.0);
                    let target_vel = joints::part(f, d, "targetVelocity", 0.0);
                    (
                        joints::part(f, d, "stiffness", 0.0),
                        joints::part(f, d, "damping", 0.0),
                        if axis < 3 { target } else { target.to_radians() },
                        if axis < 3 { target_vel } else { target_vel.to_radians() },
                        joints::part(f, d, "forceLimit", f32::MAX),
                    )
                })?;
                let q = pos.get(idx).copied().unwrap_or(0.0);
                let dq = vel.get(idx).copied().unwrap_or(0.0);
                let raw = kp * (target - q) + kd * (target_vel - dq);
                let clamped = if limit.is_finite() && limit >= 0.0 {
                    raw.clamp(-limit, limit)
                } else {
                    raw
                };
                out.push(Value::F32(clamped));
            }
        }
        let count = out.len();
        vm.list_assign(a[1].as_object()?, out)?;
        Ok(Some(Value::I32(count as i32)))
    });
}
