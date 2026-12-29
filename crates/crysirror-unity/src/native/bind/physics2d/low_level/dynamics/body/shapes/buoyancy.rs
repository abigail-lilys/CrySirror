// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.6+ submerged forces. In the Linux 6000.7 player the body,
//! shape and overlap calls all reach 0x14fdd20. Damping is capped per body
//! after filtering and grouping, even when the input is a span of shapes.
use super::*;

struct Fluid {
    surface: Vec2,
    normal: Vec2,
    density: f32,
    current: Vec2,
    linear: f32,
    angular: f32,
    mask: i64,
    triggers: bool,
    dt: f32,
}

impl Fluid {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value, dt: &Value) -> R<Self> {
        let surface = vector(e, vm, v, "m_SurfacePosition")?;
        let normal = vector(e, vm, v, "m_SurfaceNormal")?;
        let direction = rotation(e, vm, &member(vm, v, "m_FlowDirection")?)?;
        let scalar = |n| finite(f32_arg(&member(vm, v, n)?)?);
        let density = scalar("m_Density")?;
        let mask = member(vm, &member(vm, v, "m_Mask")?, "bitMask")?.as_i64()?;
        let dt = finite(f32_arg(dt)?)?;
        if !surface.is_finite()
            || !normal.is_finite()
            || normal.length_squared() <= 1.1754944e-35
            || density <= 0.0
            || mask == 0
            || dt <= 0.0
        {
            return Err(host("invalid buoyancy input"));
        }
        Ok(Self {
            surface,
            normal: normal.normalize(),
            density,
            mask,
            dt,
            current: direction * scalar("m_FlowSpeed")?,
            linear: nonnegative(scalar("m_LinearDamping")?)?,
            angular: nonnegative(scalar("m_AngularDamping")?)?,
            triggers: bool_arg(&member(vm, v, "m_UseTriggers")?)?,
        })
    }

    fn apply(
        &self,
        state: &mut State,
        id: u64,
        selected: Option<&[u64]>,
        bounds: Option<(Vec2, Vec2)>,
    ) -> R<()> {
        let b = state
            .bodies
            .get_mut(&id)
            .ok_or_else(|| host("invalid buoyancy body"))?;
        if b.kind != DYNAMIC || !b.enabled {
            return Ok(());
        }
        let gravity = state
            .worlds
            .get(&b.world)
            .ok_or_else(|| host("invalid buoyancy world"))?
            .gravity
            * b.gravity;
        let normal = Vec2::new(b.rot.x, -b.rot.y).rotate(self.normal);
        let height = self.normal.dot(self.surface - b.position);
        let pressure = self.current - self.density * gravity;
        let mut area = 0.0;
        let mut force = Vec2::ZERO;
        let mut torque = 0.0;
        for &key in selected.unwrap_or(&b.shapes) {
            let s = state.shapes.get(key)?;
            if s.def.density <= 0.0 || !s.def.contact.force_target(self.mask, self.triggers) {
                continue;
            }
            if let Some((lo, hi)) = bounds {
                let (min, max) = s.collider.bounds(b.position, b.rot);
                if min.cmpgt(hi).any() || max.cmplt(lo).any() {
                    continue;
                }
            }
            let (a, m) = s.collider.displaced(normal, height);
            if a < f32::EPSILON {
                continue;
            }
            area += a;
            let f = pressure * a;
            if f.length_squared() > f32::EPSILON {
                force += f;
                torque += b.rot.rotate(m - b.mass.center * a).perp_dot(pressure);
            }
        }
        if area == 0.0 {
            return Ok(());
        }
        // Translation and spin have separate one-step limits. Linear
        // damping acts at the mass centre, not at the submerged centroid.
        let drag = (self.current - b.v) * (self.linear * area).min(b.mass.kg / self.dt);
        let spin = -b.omega * (self.angular * area).min(b.mass.inertia / self.dt);
        if drag.length_squared() > f32::EPSILON {
            force += drag;
        }
        if spin * spin > f32::EPSILON {
            torque += spin;
        }
        if !(b.force + force).is_finite() || !(b.torque + torque).is_finite() {
            return Err(host("buoyancy load overflow"));
        }
        if !b.awake {
            let dv = if b.mass.kg > 0.0 {
                (gravity + force / b.mass.kg).length() * self.dt
            } else {
                0.0
            };
            let dw = if b.mass.inertia > 0.0 {
                torque.abs() * self.dt / b.mass.inertia
            } else {
                0.0
            };
            if dv.max(dw) <= b.sleep_threshold {
                return Ok(());
            }
        }
        if force != Vec2::ZERO || torque != 0.0 {
            b.apply(force, torque, false, !b.awake);
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for body in [true, false] {
        let kind = if body { "Body" } else { "Shape" };
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_ApplyBuoyancy_Injected"),
            3,
            move |e, vm, a| {
                let fluid = Fluid::read(e, vm, &a[0], &a[2])?;
                let records = batch::records(vm, &a[1], 8)?;
                let ids = records
                    .chunks_exact(8)
                    .map(|row| u64::from_le_bytes(row.try_into().unwrap()));
                let state = &mut store(e)?.dynamics;
                if body {
                    for id in ids {
                        fluid.apply(state, id, None, None)?;
                    }
                } else {
                    let mut groups = BTreeMap::<u64, Vec<u64>>::new();
                    for key in ids {
                        let id = state.shapes.get(key)?.body;
                        groups.entry(id).or_default().push(key);
                    }
                    for (id, keys) in groups {
                        fluid.apply(state, id, Some(&keys), None)?;
                    }
                }
                Ok(None)
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsBody_ApplyBuoyancyOverlap_Injected",
        4,
        |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let lo = vector(e, vm, &a[1], "m_LowerBound")?;
            let hi = vector(e, vm, &a[1], "m_UpperBound")?;
            if !lo.is_finite() || !hi.is_finite() || lo.cmpgt(hi).any() {
                return Err(host("invalid buoyancy AABB"));
            }
            let fluid = Fluid::read(e, vm, &a[2], &a[3])?;
            let state = &mut store(e)?.dynamics;
            state.world(world)?;
            let ids: Vec<_> = state
                .bodies
                .iter()
                .filter_map(|(&id, b)| {
                    (b.world == world && b.enabled && b.kind == DYNAMIC).then_some(id)
                })
                .collect();
            for id in ids {
                fluid.apply(state, id, None, Some((lo, hi)))?;
            }
            Ok(None)
        },
    );
}
