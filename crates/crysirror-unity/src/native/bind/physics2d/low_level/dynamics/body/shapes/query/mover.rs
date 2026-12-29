// SPDX-License-Identifier: MPL-2.0
//! WorldMover uses a virtual capsule. Its translation is driven by the
//! target position. Velocity is an independent input clipped on return.
use super::*;
struct Plane {
    normal: Vec2,
    penetration: f32,
    limit: f32,
    clip: bool,
    push: f32,
}

// Player 6000.7, 15d7e80. Accumulate a bounded push for each plane.
// A push may decrease again after another plane changes the translation.
fn project(mut delta: Vec2, planes: &mut [Plane], slop: f32) -> Vec2 {
    for _ in 0..20 {
        let mut change = 0.;
        for p in planes.iter_mut() {
            let d = p.normal.dot(delta) - p.penetration + slop;
            let push = (p.push - d).clamp(0., p.limit);
            let step = push - p.push;
            delta += step * p.normal;
            p.push = push;
            change += step.abs();
        }
        if change < slop {
            break;
        }
    }
    delta
}

struct Mover {
    geometry: Collider,
    pos: Vec2,
    rot: Vec2,
    target: Vec2,
    velocity: Vec2,
    overlaps: Filter,
    casts: Filter,
    iterations: usize,
    tolerance: f32,
    collect: bool,
    contacts: Vec<(u64, Vec2, Vec2)>,
}

impl Mover {
    fn read(e: &Engine, vm: &mut Runtime, world: u32, input: &Value) -> R<Self> {
        let geometry = Collider::read(1, e, vm, &member(vm, input, "m_Geometry")?)?;
        let (pos, rot) = pose(e, vm, &member(vm, input, "m_Transform")?)?;
        let target = vector(e, vm, input, "m_TargetPosition")?;
        let velocity = vector(e, vm, input, "m_Velocity")?;
        let tolerance = f32_arg(&member(vm, input, "m_MoveTolerance")?)?;
        let iterations = member(vm, input, "m_MaxIterations")?.as_i32()? as usize;
        if !target.is_finite()
            || !velocity.is_finite()
            || !tolerance.is_finite()
            || tolerance < 0.01
            || iterations > crate::MAX_OBJECTS
        {
            return Err(host("invalid physics mover parameters"));
        }
        let filter = |field| Filter::from_value(e, vm, &member(vm, input, field)?, world, 0);
        Ok(Self {
            geometry,
            pos,
            rot,
            target,
            velocity,
            iterations,
            tolerance,
            overlaps: filter("m_OverlapFilter")?,
            casts: filter("m_CastFilter")?,
            collect: bool_arg(&member(vm, input, "m_CollisionResults")?)?,
            contacts: vec![],
        })
    }
    fn solve(&mut self, state: &State) -> R<()> {
        let mut planes = Vec::new();
        for _ in 0..self.iterations {
            planes.clear();
            let capsule = self.geometry.mover_at(self.pos, self.rot);
            for (id, c, p, r) in self.overlaps.candidates(state) {
                if let Some((point, normal, penetration)) = c.mover_plane(p, r, capsule) {
                    let def = &state.shapes.get(id)?.def;
                    planes.push(Plane {
                        normal,
                        penetration,
                        limit: def.push_limit,
                        clip: def.clip_velocity,
                        push: 0.,
                    });
                    if self.collect {
                        record(&mut self.contacts, id, point, normal)?;
                    }
                }
            }
            let delta = project(
                self.target - self.pos,
                &mut planes,
                state.settings.linear_slop(),
            );
            let motion = capsule.slide(delta);
            let mut fraction = 1.;
            for (id, c, p, r) in self.casts.candidates(state) {
                if let Some((t, point, normal)) = c.world_cast(p, r, motion, false) {
                    // 15b5e22 ignores hits at the cast origin for clipping.
                    if t > fraction {
                        continue;
                    }
                    if t > 0. {
                        fraction = t;
                    }
                    if self.collect {
                        record(&mut self.contacts, id, point, normal)?;
                    }
                }
            }
            let step = fraction * delta;
            self.pos += step;
            if step.length_squared() < self.tolerance * self.tolerance {
                break;
            }
        }
        // Only planes active during the final projection can remove the
        // component of velocity pointing into a surface (15d8080).
        for p in planes {
            if p.clip && p.push != 0. {
                self.velocity -= p.normal * self.velocity.dot(p.normal).min(0.);
            }
        }
        Ok(())
    }
}
fn record(out: &mut Vec<(u64, Vec2, Vec2)>, id: u64, p: Vec2, n: Vec2) -> R<()> {
    if out.len() >= crate::MAX_OBJECTS {
        return Err(host("mover contact limit"));
    }
    out.push((id, p, n));
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsWorld_CastMover_Injected",
        3,
        move |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let mut mover = Mover::read(e, vm, world, &a[1])?;
            {
                let mut g = store(e)?;
                g.dynamics.world(world)?;
                mover.solve(&g.dynamics)?;
            }
            let mut transform = member(vm, &a[1], "m_Transform")?;
            let position = e.layouts.new_vec2(vm, mover.pos)?;
            definition::set(vm, &mut transform, "position", position)?;
            let velocity = e.layouts.new_vec2(vm, mover.velocity)?;
            // MoverCollision is a blittable shape handle and two Vector2s.
            let mut data = Vec::with_capacity(mover.contacts.len() * 24);
            for (id, p, n) in mover.contacts {
                data.extend_from_slice(&id.to_le_bytes());
                for x in [p.x, p.y, n.x, n.y] {
                    data.extend_from_slice(&x.to_le_bytes());
                }
            }
            let allocator = Value::I32(if data.is_empty() { 1 } else { 2 });
            api.buffer_with(e, vm, &allocator, &data, 24, |vm, buffer| {
                put_fields(
                    vm,
                    &a[2],
                    &[
                        ("m_Transform", transform),
                        ("m_Velocity", velocity),
                        ("m_CollisionResults", buffer),
                    ],
                )
            })
        },
    )
}
