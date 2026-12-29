// SPDX-License-Identifier: MPL-2.0
//! PhysicsBody.definition projects the live solver state onto the player's
//! ABI. A write preserves the body handle, owner, shapes and attached joints.
use super::*;

impl Body {
    fn definition(&self, api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
        let mut fields = vec![
            ("m_BodyType", Value::I32(self.kind)),
            ("m_BodyConstraints", Value::I32(self.locks)),
            (
                "m_TransformWriteMode",
                Value::I32(self.transform_write_mode),
            ),
            ("m_Position", e.layouts.new_vec2(vm, self.position)?),
            ("m_Rotation", rotate_value(api, e, vm, self.rot)?),
            ("m_LinearVelocity", e.layouts.new_vec2(vm, self.v)?),
            ("m_AngularVelocity", Value::F32(self.omega)),
            ("m_LinearDamping", Value::F32(self.drag)),
            ("m_AngularDamping", Value::F32(self.spin_drag)),
            ("m_GravityScale", Value::F32(self.gravity)),
            ("m_SleepThreshold", Value::F32(self.sleep_threshold)),
            ("m_CollisionThreshold", Value::F32(self.collision_threshold)),
            (
                "m_FastCollisionsAllowed",
                Value::I32(self.fast_collisions as i32),
            ),
            (
                "m_FastRotationAllowed",
                Value::I32(self.fast_rotation as i32),
            ),
            ("m_SleepingAllowed", Value::I32(self.can_sleep as i32)),
            ("m_Awake", Value::I32(self.active() as i32)),
            ("m_Enabled", Value::I32(self.enabled as i32)),
        ];
        if e.since(6000, 5) {
            fields.push((
                "m_ContactRecyclingAllowed",
                Value::I32(self.recycle_contacts as i32),
            ));
            fields.push(("m_WorldDrawing", Value::I32(self.world_drawing as i32)));
        }
        if e.since(6000, 7) {
            // ReadDefinition reads the configuration from the body record,
            // even when the corresponding override bit is clear.
            fields.extend([
                ("m_MassOverride", Value::I32(self.mass_override)),
                (
                    "m_MassConfiguration",
                    self.configured_mass.value(api, e, vm)?,
                ),
                ("m_DrawTarget", Value::I32(self.draw_target)),
                ("m_DrawDepth", Value::F32(self.draw_depth)),
            ]);
        }
        named(e, vm, &api.name("PhysicsBodyDefinition"), &fields)
    }
}

impl State {
    fn write_body(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        id: u64,
        v: &Value,
        extended: bool,
    ) -> R<()> {
        let Some(current) = self.bodies.get(&id) else {
            e.warn("Definition write on invalid PhysicsBody");
            return Ok(());
        };
        let world = current.world;
        // Linux 6000.7 0x14ead90 validates mass before changing any field.
        // Snapshot restoration skips the physical setters, so do not even
        // decode the pose in that case.
        let mass = if e.since(6000, 7) {
            let m = Mass::read(e, vm, &member(vm, v, "m_MassConfiguration")?)?;
            if !m.center.is_finite()
                || !m.kg.is_finite()
                || !m.inertia.is_finite()
                || m.kg < 0.
                || m.inertia < 0.
            {
                e.warn("Invalid mass configuration on PhysicsBody definition");
                return Ok(());
            }
            Some((m, member(vm, v, "m_MassOverride")?.as_i32()? & 7))
        } else {
            None
        };
        let next = if extended {
            None
        } else {
            Some(Body::create(e, vm, world, v)?)
        };
        let body = self.body(id)?;
        body.transform_write_mode =
            transforms::body_mode(member(vm, v, "m_TransformWriteMode")?.as_i32()?)?;
        let mut refresh = false;
        if let Some((m, flags)) = mass {
            let target = member(vm, v, "m_DrawTarget")?.as_i32()?;
            if (0..=2).contains(&target) {
                body.draw_target = target;
            }
            let depth = f32_arg(&member(vm, v, "m_DrawDepth")?)?;
            if depth.is_finite() {
                body.draw_depth = depth;
            }
            refresh = body.mass_override != flags || flags != 0;
            body.configured_mass = m;
            body.mass_override = flags;
        }
        if let Some(next) = next {
            let kind_changed = body.kind != next.kind;
            if kind_changed {
                body.kind = next.kind;
                body.mass = Mass {
                    kg: 0.,
                    inertia: 0.,
                    center: Vec2::ZERO,
                };
                refresh = true;
            }
            // Recalculate the centre before writing velocity. The mass
            // rebuild can itself change the linear velocity of a spinning body.
            if refresh {
                self.refresh_mass(id)?;
            }
            let body = self.body(id)?;
            body.locks = next.locks;
            body.position = next.position;
            body.rot = next.rot;
            body.v = next.v;
            body.omega = next.omega;
            body.constrain();
            body.drag = next.drag;
            body.spin_drag = next.spin_drag;
            body.gravity = next.gravity;
            body.sleep_threshold = next.sleep_threshold;
            if (0.0..=1.0).contains(&next.collision_threshold) {
                body.collision_threshold = next.collision_threshold;
            }
            body.fast_rotation = next.fast_rotation;
            body.fast_collisions = next.fast_collisions;
            body.recycle_contacts = next.recycle_contacts;
            body.can_sleep = next.can_sleep;
            body.awake = next.awake;
            if !body.awake {
                body.stop();
            }
            if body.enabled != next.enabled {
                body.enabled = next.enabled;
                if body.enabled {
                    body.wake();
                } else {
                    body.clear();
                }
            }
            if body.awake {
                body.sleep_time = 0.;
            }
            body.world_drawing = next.world_drawing;
            self.invalidate_body(id);
        } else if refresh {
            self.refresh_mass(id)?;
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    // 6000.7 Linux 0x14ebdca rejects targets outside [0, 2].
    // 0x14ec201 checks only finiteness: negative depth is valid.
    for suffix in ["WorldDrawing", "DrawTarget", "DrawDepth"] {
        for write in [false, true] {
            let op = if write { "Set" } else { "Get" };
            api.bind(
                vm,
                e,
                &format!("PhysicsBody_{op}{suffix}_Injected"),
                if write { 2 } else { 1 },
                move |e, vm, a| {
                    let id = body_id(vm, &a[0])?;
                    let mut g = store(e)?;
                    let Some(b) = g.dynamics.bodies.get_mut(&id) else {
                        e.warn("Drawing property on invalid PhysicsBody");
                        return Ok(if write {
                            None
                        } else if suffix == "DrawDepth" {
                            Some(Value::F32(0.))
                        } else {
                            Some(Value::I32(0))
                        });
                    };
                    if !write {
                        return Ok(match suffix {
                            "WorldDrawing" => boolean(b.world_drawing),
                            "DrawTarget" => Some(Value::I32(b.draw_target)),
                            _ => Some(Value::F32(b.draw_depth)),
                        });
                    }
                    match suffix {
                        "WorldDrawing" => b.world_drawing = bool_arg(&a[1])?,
                        "DrawTarget" => {
                            let target = a[1].as_i32()?;
                            if (0..=2).contains(&target) {
                                b.draw_target = target;
                            }
                        }
                        _ => {
                            let depth = f32_arg(&a[1])?;
                            if depth.is_finite() {
                                b.draw_depth = depth;
                            }
                        }
                    }
                    Ok(None)
                },
            );
        }
    }

    api.bind(
        vm,
        e,
        "PhysicsBody_ReadDefinition_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let g = store(e)?;
            let row = match g.dynamics.bodies.get(&id) {
                Some(body) => body.definition(api, e, vm)?,
                None => {
                    e.warn("Definition read on invalid PhysicsBody");
                    defaults(api, e, vm)?
                }
            };
            put(vm, &a[1], row)?;
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsBody_WriteDefinition_Injected",
        3,
        |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let row = deref(vm, &a[1])?;
            let extended = bool_arg(&a[2])?;
            store(e)?.dynamics.write_body(e, vm, id, &row, extended)?;
            Ok(None)
        },
    );
}
