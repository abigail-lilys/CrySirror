// SPDX-License-Identifier: MPL-2.0
//! Post-solver continuous collisions. A fast dynamic body is clipped to
//! its first time of impact. No impulse is applied until the contact solver
//! sees that pose. Keep IDs across managed callbacks, never object borrows.
use super::*;
use crate::native::bind::physics2d::geometry::Travel;
use std::collections::BTreeSet;

fn travel(b: &Body) -> Travel {
    Travel {
        com: b.mass.center,
        from: b.previous.0 + b.previous.1.rotate(b.mass.center),
        to: b.center(),
        r0: b.previous.1,
        r1: b.rot,
    }
}

fn fast(b: &Body, dt: f32, shapes: &Shapes) -> bool {
    if b.kind != DYNAMIC || !b.active() || b.shapes.is_empty() {
        return false;
    }
    // Linux 6000.7 0x15c0dcf: compare the greater of integrated motion
    // and speed * dt to the minimum inner extent scaled by this body.
    if b.previous.0 == b.position && b.previous.1 == b.rot {
        return false;
    }
    let mut inner = f32::INFINITY;
    let mut outer = 0f32;
    for id in &b.shapes {
        let Some(a) = shapes.objects.get(id) else {
            continue;
        };
        inner = inner.min(a.collider.inner_extent());
        outer = outer.max(a.collider.outer_extent(b.mass.center));
    }
    let path = travel(b);
    let moved = path.from.distance(path.to) + outer * path.r0.perp_dot(path.r1).abs();
    let speed = b.v.length() + outer * b.omega.abs();
    moved.max(speed * dt) > inner * b.collision_threshold
        && (path.from != path.to || path.r0 != path.r1)
}

struct Candidate {
    target: u64,
    visitor: u64,
    fraction: f32,
    trigger: bool,
}

struct Moving {
    body: u64,
    path: Travel,
    limit: f32,
    closest: Option<(u64, u64)>,
    visitors: Vec<u64>,
    cursor: usize,
    triggers: Vec<Candidate>,
    pending: Option<Candidate>,
}

pub(super) struct Pass {
    targets: Vec<Entry>,
    moving: Vec<Moving>,
    slop: f32,
}

impl Pass {
    pub(super) fn begin(
        world: u32,
        dt: f32,
        bodies: &BTreeMap<u64, Body>,
        shapes: &Shapes,
        slop: f32,
    ) -> Self {
        let mut pass = Self {
            targets: vec![],
            moving: vec![],
            slop,
        };
        for (&key, b) in bodies {
            if b.world != world || !fast(b, dt, shapes) {
                continue;
            }
            pass.moving.push(Moving {
                body: key,
                path: travel(b),
                limit: 1.,
                closest: None,
                visitors: b.shapes.clone(),
                cursor: 0,
                triggers: vec![],
                pending: None,
            });
        }
        if pass.moving.is_empty() {
            return pass;
        }
        // Non-bullet sweeps against statics run before bullet sweeps. The
        // latter can see the clipped transform of an earlier dynamic body.
        pass.moving
            .sort_by_key(|m| (!bodies[&m.body].fast_collisions, std::cmp::Reverse(m.body)));
        for (&shape, a) in &shapes.objects {
            let b = &bodies[&a.body];
            if b.world != world || !b.enabled || b.fast_collisions {
                continue;
            }
            let (lo, hi) = swept_bounds(&a.collider, travel(b));
            pass.targets.push(Entry {
                shape,
                lo,
                hi,
                margin: 0.,
            });
        }
        pass.targets
            .sort_unstable_by(|a, b| a.lo.x.total_cmp(&b.lo.x).then(a.shape.cmp(&b.shape)));
        pass
    }

    pub(super) fn resume(
        &mut self,
        world: u32,
        w: &World,
        bodies: &mut BTreeMap<u64, Body>,
        shapes: &mut Shapes,
        filters: (i32, i32),
        excluded: &BTreeSet<(u64, u64)>,
        mut reply: Option<events::Manifold>,
    ) -> R<Option<Request>> {
        if self.moving.is_empty() {
            return Ok(None);
        }
        let journal = shapes.journals.entry(world as u16 - 1).or_default();
        while let Some(m) = self.moving.last_mut() {
            let Some(body) = bodies.get(&m.body).filter(|b| b.enabled) else {
                self.moving.pop();
                continue;
            };
            if let Some(hit) = m.pending.take() {
                let response = reply
                    .take()
                    .ok_or_else(|| host("missing swept contact response"))?;
                if response.count != 0
                    && shapes.objects.contains_key(&hit.target)
                    && shapes.objects.contains_key(&hit.visitor)
                {
                    m.accept(hit);
                }
            }
            while let Some(&visitor) = m.visitors.last() {
                let Some(b) = shapes
                    .objects
                    .get(&visitor)
                    .filter(|b| !b.def.contact.trigger)
                else {
                    m.visitors.pop();
                    m.cursor = 0;
                    continue;
                };
                let (lo, hi) = swept_bounds(&b.collider, m.path);
                while let Some(&entry) = self.targets.get(m.cursor) {
                    if entry.lo.x > hi.x {
                        break;
                    }
                    m.cursor += 1;
                    if entry.hi.x < lo.x || entry.hi.y < lo.y || entry.lo.y > hi.y {
                        continue;
                    }
                    let target = entry.shape;
                    let Some(a) = shapes.objects.get(&target) else {
                        continue;
                    };
                    if a.body == m.body
                        || excluded.contains(&(m.body.min(a.body), m.body.max(a.body)))
                        || journal.has_pair((target.min(visitor), target.max(visitor)))
                    {
                        continue;
                    }
                    let other = &bodies[&a.body];
                    if !other.enabled
                        || other.fast_collisions
                        || (!body.fast_collisions && other.kind != STATIC)
                    {
                        continue;
                    }
                    let (u, v) = (a.def.contact, b.def.contact);
                    if !u.filter.permits(v.filter, filters.0, filters.1) {
                        continue;
                    }
                    let path_a = travel(other);
                    if !a.collider.faces_sweep(
                        path_a,
                        m.path,
                        b.collider.center(),
                        body.collision_threshold,
                        b.collider.inner_extent(),
                        self.slop,
                    ) {
                        continue;
                    }
                    let Some((fraction, point, normal)) =
                        path_a.first_hit(&a.collider, m.path, &b.collider, m.limit, self.slop)
                    else {
                        continue;
                    };
                    let hit = Candidate {
                        target,
                        visitor,
                        fraction,
                        trigger: u.trigger,
                    };
                    let filter = w.filter_callbacks && (u.filter_callbacks || v.filter_callbacks);
                    let pre =
                        !hit.trigger && w.pre_callbacks && (u.pre_callbacks || v.pre_callbacks);
                    if (filter || pre) && (a.slots.callback.is_some() || b.slots.callback.is_some())
                    {
                        let mut manifold = events::Manifold {
                            origin_a: path_a.pose(fraction).0,
                            origin_b: m.path.pose(fraction).0,
                            normal,
                            count: 1,
                            ..Default::default()
                        };
                        manifold.points[0] = events::Sample {
                            point,
                            velocity: (body.v - other.v).dot(normal),
                            ..Default::default()
                        };
                        m.pending = Some(hit);
                        return Ok(Some(Request {
                            ids: [target, visitor],
                            filter,
                            pre,
                            manifold,
                        }));
                    }
                    m.accept(hit);
                }
                m.cursor = 0;
                m.visitors.pop();
            }
            if let Some(pair) = m.closest {
                journal.clipped.insert(pair);
                let b = bodies.get_mut(&m.body).unwrap();
                (b.position, b.rot) = m.path.pose(m.limit);
            }
            for hit in &m.triggers {
                if hit.fraction > m.limit {
                    continue;
                }
                let (Some(a), Some(b)) = (
                    shapes.objects.get(&hit.target),
                    shapes.objects.get(&hit.visitor),
                ) else {
                    continue;
                };
                let groups = (a.group != 0 && b.group != 0)
                    .then_some((a.group.min(b.group), a.group.max(b.group)));
                journal.trigger(
                    (hit.target, hit.visitor),
                    a.def.contact.trigger_events && b.def.contact.trigger_events,
                    groups,
                )?;
                shapes
                    .objects
                    .get_mut(&hit.target)
                    .unwrap()
                    .visitors
                    .push(hit.visitor);
            }
            self.moving.pop();
        }
        Ok(None)
    }
}

impl Moving {
    fn accept(&mut self, candidate: Candidate) {
        if !candidate.trigger {
            let (a, b) = (candidate.target, candidate.visitor);
            self.closest = Some((a.min(b), a.max(b)));
            self.limit = candidate.fraction
        }
        // Player 0x15c26fa retains at most eight swept trigger crossings
        // per fast body. Only publish those before the nearest solid hit.
        else if self.triggers.len() < 8 {
            self.triggers.push(candidate)
        }
    }
}

fn swept_bounds(c: &Collider, p: Travel) -> (Vec2, Vec2) {
    if p.r0 == p.r1 {
        let (pos, r) = p.pose(0.);
        let (lo, hi) = c.bounds(pos, r);
        let v = p.to - p.from;
        (lo.min(lo + v), hi.max(hi + v))
    } else {
        let d = Vec2::splat(c.outer_extent(p.com));
        (p.from.min(p.to) - d, p.from.max(p.to) + d)
    }
}
