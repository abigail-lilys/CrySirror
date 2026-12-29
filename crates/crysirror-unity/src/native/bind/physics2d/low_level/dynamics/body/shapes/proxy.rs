// SPDX-License-Identifier: MPL-2.0
//! The bounds getter unions the three broad-phase tree roots (6000.7
//! Linux 0x16a09c9..16a0c76). Since our broad phase sweeps the shapes,
//! retain the leaf boxes and reduce them on demand instead of building
//! an extra spatial tree. These are not PhysicsShape.CalculateAABB.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Proxy {
    lo: Vec2,
    hi: Vec2,
    kind: i32,
}
impl Attached {
    // 0x15d9555: speculative distance is already in the shape bound.
    // Initial static leaves add a second speculative margin. Others use
    // the per-geometry bound. 0x15ca5ad: moving within the leaf keeps it.
    pub(super) fn sync_proxy(&mut self, b: &Body, settings: settings::Settings) {
        if !b.enabled {
            self.proxy = None;
            return;
        }
        let speculative = settings.linear_slop() * 4.;
        let (lo, hi) = self.collider.bounds(b.position, b.rot);
        let lo = lo - Vec2::splat(speculative);
        let hi = hi + Vec2::splat(speculative);
        let old = self.proxy.filter(|p| p.kind == b.kind);
        if old.is_some_and(|p| p.lo.cmple(lo).all() && p.hi.cmpge(hi).all()) {
            return;
        }
        let extra = if b.kind == STATIC && old.is_none() {
            speculative
        } else {
            self.collider.proxy_margin(settings.aabb_margin())
        };
        self.proxy = Some(Proxy {
            lo: lo - Vec2::splat(extra),
            hi: hi + Vec2::splat(extra),
            kind: b.kind,
        });
    }
}

impl State {
    pub(super) fn rebuild_proxy(&mut self, id: u64) {
        if self.shapes.retain_proxies
            && let Some(shape) = self.shapes.objects.get_mut(&id)
            && let Some(b) = self.bodies.get(&shape.body)
        {
            shape.proxy = None;
            shape.sync_proxy(b, self.settings);
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    if !e.since(6000, 6) {
        return;
    }
    if let Ok(mut g) = store(e) {
        g.dynamics.shapes.retain_proxies = true;
    }
    api.bind(vm, e, "PhysicsWorld_GetBounds_Injected", 2, |e, vm, a| {
        let world = world_id(vm, &a[0])?;
        let g = store(e)?;
        let s = &g.dynamics;
        let mut result = None;
        match s.worlds.get(&world) {
            None => e.warn("Bounds on invalid PhysicsWorld"),
            Some(w) if w.simulating => {}
            Some(_) => {
                for body in s.bodies.values().filter(|b| b.world == world && b.enabled) {
                    for key in &body.shapes {
                        let p = s
                            .shapes
                            .get(*key)?
                            .proxy
                            .ok_or_else(|| host("missing broad-phase leaf"))?;
                        result = Some(match result {
                            Some((lo, hi)) => (p.lo.min(lo), p.hi.max(hi)),
                            None => (p.lo, p.hi),
                        });
                    }
                }
            }
        }
        drop(g);
        bounds(e, vm, &a[1], result.unwrap_or((Vec2::ZERO, Vec2::ZERO)))?;
        Ok(None)
    });
}
