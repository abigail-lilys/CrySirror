// SPDX-License-Identifier: MPL-2.0
//! Project cached impulses onto the current contact island. The two-point
//! normal solve computes absolute impulses, so remove a pair's own estimate
//! before solving it. Never publish estimates as velocities or hit events.
use super::*;

#[derive(Default, Clone, Copy)]
pub(super) struct Delta {
    linear: Vec2,
    pub(super) angular: f32,
}

impl Delta {
    pub(super) fn at(self, arm: Vec2) -> Vec2 {
        self.linear + self.angular * arm.perp()
    }
}

#[derive(Default)]
pub(super) struct Start {
    remaining: BTreeMap<u64, Delta>,
    pairs: BTreeMap<(u64, u64), [Delta; 2]>,
}

impl Start {
    pub(super) fn seed(
        &mut self,
        journal: &events::Journal,
        objects: &BTreeMap<u64, Attached>,
        bodies: &BTreeMap<u64, Body>,
        w: &World,
    ) {
        self.remaining.clear();
        self.pairs.clear();
        // Player 6000.7 Linux 0x15be870 and 0x15c445e: previous
        // impulses are scaled by exactly 1 or 0, independent of dt.
        if !w.warm_start {
            return;
        }
        for ((x, y), sample) in journal.prior() {
            if sample.points.iter().all(|p| p.normal_impulse == 0.) {
                continue;
            }
            let (Some(a), Some(b)) = (objects.get(&x), objects.get(&y)) else {
                continue;
            };
            let (ba, bb) = (&bodies[&a.body], &bodies[&b.body]);
            if !ba.enabled
                || !bb.enabled
                || (!ba.active() && !bb.active())
                || a.def.contact.pre_callbacks
                || b.def.contact.pre_callbacks
            {
                continue;
            }
            // Losing the manifold or replacing an endpoint invalidates
            // the corresponding previous load.
            let current = journal
                .references
                .get(&(x, y))
                .and_then(|r| r.update(ba, bb, w.recycle_distance))
                .or_else(|| {
                    a.collider.contact(
                        (ba.position, ba.rot),
                        &b.collider,
                        (bb.position, bb.rot),
                        0.,
                    )
                });
            let Some(patch) = current else { continue };
            if patch.normal.dot(sample.normal) < 0.98 {
                continue;
            }
            let mut pair = [Delta::default(); 2];
            for p in &patch.points[..patch.count] {
                let Some(prev) = sample.points[..sample.count]
                    .iter()
                    .find(|q| p.feature == q.feature)
                else {
                    continue;
                };
                let impulse =
                    patch.normal * prev.normal_impulse + patch.normal.perp() * prev.tangent_impulse;
                for (i, body, sign) in [(0, ba, -1.), (1, bb, 1.)] {
                    let ep = Endpoint::new(body, p.point);
                    pair[i].linear += sign * ep.inv * impulse;
                    pair[i].angular += sign * ep.spin * ep.arm.perp_dot(impulse);
                }
            }
            for (i, id, body, sign) in [(0, a.body, ba, -1.), (1, b.body, bb, 1.)] {
                if body.kind != DYNAMIC {
                    continue;
                }
                pair[i].angular += sign * sample.rolling * Endpoint::new(body, body.center()).spin;
                let sum = self.remaining.entry(id).or_default();
                sum.linear += pair[i].linear;
                sum.angular += pair[i].angular;
            }
            self.pairs.insert((x, y), pair);
        }
    }

    pub(super) fn take(&mut self, pair: (u64, u64), ids: [u64; 2]) -> [Delta; 2] {
        let seed = self.pairs.remove(&pair).unwrap_or_default();
        std::array::from_fn(|i| {
            let Some(sum) = self.remaining.get_mut(&ids[i]) else {
                return Delta::default();
            };
            sum.linear -= seed[i].linear;
            sum.angular -= seed[i].angular;
            *sum
        })
    }
}
