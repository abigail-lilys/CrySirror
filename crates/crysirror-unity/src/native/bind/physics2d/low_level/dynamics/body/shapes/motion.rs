// SPDX-License-Identifier: MPL-2.0
//! Linux x64 6000.7: PhysicsBody_SetTransformTarget (0x15ed300),
//! PhysicsWorld_Explode (0x16876a0) and per-shape callback (0x15b77d0).
use super::*;

fn target(body: &mut Body, shapes: &Shapes, position: Vec2, rot: Vec2, dt: f32) -> R<()> {
    if body.kind == STATIC || !body.enabled {
        return Ok(());
    }
    // Velocity refers to the center of mass. Rotating an off-center body
    // about the origin requires translation even with coincident origins.
    let delta = position + rot.rotate(body.mass.center) - body.center();
    let velocity = delta * dt.recip();
    let angle = body.rot.perp_dot(rot).atan2(body.rot.dot(rot));
    let angular = angle * dt.recip();
    if !body.awake {
        let mut extent = 0.0f32;
        for &key in &body.shapes {
            extent = extent.max(shapes.get(key)?.collider.outer_extent(body.mass.center));
        }
        if velocity.length() + angular.abs() * extent < body.sleep_threshold {
            return Ok(());
        }
        body.wake();
    }
    body.v = velocity;
    body.omega = angular;
    Ok(())
}

struct Explosion {
    mask: i64,
    center: Vec2,
    triggers: bool,
    radius: f32,
    falloff: f32,
    impulse: f32,
}

impl Explosion {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let mask = member(vm, &member(vm, v, "m_HitCategories")?, "bitMask")?.as_i64()?;
        let center = vector(e, vm, v, "m_Position")?;
        let triggers = e.since(6000, 7) && bool_arg(&member(vm, v, "m_UseTriggers")?)?;
        Ok(Self {
            mask,
            center,
            triggers,
            radius: f32_arg(&member(vm, v, "m_Radius")?)?,
            falloff: f32_arg(&member(vm, v, "m_Falloff")?)?,
            impulse: f32_arg(&member(vm, v, "m_ImpulsePerLength")?)?,
        })
    }

    fn apply(&self, body: &mut Body, shapes: &Shapes) -> R<()> {
        if body.kind != DYNAMIC || !body.enabled {
            return Ok(());
        }
        let center = Vec2::new(body.rot.x, -body.rot.y).rotate(self.center - body.position);
        let limit = self.radius + self.falloff;
        for i in 0..body.shapes.len() {
            let shape = shapes.get(body.shapes[i])?;
            if !shape.def.contact.force_target(self.mask, self.triggers) {
                continue;
            }
            let collider = &shape.collider;
            let (_, nearest) = collider.point(Vec2::ZERO, Vec2::X, center);
            let distance = center.distance(nearest);
            if distance > limit {
                continue;
            }
            // If the source lies inside the collider the distance is zero,
            // but the impulse acts through that shape's own centroid.
            let point = if distance == 0.0 {
                collider.center()
            } else {
                nearest
            };
            let ray = point - center;
            let direction = if ray.length_squared() <= (10.0 * f32::EPSILON).powi(2) {
                Vec2::X
            } else {
                ray.normalize()
            };
            let factor = if self.falloff > 0.0 && distance > self.radius {
                ((limit - distance) / self.falloff).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let strength = collider.width(direction.perp()) * self.impulse * factor;
            let impulse = direction * strength;
            let torque = (point - body.mass.center).perp_dot(impulse);
            body.apply(body.rot.rotate(impulse), torque, true, !body.awake);
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsBody_SetTransformTarget_Injected",
        3,
        |e, vm, a| {
            let key = body_id(vm, &a[0])?;
            let position = vector(e, vm, &a[1], "position")?;
            let rot = rotation(e, vm, &member(vm, &a[1], "rotation")?)?;
            let dt = f32_arg(&a[2])?;
            let state = &mut store(e)?.dynamics;
            let b = state
                .bodies
                .get_mut(&key)
                .ok_or_else(|| host("invalid physics body"))?;
            if position.is_finite() && dt.is_finite() && dt > 0.0 {
                target(b, &state.shapes, position, rot, dt)?;
            }
            Ok(None)
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetDefaultExplosionDefinition_Injected",
        1,
        move |e, vm, a| {
            let mask = named(
                e,
                vm,
                &api.name("PhysicsMask"),
                &[("bitMask", Value::I64(-1))],
            )?;
            let value = named(
                e,
                vm,
                &api.name("PhysicsWorld+ExplosionDefinition"),
                &[("m_HitCategories", mask)],
            )?;
            put(vm, &a[0], value)?;
            Ok(None)
        },
    );
    api.bind(vm, e, "PhysicsWorld_Explode_Injected", 2, |e, vm, a| {
        let id = world_id(vm, &a[0])?;
        let blast = Explosion::read(e, vm, &a[1])?;
        let state = &mut store(e)?.dynamics;
        state.world(id)?;
        if blast.center.is_finite()
            && blast.radius.is_finite()
            && blast.radius >= 0.
            && blast.falloff.is_finite()
            && blast.falloff >= 0.
            && blast.impulse.is_finite()
        {
            for body in state.bodies.values_mut().filter(|b| b.world == id) {
                blast.apply(body, &state.shapes)?;
            }
        }
        Ok(None)
    });
}
