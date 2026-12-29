// SPDX-License-Identifier: MPL-2.0
//! Scene contacts are resolved during the particle step. Both rendering and
//! script queries consume that step, including hits on particles killed by it.
use super::*;
use crate::native::{
    anyhow_err,
    bind::{core, entity_ids, extras, physics},
};
use crysirror_physics::{Pose, Shape, ShapeQuery, SurfaceHit};
use crysirror_vfx::Particle;
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
struct Hit {
    point: Vec3,
    normal: Vec3,
    velocity: Vec3,
    instance: i32,
}
#[derive(Default)]
pub(super) struct Frame {
    number: i32,
    pub(super) rows: Vec<Particle>,
    by_object: BTreeMap<i32, Vec<Hit>>,
    sent: BTreeSet<i32>,
}
enum Surface {
    Plane {
        origin: Vec3,
        normal: Vec3,
    },
    World {
        query: ShapeQuery,
        min: Vec3,
        max: Vec3,
    },
}
struct Target {
    go: i32,
    instance: i32,
    surface: Surface,
}
pub(super) struct Step {
    fields: Fields,
    transform: Mat4,
    inverse: Mat4,
    targets: Vec<Target>,
    events: BTreeMap<i32, Vec<Hit>>,
}

impl Step {
    fn new(e: &Engine, vm: &mut Runtime, id: i32, fields: Fields, p: &Published) -> R<Self> {
        let transform = Mat4::from_scale(Vec3::new(-1., 1., 1.))
            * if p.local { p.engine } else { Mat4::IDENTITY };
        let mut targets = Vec::new();
        if fields.int("type") == Some(1) {
            let mask = fields
                .fields("collidesWith")
                .and_then(|v| v.int("m_Bits"))
                .or_else(|| fields.int("collidesWith"))
                .unwrap_or(-1) as i32;
            let limit = fields.int("maxCollisionShapes").unwrap_or(256).max(0) as usize;
            let dynamic = fields.bool("collidesWithDynamic").unwrap_or(true);
            for c in physics::geometry::eligible(e, mask, false)? {
                if targets.len() >= limit {
                    break;
                }
                let (go, instance) = {
                    let w = e.world()?;
                    let go = w.owner(c)?;
                    if !dynamic
                        && w.go(go)?
                            .components
                            .iter()
                            .any(|&v| w.objects.get(&v).is_some_and(|o| o.class == 54))
                    {
                        continue;
                    }
                    (go, w.instance_id(c)?)
                };
                let Some(query) = physics::geometry::placed(e, vm, c)? else {
                    continue;
                };
                let (min, max) = query.bounds();
                targets.push(Target {
                    go,
                    instance,
                    surface: Surface::World { query, min, max },
                });
            }
        } else {
            let file = props::with_fields(e, id, |_, file| file)?;
            let planes: Vec<_> = if let Some(rows) = fields.array("m_Planes") {
                rows.iter().collect()
            } else {
                (0..6)
                    .filter_map(|i| fields.get(&format!("plane{i}")))
                    .collect()
            };
            for plane in planes {
                let managed::Value::PPtr(ptr) = plane else {
                    continue;
                };
                let value = props::resolve_pointer(e, vm, file, Some(*ptr))?;
                let w = e.world()?;
                let Some(tr) = w.try_id(&value) else { continue };
                let origin = w.world_matrix(tr)?.transform_point3(Vec3::ZERO);
                let normal = w.world_rotation(tr)? * Vec3::Y;
                targets.push(Target {
                    go: w.owner(tr)?,
                    instance: 0,
                    surface: Surface::Plane { origin, normal },
                });
            }
        }
        Ok(Self {
            fields,
            transform,
            inverse: transform.inverse(),
            targets,
            events: BTreeMap::new(),
        })
    }

    fn coefficient(&self, name: &str, p: &Particle, default: f32) -> f32 {
        let Some(curve) = self.fields.fields(name) else {
            return self.fields.float(name).map_or(default, |v| v as f32);
        };
        let [lo, hi] = crate::particles::MinMax(curve).range((p.age / p.lifetime).clamp(0., 1.));
        let fraction = (p.id as u32).wrapping_mul(0x9e3779b9) as f32 / u32::MAX as f32;
        lo + (hi - lo) * fraction
    }

    pub(super) fn resolve(&mut self, p: &mut Particle) -> anyhow::Result<bool> {
        if self.targets.is_empty() {
            return Ok(false);
        }
        let from = self.transform.transform_point3(p.previous_position.into());
        let to = self.transform.transform_point3(p.position.into());
        let delta = to - from;
        let length = delta.length();
        if !length.is_finite() || length <= f32::EPSILON {
            return Ok(false);
        }
        let direction = delta / length;
        let radius =
            0.5 * p.size[0].abs() * self.fields.float("radiusScale").unwrap_or(1.).max(0.) as f32;
        let lo = from.min(to) - Vec3::splat(radius);
        let hi = from.max(to) + Vec3::splat(radius);
        let mut ball = None;
        let mut nearest = None;
        let mut distance = length;
        for target in &self.targets {
            let hit = match &target.surface {
                Surface::Plane { origin, normal } => {
                    let closing = -direction.dot(*normal);
                    let gap = (from - *origin).dot(*normal) - radius;
                    if closing <= 0. || gap < -radius || gap > closing * distance {
                        continue;
                    }
                    let distance = gap.max(0.) / closing;
                    Some(SurfaceHit {
                        point: from + direction * distance - *normal * (radius + gap.min(0.)),
                        normal: *normal,
                        distance,
                        triangle: None,
                    })
                }
                Surface::World { query, min, max } => {
                    if hi.cmplt(*min).any() || lo.cmpgt(*max).any() {
                        continue;
                    }
                    if radius > 0. {
                        let point = query.closest_point(from);
                        let diff = from - point;
                        if diff.length_squared() <= radius * radius && diff.dot(direction) < 0. {
                            Some(SurfaceHit {
                                point,
                                normal: diff.normalize(),
                                distance: 0.,
                                triangle: None,
                            })
                        } else {
                            if ball.is_none() {
                                ball = Some(ShapeQuery::new(
                                    &Shape::Ball { radius },
                                    Pose {
                                        translation: from,
                                        rotation: Quat::IDENTITY,
                                    },
                                )?)
                            }
                            ball.as_ref().unwrap().sweep(direction, distance, query)?
                        }
                    } else {
                        query.ray_from_outside(from, direction, distance, false)
                    }
                }
            };
            if let Some(h) = hit
                && h.normal.dot(direction) < 0.
                && (nearest.is_none() || h.distance < distance)
            {
                distance = h.distance;
                nearest = Some((target, h));
            }
        }
        let Some((target, hit)) = nearest else {
            return Ok(false);
        };
        let velocity = self.transform.transform_vector3(p.velocity.into());
        let normal = hit.normal;
        if self.fields.bool("collisionMessages").unwrap_or(false) {
            self.events.entry(target.go).or_default().push(Hit {
                point: hit.point,
                normal,
                velocity,
                instance: target.instance,
            });
        }
        let bounce = self.coefficient("m_Bounce", p, 1.).max(0.);
        let damp = self.coefficient("m_Dampen", p, 0.).clamp(0., 1.);
        let loss = self
            .coefficient("m_EnergyLossOnCollision", p, 0.)
            .clamp(0., 1.);
        let out =
            (velocity - normal * ((1. + bounce) * velocity.dot(normal).min(0.))) * (1. - damp);
        let speed = out.length();
        p.position = self
            .inverse
            .transform_point3(hit.point + normal * radius)
            .to_array();
        p.velocity = self.inverse.transform_vector3(out).to_array();
        p.age += p.lifetime * loss;
        if speed < self.fields.float("minKillSpeed").unwrap_or(0.) as f32
            || speed > self.fields.float("maxKillSpeed").unwrap_or(f64::INFINITY) as f32
        {
            p.age = p.lifetime
        }
        Ok(true)
    }
}

pub(super) fn enabled(e: &Engine, id: i32) -> R<bool> {
    if let Some((v, _, Some(_))) = e
        .particles()?
        .values
        .get(&(id, "CollisionModule.enabled".to_owned()))
    {
        return bool_arg(v);
    }
    Ok(props::get_num(e, id, "CollisionModule.enabled", 0.)? != 0.)
}

pub(super) fn advance(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if !enabled(e, id)? {
        e.particles()?.contacts.remove(&id);
        return Ok(());
    }
    let fields = effective_fields(e, vm, id)?;
    let Some(module) = fields.fields("CollisionModule") else {
        return Ok(());
    };
    if module.int("type") == Some(1) && module.int("collisionMode") == Some(1) {
        e.particles()?.contacts.remove(&id);
        return Ok(());
    }
    let Some(p) = particle_io_frame(e, vm, id)? else {
        return Ok(());
    };
    let mut step = Step::new(e, vm, id, module.clone(), &p)?;
    let rows = if let Some((_, mut list)) = explicit(e, id)? {
        let now = elapsed(e, id)?;
        let restarts = playback(e, id)?.restarts;
        let mut state = e.particles()?;
        let start = state.explicit_time.get(&id).copied().unwrap_or(now);
        if now > start && now.is_finite() && !list.is_empty() {
            let emitter = state
                .published
                .get(&id)
                .and_then(|s| {
                    s.system
                        .emitters
                        .first()
                        .map(|em| em.compile(&s.system.parameters))
                })
                .transpose()
                .map_err(anyhow_err)?;
            let mut dt = now - start;
            while dt > 1e-9 && !list.is_empty() {
                let seconds = dt.min(1. / 60.);
                for row in &mut list {
                    if let Some(em) = &emitter {
                        crysirror_vfx::update_particle(
                            row,
                            em,
                            p.engine.to_cols_array_2d(),
                            seconds as f32,
                            (now - dt) as f32,
                        )
                        .map_err(anyhow_err)?;
                    } else {
                        row.previous_position = row.position;
                        row.position = (Vec3::from(row.position)
                            + Vec3::from(row.velocity) * seconds as f32)
                            .into();
                        row.age += seconds as f32;
                    }
                    step.resolve(row).map_err(anyhow_err)?;
                }
                list.retain(|v| v.age < v.lifetime);
                dt -= seconds;
            }
            state.explicit_revision += 1;
            let revision = state.explicit_revision;
            state
                .explicit
                .insert(id, (restarts, revision, list.clone()));
        }
        state.explicit_time.insert(id, now);
        list
    } else {
        simulate(e, id, Some(&mut step))?
    };
    let number = e.clock()?.frame;
    let mut s = e.particles()?;
    let f = s.contacts.entry(id).or_default();
    if number != f.number {
        *f = Frame {
            number,
            ..Frame::default()
        }
    }
    f.rows = rows;
    for (go, hits) in step.events {
        f.by_object.entry(go).or_default().extend(hits)
    }
    Ok(())
}

pub(crate) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    let ids = {
        let w = e.world()?;
        let state = e.particles()?;
        w.component_ids(198)
            .iter()
            .copied()
            .filter(|id| {
                state.published.contains_key(id)
                    || state.explicit.contains_key(id)
                    || state.scripted.contains_key(id)
            })
            .collect::<Vec<_>>()
    };
    for id in ids {
        let go = {
            let w = e.world()?;
            if !w.objects.contains_key(&id) {
                continue;
            }
            let go = w.owner(id)?;
            if !w.active_in_hierarchy(go) {
                continue;
            }
            go
        };
        advance(e, vm, id)?;
        let number = e.clock()?.frame;
        let others = {
            let mut state = e.particles()?;
            let Some(f) = state.contacts.get_mut(&id).filter(|f| f.number == number) else {
                continue;
            };
            f.by_object
                .keys()
                .copied()
                .filter(|o| f.sent.insert(*o))
                .collect::<Vec<_>>()
        };
        for other in others {
            for (receiver, sender) in [(go, other), (other, go)] {
                let arg = {
                    let w = e.world()?;
                    if !w.objects.contains_key(&sender) || !w.objects.contains_key(&receiver) {
                        continue;
                    }
                    w.wrapper(sender)?
                };
                core::send_message(e, vm, receiver, "OnParticleCollision", &arg, false, false)?;
            }
        }
    }
    Ok(())
}

const EVENT: &str = "UnityEngine.ParticleCollisionEvent";
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const EXT: &str = "UnityEngine.ParticleSystemExtensionsImpl";
    on(
        vm,
        e,
        EXT,
        &["GetSafeCollisionEventSize"],
        1,
        true,
        |e, _, a| {
            let ps = e.world()?.id(&a[0])?;
            let number = e.clock()?.frame;
            let state = e.particles()?;
            let n = state
                .contacts
                .get(&ps)
                .filter(|f| f.number == number)
                .map_or(0, |f| f.by_object.values().map(Vec::len).sum::<usize>());
            Ok(Some(Value::I32(n as i32)))
        },
    );
    for (name, array) in [
        ("GetCollisionEvents", false),
        ("GetCollisionEventsDeprecated", true),
    ] {
        on(vm, e, EXT, &[name], 3, true, move |e, vm, a| {
            let (ps, go) = {
                let w = e.world()?;
                (w.id(&a[0])?, w.id(&a[1])?)
            };
            let number = e.clock()?.frame;
            let hits = e
                .particles()?
                .contacts
                .get(&ps)
                .filter(|f| f.number == number)
                .and_then(|f| f.by_object.get(&go))
                .cloned()
                .unwrap_or_default();
            let mut values = Vec::with_capacity(hits.len());
            if !hits.is_empty() {
                let layout = e.layouts.get(vm, EVENT)?;
                let entity = layout.fields.iter().any(|f| {
                    vm.assembly(f.assembly)
                        .and_then(|a| a.field(f.token))
                        .is_ok_and(|f| f.name == "m_ColliderEntityId")
                });
                for hit in hits {
                    let position = e.layouts.new_vec3(vm, hit.point)?;
                    let normal = e.layouts.new_vec3(vm, hit.normal)?;
                    let velocity = e.layouts.new_vec3(vm, hit.velocity)?;
                    values.push(physics::named(
                        e,
                        vm,
                        EVENT,
                        &[
                            ("m_Intersection", position),
                            ("m_Normal", normal),
                            ("m_Velocity", velocity),
                            (
                                if entity {
                                    "m_ColliderEntityId"
                                } else {
                                    "m_ColliderInstanceID"
                                },
                                Value::I32(hit.instance),
                            ),
                        ],
                    )?);
                }
            }
            let count = if array {
                extras::fill_array(vm, &a[2], values)?
            } else {
                let n = values.len();
                vm.list_assign(a[2].as_object()?, values)?;
                n as i32
            };
            Ok(Some(Value::I32(count)))
        });
    }
    on(
        vm,
        e,
        EVENT,
        &["InstanceIDToCollider", "InstanceIDToColliderComponent"],
        1,
        true,
        |e, vm, a| {
            let instance = entity_ids::decode(vm, &a[0])?;
            let w = e.world()?;
            let id = w.generation_from_instance_id(instance).filter(|id| {
                w.objects
                    .get(id)
                    .is_some_and(|o| physics::geometry::collider_class(o.class))
            });
            Ok(Some(w.wrapper_opt(id)))
        },
    );
}

#[cfg(test)]
pub(crate) mod tests;
