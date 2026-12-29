// SPDX-License-Identifier: MPL-2.0
//! 2022.3.62f3 Linux Mono, ArticulationBody::GetJointForcesForAcceleration.
//! d1f105 checks the receiving link's DOF. d1f239 copies the articulation
//! cache except forces, then d1f290..d1f305 replaces the first N accelerations
//! and returns the first N generalized forces (no per-link pointer offset).
//! PxArticulationReducedCoordinate::computeJointForce has no gravity, velocity
//! or external force terms. Floating roots must balance the whole tree.
use super::*;
use glam::Mat3;

pub(super) fn solver_tree(e: &Engine, vm: &mut Runtime, id: i32) -> R<(bool, Vec<LinkKinematics>)> {
    let (fixed, mut nodes) = tree_kinematics(e, id)?;
    joints::with_joints(e, vm, |sim| {
        for node in &mut nodes {
            let b = sim
                .bodies
                .get(&node.id)
                .ok_or_else(|| host("inactive articulation body"))?;
            let body = sim.world.state(b.handle).map_err(anyhow_err)?.pose;
            let local = sim.world.local_mass(b.handle).map_err(anyhow_err)?;
            node.pos = body.translation + body.rotation * local.center;
            node.mass = local.mass;
            let axes = Mat3::from_quat(body.rotation * local.inertia_rotation);
            node.inertia = axes * Mat3::from_diagonal(local.inertia) * axes.transpose();
            if let Some(link) = sim.joints.get(&node.id) {
                let frame = joints::compose(body, link.frames[0]);
                node.anchor = frame.translation;
                node.rot = frame.rotation;
            }
        }
        Ok(())
    })?;
    Ok((fixed, nodes))
}

fn forces(fixed: bool, nodes: &[LinkKinematics], input: &[f32]) -> R<Vec<f32>> {
    let (_, cols, j) = compute_jacobian(fixed, nodes);
    let offset = if fixed { 0 } else { 6 };
    if cols != offset + input.len() {
        return Err(host("articulation cache size changed"));
    }
    let tracked = &nodes[usize::from(fixed)..];
    let column = |i: usize, c: usize| {
        let at = |r: usize| j[(i * 6 + r) * cols + offset + c];
        (
            Vec3::new(at(0), at(1), at(2)),
            Vec3::new(at(3), at(4), at(5)),
        )
    };
    let mut accelerations = Vec::with_capacity(tracked.len());
    for i in 0..tracked.len() {
        let (mut linear, mut angular) = (Vec3::ZERO, Vec3::ZERO);
        for (c, &v) in input.iter().enumerate() {
            let (l, a) = column(i, c);
            linear += l * v;
            angular += a * v;
        }
        accelerations.push((linear, angular));
    }
    if !fixed {
        // Eliminate the six unactuated coordinates about the combined COM,
        // where the translation and rotation blocks are independent.
        let mass: f32 = tracked.iter().map(|n| n.mass).sum();
        if mass <= 0. {
            return Err(host("articulation has no mass"));
        }
        let center = tracked.iter().map(|n| n.mass * n.pos).sum::<Vec3>() / mass;
        let (mut net, mut moment, mut inertia) = (Vec3::ZERO, Vec3::ZERO, Mat3::ZERO);
        for (node, &(l, a)) in tracked.iter().zip(&accelerations) {
            let r = node.pos - center;
            net += node.mass * l;
            moment += node.inertia * a + r.cross(node.mass * l);
            let rr = Mat3::from_cols(r * r.x, r * r.y, r * r.z);
            inertia += node.inertia + (Mat3::IDENTITY * r.length_squared() - rr) * node.mass;
        }
        let correction = if moment == Vec3::ZERO {
            Vec3::ZERO
        } else {
            if inertia.determinant() <= 0. {
                return Err(host("singular floating articulation inertia"));
            }
            -(inertia.inverse() * moment)
        };
        for (node, (l, a)) in tracked.iter().zip(&mut accelerations) {
            *l += correction.cross(node.pos - center) - net / mass;
            *a += correction;
        }
    }
    let mut result = vec![0.; input.len()];
    for (i, (node, (l, a))) in tracked.iter().zip(accelerations).enumerate() {
        let force = node.mass * l;
        let torque = node.inertia * a;
        for (c, value) in result.iter_mut().enumerate() {
            let (linear, angular) = column(i, c);
            *value += linear.dot(force) + angular.dot(torque);
        }
    }
    Ok(result)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let per_link = modern::verified(vm, e);
    if e.unity_version != "2022.3.62f3" && !per_link {
        return;
    }
    modern::link_call(
        vm,
        e,
        "GetJointForcesForAcceleration_Injected",
        2,
        move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let input = get_reduced(e, vm, &a[1])?;
            let dofs = freedoms(e, id)?.len();
            if input.len() != dofs || input.is_empty() {
                if input.len() != dofs {
                    e.warn(format!(
                        "GetJointForcesForAcceleration expected {dofs} DOFs, got {}",
                        input.len()
                    ));
                }
                put_reduced(e, vm, &a[2], &[])?;
                return Ok(None);
            }
            let mut cache = acceleration::read_cache(e, vm, id, true, false)?;
            if cache.is_empty() {
                put_reduced(e, vm, &a[2], &[])?;
                return Ok(None);
            }
            let offset = if per_link {
                let order = links(&*e.world()?, id)?;
                let mut start = 0;
                for link in order.into_iter().take_while(|&link| link != id) {
                    start += freedoms(e, link)?.len();
                }
                start
            } else {
                0
            };
            let range = offset..offset + dofs;
            let Some(prefix) = cache.get_mut(range.clone()) else {
                return Err(host("articulation cache is shorter than the inbound joint"));
            };
            prefix.copy_from_slice(&input);
            let (fixed, nodes) = solver_tree(e, vm, id)?;
            let output = forces(fixed, &nodes, &cache)?;
            // The Linux command implementation changed from 2022.3:
            // 2023.2 10bcd4c..10bcda2 and 6000.7 127669a..12766f2
            // copy into the link's acceleration slice (+20), compute joint
            // forces, look up the force slice (+30), but the final memcpy
            // still reads r13, the first slice. Neither cache is committed.
            let result = if per_link {
                &cache[range]
            } else {
                &output[..dofs]
            };
            put_reduced(e, vm, &a[2], result)?;
            Ok(None)
        },
    );
}
