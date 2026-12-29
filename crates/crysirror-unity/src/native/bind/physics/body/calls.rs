// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind::{
        on,
        props::{self, P},
    },
    math::boolean,
};
use crysirror_dotnet::clr::Value;

fn original(
    vm: &mut Runtime,
    e: &Shared,
    modern: &str,
    old: &str,
    arity: usize,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + Clone + 'static,
) {
    on(vm, e, OWNER, &[modern], arity, false, f.clone());
    on(vm, e, OWNER, &[old], arity + 1, true, f);
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    install_mass(vm, e);
    super::events::install(vm, e);
    super::joints::install(vm, e);
    props::table(
        vm,
        e,
        OWNER,
        &[
            ("mass", "m_Mass", P::Float(1.)),
            ("drag", "m_Drag", P::Float(0.)),
            ("angularDrag", "m_AngularDrag", P::Float(0.05)),
            ("useGravity", "m_UseGravity", P::Bool(true)),
            ("isKinematic", "m_IsKinematic", P::Bool(false)),
            ("constraints", "m_Constraints", P::Int(0)),
            ("detectCollisions", "m_DetectCollisions", P::Bool(true)),
        ],
    );
    for (modern, old, relative, torque, point) in [
        (
            "AddForce_Injected",
            "INTERNAL_CALL_AddForce",
            false,
            false,
            false,
        ),
        (
            "AddRelativeForce_Injected",
            "INTERNAL_CALL_AddRelativeForce",
            true,
            false,
            false,
        ),
        (
            "AddTorque_Injected",
            "INTERNAL_CALL_AddTorque",
            false,
            true,
            false,
        ),
        (
            "AddRelativeTorque_Injected",
            "INTERNAL_CALL_AddRelativeTorque",
            true,
            true,
            false,
        ),
        (
            "AddForceAtPosition_Injected",
            "INTERNAL_CALL_AddForceAtPosition",
            false,
            false,
            true,
        ),
    ] {
        original(
            vm,
            e,
            modern,
            old,
            if point { 3 } else { 2 },
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let value = e.layouts.vec3(vm, &a[1])?;
                let position = if point {
                    Some(e.layouts.vec3(vm, &a[2])?)
                } else {
                    None
                };
                let mode = a.last().unwrap().as_i32()?;
                // Native switch defaults to Force for unrecognised enum values.
                let mode = if matches!(mode, 1 | 2 | 5) { mode } else { 0 };
                if value != Vec3::ZERO && value.is_finite() && position.is_none_or(Vec3::is_finite)
                {
                    access(e, vm, id, |w, b, pending| {
                        if b.desc.kind == BodyKind::Dynamic && b.desc.enabled {
                            let vector = if relative {
                                w.state(b.handle).map_err(anyhow_err)?.pose.rotation * value
                            } else {
                                value
                            };
                            if pending.len() >= crate::MAX_OBJECTS {
                                return Err(host("pending Unity rigidbody force limit"));
                            }
                            pending.push((
                                id,
                                Effort {
                                    vector,
                                    mode,
                                    torque,
                                    position,
                                },
                            ));
                            w.wake(b.handle).map_err(anyhow_err)?;
                        }
                        Ok(())
                    })?;
                }
                Ok(None)
            },
        );
    }
    install_bounds_and_explosions(vm, e);
    simulation::install(vm, e);
    for (get, set, oldget, oldset, angular) in [
        // Renamed by Unity 6.
        (
            "get_linearVelocity_Injected",
            "set_linearVelocity_Injected",
            "INTERNAL_get_linearVelocity",
            "INTERNAL_set_linearVelocity",
            false,
        ),
        (
            "get_velocity_Injected",
            "set_velocity_Injected",
            "INTERNAL_get_velocity",
            "INTERNAL_set_velocity",
            false,
        ),
        (
            "get_angularVelocity_Injected",
            "set_angularVelocity_Injected",
            "INTERNAL_get_angularVelocity",
            "INTERNAL_set_angularVelocity",
            true,
        ),
    ] {
        on(vm, e, OWNER, &[get, oldget], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let state = access(e, vm, id, |w, b, _| w.state(b.handle).map_err(anyhow_err))?;
            e.layouts.put_vec3(
                vm,
                &a[1],
                if angular {
                    state.angular_velocity
                } else {
                    state.linear_velocity
                },
            )?;
            Ok(None)
        });
        on(vm, e, OWNER, &[set, oldset], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let value = e.layouts.vec3(vm, &a[1])?;
            access(e, vm, id, |w, b, _| {
                let s = w.state(b.handle).map_err(anyhow_err)?;
                if b.desc.kind == BodyKind::Dynamic {
                    let (linear, angular) = if angular {
                        (s.linear_velocity, value)
                    } else {
                        (value, s.angular_velocity)
                    };
                    w.set_velocity(b.handle, linear, angular, true)
                        .map_err(anyhow_err)?;
                }
                Ok(())
            })?;
            Ok(None)
        });
    }
    for (name, old) in [
        ("Sleep", "INTERNAL_CALL_Sleep"),
        ("WakeUp", "INTERNAL_CALL_WakeUp"),
        ("IsSleeping", "INTERNAL_CALL_IsSleeping"),
    ] {
        original(vm, e, name, old, 0, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            access(e, vm, id, |w, b, pending| {
                match name {
                    "Sleep" => {
                        w.sleep(b.handle).map_err(anyhow_err)?;
                        pending.retain(|(rb, _)| *rb != id);
                    }
                    "WakeUp" => w.wake(b.handle).map_err(anyhow_err)?,
                    _ => return Ok(boolean(w.state(b.handle).map_err(anyhow_err)?.sleeping)),
                }
                Ok(None)
            })
        });
    }
    for (new, old, local) in [
        (
            "GetPointVelocity_Injected",
            "INTERNAL_CALL_GetPointVelocity",
            false,
        ),
        (
            "GetRelativePointVelocity_Injected",
            "INTERNAL_CALL_GetRelativePointVelocity",
            true,
        ),
    ] {
        original(vm, e, new, old, 2, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let point = e.layouts.vec3(vm, &a[1])?;
            let velocity = access(e, vm, id, |w, b, _| {
                let p = if local {
                    let p = w.state(b.handle).map_err(anyhow_err)?.pose;
                    // Rigidbody::GetRelativePointVelocity (2019.4.9, RVA
                    // 0x846600) adds the actor origin directly before the
                    // same PxRigidBodyExt::getVelocityAtPos as the world call.
                    p.translation + point
                } else {
                    point
                };
                w.point_velocity(b.handle, p).map_err(anyhow_err)
            })?;
            e.layouts.put_vec3(vm, &a[2], velocity)?;
            Ok(None)
        });
    }
    for (get, old, rotation) in [
        ("get_position_Injected", "INTERNAL_get_position", false),
        ("get_rotation_Injected", "INTERNAL_get_rotation", true),
    ] {
        on(vm, e, OWNER, &[get, old], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = access(e, vm, id, |w, b, _| {
                Ok(w.state(b.handle).map_err(anyhow_err)?.pose)
            })?;
            if rotation {
                e.layouts.put_quat(vm, &a[1], p.rotation)?
            } else {
                e.layouts.put_vec3(vm, &a[1], p.translation)?
            }
            Ok(None)
        });
    }
    for (new, old, moving, rotation) in [
        (
            "MovePosition_Injected",
            "INTERNAL_CALL_MovePosition",
            true,
            false,
        ),
        (
            "MoveRotation_Injected",
            "INTERNAL_CALL_MoveRotation",
            true,
            true,
        ),
        (
            "set_position_Injected",
            "INTERNAL_set_position",
            false,
            false,
        ),
        (
            "set_rotation_Injected",
            "INTERNAL_set_rotation",
            false,
            true,
        ),
    ] {
        let f = move |e: &Engine, vm: &mut Runtime, a: &[Value]| {
            let id = e.world()?.id(&a[0])?;
            let translation = if rotation {
                None
            } else {
                Some(e.layouts.vec3(vm, &a[1])?)
            };
            let q = if rotation {
                Some(e.layouts.quat(vm, &a[1])?)
            } else {
                None
            };
            let direct = access(e, vm, id, |w, b, _| {
                let kinematic = moving && b.desc.kind == BodyKind::KinematicPosition;
                let mut p = w.state(b.handle).map_err(anyhow_err)?.pose;
                if kinematic {
                    p = b.kinematic_target.unwrap_or(p);
                }
                if let Some(t) = translation {
                    p.translation = t;
                }
                if let Some(q) = q {
                    p.rotation = q.normalize();
                }
                if kinematic {
                    w.set_kinematic_target(b.handle, p).map_err(anyhow_err)?;
                    b.kinematic_target = Some(p);
                    return Ok(None);
                }
                w.set_pose(b.handle, p, true).map_err(anyhow_err)?;
                b.published = p;
                Ok(Some((b.transform, p)))
            })?;
            if let Some((tr, p)) = direct {
                let mut world = e.world()?;
                if rotation {
                    world.set_world_rotation(tr, p.rotation)?
                } else {
                    world.set_world_position(tr, p.translation)?
                }
            }
            Ok(None)
        };
        if moving {
            original(vm, e, new, old, 1, f)
        } else {
            on(vm, e, OWNER, &[new, old], 1, false, f)
        }
    }
    for (new, old, local) in [
        (
            "get_worldCenterOfMass_Injected",
            "INTERNAL_get_worldCenterOfMass",
            false,
        ),
        (
            "get_centerOfMass_Injected",
            "INTERNAL_get_centerOfMass",
            true,
        ),
    ] {
        on(vm, e, OWNER, &[new, old], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let center = access(e, vm, id, |w, b, _| {
                let center = w.center_of_mass(b.handle).map_err(anyhow_err)?;
                let p = w.state(b.handle).map_err(anyhow_err)?.pose;
                Ok(if local {
                    p.rotation.inverse() * (center - p.translation)
                } else {
                    center
                })
            })?;
            e.layouts.put_vec3(vm, &a[1], center)?;
            Ok(None)
        });
    }
    super::articulation::install(vm, e);
}

/// Mass distribution: script-set centre of mass and inertia replace the
/// collider-implied values until the Reset calls; `SetDensity` sets the
/// mass from the colliders' volume.
fn install_mass(vm: &mut Runtime, e: &Shared) {
    use crate::managed::Value as M;
    use crate::native::math::f32_arg;
    let floats = |v: &[f32]| M::Floats(v.to_vec());
    for (new, old) in [("set_centerOfMass_Injected", "INTERNAL_set_centerOfMass")] {
        on(vm, e, OWNER, &[new, old], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let c = e.layouts.vec3(vm, &a[1])?;
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_CenterOfMass", floats(&c.to_array()));
                props::set_field(f, "m_ImplicitCom", M::Bool(false));
            })?;
            Ok(None)
        });
    }
    on(vm, e, OWNER, &["set_inertiaTensor_Injected", "INTERNAL_set_inertiaTensor"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let i = e.layouts.vec3(vm, &a[1])?.max(Vec3::ZERO);
        let r = access(e, vm, id, |w, b, _| w.local_mass(b.handle).map_err(anyhow_err))?.inertia_rotation;
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_InertiaTensor", floats(&i.to_array()));
            if props::field(f, "m_InertiaRotation").is_none() {
                props::set_field(f, "m_InertiaRotation", floats(&r.to_array()));
            }
            props::set_field(f, "m_ImplicitTensor", M::Bool(false));
        })?;
        Ok(None)
    });
    on(vm, e, OWNER, &["set_inertiaTensorRotation_Injected", "INTERNAL_set_inertiaTensorRotation"], 1, false, move |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let r = e.layouts.quat(vm, &a[1])?.normalize();
        let i = access(e, vm, id, |w, b, _| w.local_mass(b.handle).map_err(anyhow_err))?.inertia;
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_InertiaRotation", floats(&r.to_array()));
            if props::field(f, "m_InertiaTensor").is_none() {
                props::set_field(f, "m_InertiaTensor", floats(&i.to_array()));
            }
            props::set_field(f, "m_ImplicitTensor", M::Bool(false));
        })?;
        Ok(None)
    });
    on(vm, e, OWNER, &["get_inertiaTensor_Injected", "INTERNAL_get_inertiaTensor"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = access(e, vm, id, |w, b, _| w.local_mass(b.handle).map_err(anyhow_err))?;
        e.layouts.put_vec3(vm, &a[1], m.inertia)?;
        Ok(None)
    });
    on(vm, e, OWNER, &["get_inertiaTensorRotation_Injected", "INTERNAL_get_inertiaTensorRotation"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = access(e, vm, id, |w, b, _| w.local_mass(b.handle).map_err(anyhow_err))?;
        e.layouts.put_quat(vm, &a[1], m.inertia_rotation)?;
        Ok(None)
    });
    for (field, names) in [("m_ImplicitCom", ["ResetCenterOfMass", "INTERNAL_CALL_ResetCenterOfMass"]), ("m_ImplicitTensor", ["ResetInertiaTensor", "INTERNAL_CALL_ResetInertiaTensor"])] {
        original(vm, e, names[0], names[1], 0, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            props::update_fields(e, id, |f| props::set_field(f, field, M::Bool(true)))?;
            Ok(None)
        });
    }
    original(vm, e, "SetDensity", "INTERNAL_CALL_SetDensity", 1, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let density = f32_arg(&a[1])?;
        if !density.is_finite() || density <= 0. {
            return Ok(None);
        }
        let volume = access(e, vm, id, |w, b, _| w.collider_volume(b.handle).map_err(anyhow_err))?;
        if volume > 0. {
            props::update_fields(e, id, |f| props::set_field(f, "m_Mass", M::Float(f64::from(density * volume))))?;
        }
        Ok(None)
    });
}

fn install_bounds_and_explosions(vm: &mut Runtime, e: &Shared) {
    use crate::native::math::{f32_arg, put};
    for (name, old) in [
        ("Internal_ClosestPointOnBounds_Injected", false),
        ("INTERNAL_CALL_ClosestPointOnBounds", true),
    ] {
        on(vm, e, OWNER, &[name], 3, old, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let p = e.layouts.vec3(vm, &a[1])?;
            let (closest, squared) = access(e, vm, id, |w, b, _| {
                w.closest_collider_bounds(b.handle, p).map_err(anyhow_err)
            })?;
            e.layouts.put_vec3(vm, &a[2], closest)?;
            if !old {
                put(vm, &a[3], Value::F32(squared))?;
            }
            Ok(None)
        });
    }
    // Unity 2019.4 RVA 0x83ec40 samples compound collider bounds twice:
    // original center for attenuation, vertically offset center for direction.
    original(
        vm,
        e,
        "AddExplosionForce_Injected",
        "INTERNAL_CALL_AddExplosionForce",
        5,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let force = f32_arg(&a[1])?;
            let origin = e.layouts.vec3(vm, &a[2])?;
            let radius = f32_arg(&a[3])?;
            let lift = f32_arg(&a[4])?;
            let mode = a[5].as_i32()?;
            if !origin.is_finite() || !force.is_finite() || !radius.is_finite() || !lift.is_finite()
            {
                return Ok(None);
            }
            access(e, vm, id, |w, b, pending| {
                if !b.desc.enabled || b.desc.kind != BodyKind::Dynamic {
                    return Ok(());
                }
                let (closest, squared) = w
                    .closest_collider_bounds(b.handle, origin)
                    .map_err(anyhow_err)?;
                let source = origin - Vec3::Y * lift;
                let hit = if lift != 0. {
                    w.closest_collider_bounds(b.handle, source)
                        .map_err(anyhow_err)?
                        .0
                } else {
                    closest
                };
                let scale = if radius > 1e-5 {
                    1. - (squared.sqrt() / radius).clamp(0., 1.)
                } else {
                    1.
                };
                let offset = hit - source;
                let direction = if offset.length() > 1e-5 {
                    offset.normalize()
                } else {
                    let fallback = w.center_of_mass(b.handle).map_err(anyhow_err)? - source;
                    if fallback.length() > 1e-5 {
                        fallback
                    } else {
                        Vec3::Y
                    }
                };
                let vector = direction * (scale * force);
                if vector != Vec3::ZERO {
                    if pending.len() >= crate::MAX_OBJECTS {
                        return Err(host("pending Unity rigidbody force limit"));
                    }
                    pending.push((
                        id,
                        Effort {
                            vector,
                            mode: if matches!(mode, 1 | 2 | 5) { mode } else { 0 },
                            torque: false,
                            position: Some(hit),
                        },
                    ));
                    w.wake(b.handle).map_err(anyhow_err)?;
                }
                Ok(())
            })?;
            Ok(None)
        },
    );
}
