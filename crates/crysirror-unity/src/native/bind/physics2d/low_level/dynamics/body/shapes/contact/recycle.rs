// SPDX-License-Identifier: MPL-2.0
//! Retain a narrow-phase reference across small relative motions. Do not
//! replace it on a cache hit: the displacement test must be cumulative.
use super::*;
use crate::native::bind::physics2d::geometry::{ClipPoint, Patch};

#[derive(Clone, Copy)]
struct Anchor {
    a: Vec2,
    b: Vec2,
    separation: f32,
    feature: u16,
}

pub(in super::super) struct Reference {
    relative: Vec2,
    rotation: [Vec2; 2],
    radius: f32,
    normal: Vec2,
    anchors: [Anchor; 2],
    count: usize,
}

fn relative(a: &Body, b: &Body) -> Vec2 {
    let d = b.position - a.position;
    Vec2::new(a.rot.dot(d), a.rot.perp_dot(d))
}

impl Reference {
    pub(super) fn new(
        objects: &BTreeMap<u64, Attached>,
        a: &Body,
        b: &Body,
        patch: &Patch,
    ) -> Self {
        let extent = |body: &Body| {
            if body.kind == STATIC {
                return 0.;
            }
            body.shapes
                .iter()
                .filter_map(|id| objects.get(id))
                .map(|item| item.collider.outer_extent(body.mass.center))
                .fold(0., f32::max)
        };
        Self {
            relative: relative(a, b),
            rotation: [a.rot, b.rot],
            radius: extent(a).max(extent(b)),
            normal: patch.normal,
            count: patch.count,
            anchors: patch.points.map(|p| Anchor {
                a: p.point - a.center(),
                b: p.point - b.center(),
                separation: p.separation,
                feature: p.feature,
            }),
        }
    }

    // Unity Linux 6000.7 Player 0x15b1a8c, 0x15b1e40, 0x15b1f50.
    // Keep the original normal and point identities. Rotate the anchors
    // about each COM and project their new gap onto the stored normal.
    pub(super) fn update(&self, a: &Body, b: &Body, distance: f32) -> Option<Patch> {
        let delta = |old: Vec2, now: Vec2| Vec2::new(old.dot(now), old.perp_dot(now));
        let ra = delta(self.rotation[0], a.rot);
        let rb = delta(self.rotation[1], b.rot);
        if ra.x.min(rb.x) <= 0.98 {
            return None;
        }
        let drift = relative(a, b).distance(self.relative) + self.radius * ra.perp_dot(rb).abs();
        if drift >= distance {
            return None;
        }
        Some(Patch {
            normal: self.normal,
            count: self.count,
            points: self.anchors.map(|p| {
                let u = a.center() + ra.rotate(p.a);
                let v = b.center() + rb.rotate(p.b);
                ClipPoint {
                    point: (u + v) * 0.5,
                    separation: p.separation + (v - u).dot(self.normal),
                    feature: p.feature,
                }
            }),
        })
    }
}
