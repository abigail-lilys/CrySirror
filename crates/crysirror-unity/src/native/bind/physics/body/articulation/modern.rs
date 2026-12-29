// SPDX-License-Identifier: MPL-2.0
//! Linux Mono player articulation commands. Reuse the active solver and
//! its latest reduced-space cache; avoid resynchronising from Transform
//! when publishing in the opposite direction.
use super::*;

const PROFILES: &[(&str, u128)] = &[
    ("2023.2.22f1", 0xbab3d4126fab4d458008fd3404aa7389),
    ("6000.0.85f2", 0xfe8e9a162d81314fa7c4c48be701b858),
    ("6000.1.17f1", 0xd98d6c98469af5418f245732f29986c3),
    ("6000.2.15f1", 0x62666e09b8c4904a885ba9cea51a6bd1),
    ("6000.3.30f1", 0xa7b08d78c6f460409dec863a7d280eac),
    ("6000.4.12f1", 0x28260753bedc36489481d6603109c97f),
    ("6000.5.11f1", 0x3f9e929d757d9945867ac2018674ca8d),
    ("6000.6.12f1", 0x532552c2b9f2c64899280a773a137b52),
    ("6000.7.0f1", 0x7f2c92cf08e79848ba015fbad136adb9),
];

pub(super) fn verified(vm: &Runtime, e: &Engine) -> bool {
    e.build_target == Some(24)
        && vm.assemblies().any(|(_, a)| {
            a.name == "UnityEngine.PhysicsModule"
                && PROFILES.contains(&(
                    e.unity_version.as_str(),
                    u128::from_be_bytes(a.module_version_id),
                ))
        })
}

/// Non-list commands preserve the original MarshalNotNull and return-value
/// wrappers. Decode the owning link only at the actual icall boundary.
pub(super) fn link_call(
    vm: &mut Runtime,
    e: &Shared,
    name: &str,
    arity: usize,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    if !verified(vm, e) {
        on(vm, e, BODY, &[name], arity, false, f);
        return;
    }
    let Ok(ty) = e.managed_type(vm, BODY) else {
        return;
    };
    let engine = e.clone();
    vm.bind_named(BODY, name, arity + 1, true, move |vm, a| {
        let link = props::mono6::component_receiver(&engine, vm, &ty, ARTICULATION, &a[0])?;
        let mut values = a.to_vec();
        values[0] = link;
        f(&engine, vm, &values)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !verified(vm, e) {
        return;
    }
    // 2023.2 c7af90 -> Transform::SetPositionAndRotationIgnoringSpecificSystems,
    // 6000.7 228fbb0. Only the selected solver link is sampled.
    link_call(vm, e, "PublishTransform_Injected", 0, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut guard = lock(e)?;
        let Some(sim) = guard.as_mut() else {
            return Ok(None);
        };
        let Some(body) = sim.bodies.get_mut(&id) else {
            return Ok(None);
        };
        let pose = sim.world.state(body.handle).map_err(anyhow_err)?.pose;
        let mut w = e.world()?;
        w.set_world_position(body.transform, pose.translation)?;
        w.set_world_rotation(body.transform, pose.rotation)?;
        body.published = pose;
        Ok(None)
    });
    if e.since(6000, 5) {
        // 6000.7 228ddd2..228deac: rows, cols, row-major list, size.
        // Keep the original public wrapper's allocation of matrixData.
        on(
            vm,
            e,
            BODY,
            &["GetDenseJacobianFields_Internal"],
            3,
            false,
            |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let (fixed, nodes) = inverse::solver_tree(e, vm, id)?;
                let (rows, cols, matrix) = compute_jacobian(fixed, &nodes);
                let count = matrix.len();
                let list = a[3].as_object()?;
                vm.list_assign(list, matrix.into_iter().map(Value::F32).collect())?;
                put(vm, &a[1], Value::I32(rows as i32))?;
                put(vm, &a[2], Value::I32(cols as i32))?;
                Ok(Some(Value::I32(count as i32)))
            },
        );
    }
    if e.unity_version == "6000.7.0f1" {
        // 228ad30/228ada0 issue distinct linear/angular clear commands
        // 1c000013/1c000014. A force applied off-centre contributes to both.
        for (method, angular) in [
            ("ClearForce_Injected", false),
            ("ClearTorque_Injected", true),
        ] {
            link_call(vm, e, method, 0, move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                access(e, vm, id, |world, b, pending| {
                    let center = world.center_of_mass(b.handle).map_err(anyhow_err)?;
                    pending.retain_mut(|(owner, f)| {
                        if *owner != id {
                            return true;
                        }
                        if !f.torque
                            && let Some(point) = f.position.take()
                        {
                            if angular {
                                return true;
                            }
                            let mut moment = (point - center).cross(f.vector);
                            if matches!(f.mode, 2 | 5) {
                                moment *= b.desc.mass.unwrap_or(1.);
                                f.mode = if f.mode == 2 { 1 } else { 0 };
                            }
                            f.torque = true;
                            f.vector = moment;
                            return moment != Vec3::ZERO;
                        }
                        f.torque != angular
                    });
                    Ok(())
                })?;
                Ok(None)
            });
        }
    }
}
