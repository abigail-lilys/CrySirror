// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.7 runs a separate impulse pass across the contact graph.
use super::*;

pub(super) struct Point {
    pair: (u64, u64),
    bodies: [u64; 2],
    index: usize,
    position: Vec2,
    normal: Vec2,
    mass: f32,
    separation: f32,
    incoming: f32,
    restitution: f32,
    impulse: f32,
    returned: f32,
}

impl Point {
    pub(super) fn new(
        pair: (u64, u64),
        bodies: [u64; 2],
        index: usize,
        contact: &events::Manifold,
        restitution: f32,
        mass: f32,
    ) -> Self {
        let p = contact.points[index];
        Self {
            pair,
            bodies,
            index,
            position: p.point,
            normal: contact.normal,
            mass,
            separation: p.separation,
            incoming: p.velocity,
            restitution,
            impulse: p.normal_impulse,
            returned: 0.,
        }
    }

    fn project(&mut self, speed: f32, threshold: f32, h: f32) -> f32 {
        // 0x15c3cf0..0x15c3f90, Linux Player. Separate the part needed
        // to stop compression from the impulse actually spent on rebound.
        let compressed = self.impulse - self.returned;
        let bounce = self.restitution > 0. && self.incoming < -threshold && compressed > 0.;
        let bias = if bounce {
            self.restitution * self.incoming
        } else {
            self.separation.max(0.) / h
        };
        let wanted = (-self.mass * (speed + bias)).max(-self.impulse);
        let stop = (-self.mass * speed).max(0.).min(wanted.max(0.));
        let delta = if bounce {
            let available = (self.restitution * (compressed + stop) - self.returned).max(0.);
            wanted.min(stop + available)
        } else {
            wanted
        };
        self.impulse += delta;
        self.returned += delta - stop;
        delta
    }
}

pub(super) fn solve(
    points: &mut [Point],
    bodies: &mut BTreeMap<u64, Body>,
    journal: &mut events::Journal,
    w: &World,
    h: f32,
) {
    // 0x15c0836 repeats over all contacts. With propagation disabled the
    // preparation stage masks off the effective mass of non-bouncy pairs.
    for _ in 0..w.bounce_iterations {
        let mut changed = false;
        for p in &mut *points {
            let [a, b] = p.bodies;
            let (Some(left), Some(right)) = (bodies.get(&a), bodies.get(&b)) else {
                continue;
            };
            let x = Endpoint::new(left, p.position);
            let y = Endpoint::new(right, p.position);
            let delta = p.project((y.velocity - x.velocity).dot(p.normal), w.bounce, h);
            if delta == 0. {
                continue;
            }
            changed = true;
            journal.apply_bounce(p.pair, p.index, delta);
            for (id, end, amount) in [(a, x, -delta), (b, y, delta)] {
                let body = bodies.get_mut(&id).unwrap();
                if body.kind == DYNAMIC {
                    let impulse = amount * p.normal;
                    end.apply(body, Vec2::ZERO, 0., impulse, end.arm.perp_dot(impulse));
                }
            }
        }
        if !changed {
            break;
        }
    }
}
