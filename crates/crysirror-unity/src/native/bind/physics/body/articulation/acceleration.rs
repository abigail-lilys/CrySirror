// SPDX-License-Identifier: MPL-2.0
//! A link's last reduced-space results live with its solver joint. A write
//! replaces the cached acceleration, not the motor target or an applied force.
use super::*;

#[derive(Clone, Default)]
pub(in super::super) struct StepState {
    acceleration: [f32; 6],
    drive: [f32; 6],
}

pub(in super::super) fn velocities(sim: &Dynamics) -> R<Vec<(i32, [f32; 6])>> {
    sim.joints
        .iter()
        .filter(|(_, link)| link.reduced.is_some())
        .map(|(&id, link)| {
            Ok((
                id,
                sim.world
                    .axis_joint_state(link.joint)
                    .map_err(anyhow_err)?
                    .velocity,
            ))
        })
        .collect()
}

pub(in super::super) fn publish_step(
    sim: &mut Dynamics,
    before: Vec<(i32, [f32; 6])>,
    dt: f32,
) -> R<()> {
    for (id, old) in before {
        let Some(link) = sim.joints.get_mut(&id) else {
            continue;
        };
        let Some(state) = link.reduced.as_mut() else {
            continue;
        };
        let current = sim
            .world
            .axis_joint_state(link.joint)
            .map_err(anyhow_err)?
            .velocity;
        state.acceleration = std::array::from_fn(|i| (current[i] - old[i]) / dt);
        state.drive = sim
            .world
            .axis_motor_efforts(link.joint)
            .map_err(anyhow_err)?;
    }
    Ok(())
}

fn axes(e: &Engine, id: i32, all: bool) -> R<Vec<(i32, usize)>> {
    let ids = if all {
        links(&*e.world()?, id)?
    } else {
        vec![id]
    };
    let mut result = Vec::new();
    for link in ids {
        result.extend(freedoms(e, link)?.into_iter().map(|axis| (link, axis)));
    }
    Ok(result)
}

pub(super) fn read_cache(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
    all: bool,
    drive: bool,
) -> R<Vec<f32>> {
    let order = axes(e, id, all)?;
    joints::with_joints(e, vm, |sim| {
        Ok(order
            .into_iter()
            .filter_map(|(link, i)| {
                let state = sim.joints.get(&link)?.reduced.as_ref()?;
                Some(if drive {
                    state.drive[i]
                } else {
                    state.acceleration[i]
                })
            })
            .collect())
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (property, list, drive) in [
        (
            "get_jointAcceleration_Injected",
            "GetJointAccelerations",
            false,
        ),
        ("get_driveForce_Injected", "GetDriveForces", true),
    ] {
        if drive && e.unity_version != "2022.3.62f3" && !modern::verified(vm, e) {
            continue;
        }
        modern::link_call(vm, e, property, 1, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = read_cache(e, vm, id, false, drive)?;
            put_reduced(e, vm, &a[1], &values)?;
            Ok(None)
        });
        on(vm, e, BODY, &[list], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let values = read_cache(e, vm, id, true, drive)?;
            let count = values.len();
            vm.list_assign(
                a[1].as_object()?,
                values.into_iter().map(Value::F32).collect(),
            )?;
            Ok(Some(Value::I32(count as i32)))
        });
    }
    for (name, all) in [
        ("set_jointAcceleration_Injected", false),
        ("SetJointAccelerations", true),
    ] {
        on(vm, e, BODY, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let order = axes(e, id, all)?;
            let values = if all {
                // Linux 2022.3.62f3 d1edfd: reject the whole list before applying
                // cache flag 2 if its Count is not the articulation's DOF count.
                let values = floats(vm, &a[1])?;
                if values.len() != order.len() {
                    e.warn(format!(
                        "SetJointAccelerations expected {} values, got {}",
                        order.len(),
                        values.len()
                    ));
                    return Ok(None);
                }
                values
            } else {
                // d2126a: native reads the inbound joint's DOFs from the
                // fixed buffer, independent of the caller's dofCount.
                let ty = e.managed_type(vm, REDUCED)?;
                let value = deref(vm, &a[1])?;
                let image = vm.native_value_image(&ty, &value)?;
                image
                    .chunks_exact(4)
                    .take(3)
                    .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                    .collect()
            };
            joints::with_joints(e, vm, |sim| {
                for ((link, i), value) in order.into_iter().zip(values) {
                    if let Some(state) = sim
                        .joints
                        .get_mut(&link)
                        .and_then(|link| link.reduced.as_mut())
                    {
                        state.acceleration[i] = value;
                    }
                }
                Ok(())
            })?;
            Ok(None)
        });
    }
}
