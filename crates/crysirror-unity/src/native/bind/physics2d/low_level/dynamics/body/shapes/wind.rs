// SPDX-License-Identifier: MPL-2.0
//! The old ABI addresses one shape. From 6000.6 the same force can
//! target shapes, bodies or a world-space box, filtered per shape.
use super::*;

struct Wind {
    air: Vec2,
    drag: f32,
    lift: f32,
    wake: bool,
    filter: Option<(i64, bool)>,
}
impl Wind {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let air = vector(e, vm, v, "m_Force")?;
        if !air.is_finite() {
            return Err(host("invalid wind vector"));
        }
        let mask = member(vm, &member(vm, v, "m_Mask")?, "bitMask")?.as_i64()?;
        let triggers = bool_arg(&member(vm, v, "m_UseTriggers")?)?;
        Ok(Self {
            air,
            drag: finite(f32_arg(&member(vm, v, "m_Drag")?)?)?,
            lift: finite(f32_arg(&member(vm, v, "m_Lift")?)?)?,
            wake: true,
            filter: Some((mask, triggers)),
        })
    }
    fn apply(&self, b: &mut Body, s: &Attached) -> R<()> {
        if b.kind != DYNAMIC
            || !b.enabled
            || (!self.wake && !b.awake)
            || self
                .filter
                .is_some_and(|(mask, t)| !s.def.contact.force_target(mask, t))
        {
            return Ok(());
        }
        let offset = b.rot.rotate(s.collider.center() - b.mass.center);
        let flow = self.air - self.drag * (b.v + b.omega * offset.perp());
        if let Some((force, torque)) = s.collider.wind_load(b.rot, b.mass.center, flow, self.lift) {
            if !(b.force + force).is_finite() || !(b.torque + torque).is_finite() {
                return Err(host("wind load overflow"));
            }
            b.apply(force, torque, false, self.wake);
        }
        Ok(())
    }
    fn shape(&self, state: &mut State, id: u64) -> R<()> {
        let s = state.shapes.get(id)?;
        let b = state
            .bodies
            .get_mut(&s.body)
            .ok_or_else(|| host("invalid wind target"))?;
        self.apply(b, s)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    if !e.since(6000, 6) {
        api.bind(vm, e, "PhysicsShape_ApplyWind_Injected", 5, |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let air = e.layouts.vec2(vm, &a[1])?;
            if !air.is_finite() {
                return Err(host("invalid wind vector"));
            }
            let wind = Wind {
                air,
                drag: finite(f32_arg(&a[2])?)?,
                lift: finite(f32_arg(&a[3])?)?,
                wake: bool_arg(&a[4])?,
                filter: None,
            };
            wind.shape(&mut store(e)?.dynamics, id)?;
            Ok(None)
        });
        return;
    }
    for body in [false, true] {
        let kind = if body { "Body" } else { "Shape" };
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_ApplyWind_Injected"),
            2,
            move |e, vm, a| {
                let wind = Wind::read(e, vm, &a[0])?;
                let ids = batch::records(vm, &a[1], 8)?;
                let state = &mut store(e)?.dynamics;
                for row in ids.chunks_exact(8) {
                    let key = u64::from_le_bytes(row.try_into().unwrap());
                    if body {
                        let b = state
                            .bodies
                            .get_mut(&key)
                            .ok_or_else(|| host("invalid wind body"))?;
                        for k in 0..b.shapes.len() {
                            let s = state.shapes.get(b.shapes[k])?;
                            wind.apply(b, s)?;
                        }
                    } else {
                        wind.shape(state, key)?;
                    }
                }
                Ok(None)
            },
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsBody_ApplyWindOverlap_Injected",
        3,
        |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let lo = vector(e, vm, &a[1], "m_LowerBound")?;
            let hi = vector(e, vm, &a[1], "m_UpperBound")?;
            if !lo.is_finite() || !hi.is_finite() || lo.cmpgt(hi).any() {
                return Err(host("invalid wind AABB"));
            }
            let wind = Wind::read(e, vm, &a[2])?;
            let state = &mut store(e)?.dynamics;
            state.world(world)?;
            for b in state
                .bodies
                .values_mut()
                .filter(|b| b.world == world && b.enabled && b.kind == DYNAMIC)
            {
                for k in 0..b.shapes.len() {
                    let s = state.shapes.get(b.shapes[k])?;
                    let (min, max) = s.collider.bounds(b.position, b.rot);
                    if min.cmple(hi).all() && lo.cmple(max).all() {
                        wind.apply(b, s)?;
                    }
                }
            }
            Ok(None)
        },
    );
}
