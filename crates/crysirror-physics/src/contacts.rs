// SPDX-License-Identifier: MPL-2.0
//! Touching collider pairs, their contact points, and enter/stay/exit tracking.
use crate::{BodyKey, PhysicsWorld, shapes::vec3};
use glam::Vec3;
use rapier3d::prelude::ColliderHandle;
use std::collections::BTreeMap;

/// Two colliders in contact (or overlapping, when either is a sensor) after
/// the last step. `tags` and `keys` are ordered by tag.
#[derive(Clone, Copy, Debug)]
pub struct TouchingPair {
    pub tags: (u32, u32),
    pub keys: (BodyKey, BodyKey),
    pub sensor: bool,
    handles: (ColliderHandle, ColliderHandle),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactPoint {
    pub point: Vec3,
    /// Unit normal pointing from the pair's second collider to its first.
    pub normal: Vec3,
    /// Negative while penetrating.
    pub separation: f32,
    /// Solver impulse on the first collider along `normal`.
    pub normal_impulse: f32,
    /// Magnitude of the friction impulse.
    pub tangent_impulse: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactPhase {
    Enter,
    Stay,
    Exit,
}

/// A change (or continuation) of contact between two tagged colliders, which
/// may touch through several shapes.
#[derive(Clone, Debug)]
pub struct Transition {
    pub phase: ContactPhase,
    pub tags: (u32, u32),
    pub keys: (BodyKey, BodyKey),
    pub sensor: bool,
    /// Empty for `Exit`.
    pub shapes: Vec<TouchingPair>,
}

/// Compares the touching pairs of successive steps.
#[derive(Clone, Debug, Default)]
pub struct ContactTracker {
    live: BTreeMap<((u32, u32), bool), (BodyKey, BodyKey)>,
}

/// Contacts farther apart than this carry no load and are only predictions.
const CONTACT_SLOP: f32 = 0.01;

impl PhysicsWorld {
    /// Pairs touching after the last step, ordered by tag.
    pub fn touching(&self) -> Vec<TouchingPair> {
        let mut out: Vec<_> = self
            .pairs
            .iter()
            .filter_map(|(&(a, b), &sensor)| {
                let (body_a, body_b) = (self.collider_owner.get(&a)?.0, self.collider_owner.get(&b)?.0);
                let tag = |h| self.tags.get(&h).copied().unwrap_or(0);
                let (key_a, key_b) = (self.entries[&body_a].key, self.entries[&body_b].key);
                Some(if tag(a) <= tag(b) {
                    TouchingPair { tags: (tag(a), tag(b)), keys: (key_a, key_b), sensor, handles: (a, b) }
                } else {
                    TouchingPair { tags: (tag(b), tag(a)), keys: (key_b, key_a), sensor, handles: (b, a) }
                })
            })
            .collect();
        out.sort_by_key(|p| (p.tags, p.sensor, p.handles.0.into_raw_parts(), p.handles.1.into_raw_parts()));
        out
    }

    /// Whether a collider with this tag is part of the world.
    pub fn has_tag(&self, tag: u32) -> bool {
        self.tags.values().any(|&t| t == tag)
    }

    /// World-space contact points of a pair (none for sensors).
    pub fn contact_points(&self, pair: &TouchingPair) -> Vec<ContactPoint> {
        let (first, second) = pair.handles;
        let Some(found) = self.narrow.contact_pair(first, second) else { return Vec::new() };
        let Some(collider) = self.colliders.get(found.collider1) else { return Vec::new() };
        let toward_first = if found.collider1 == first { -1.0 } else { 1.0 };
        let mut out = Vec::new();
        let mut nearest: Option<ContactPoint> = None;
        for manifold in &found.manifolds {
            let pose = match &manifold.subshape_pos1 {
                Some(sub) => collider.position() * sub,
                None => *collider.position(),
            };
            let normal = vec3(pose * manifold.local_n1) * toward_first;
            for p in &manifold.points {
                let contact = ContactPoint {
                    point: vec3((pose * p.local_p1).coords),
                    normal,
                    separation: p.dist,
                    normal_impulse: p.data.impulse,
                    tangent_impulse: p.data.tangent_impulse.norm(),
                };
                if p.dist <= CONTACT_SLOP || p.data.impulse > 0.0 {
                    out.push(contact);
                } else if nearest.is_none_or(|n| p.dist < n.separation) {
                    nearest = Some(contact);
                }
            }
        }
        if out.is_empty() {
            out.extend(nearest);
        }
        out
    }
}

impl ContactTracker {
    /// Classify the world's touching pairs against the previous call. Exits
    /// come first, then enters and stays ordered by tag.
    pub fn advance(&mut self, world: &PhysicsWorld) -> Vec<Transition> {
        let mut now: Vec<Transition> = Vec::new();
        for pair in world.touching() {
            match now.last_mut() {
                Some(t) if t.tags == pair.tags && t.sensor == pair.sensor => t.shapes.push(pair),
                _ => now.push(Transition {
                    phase: if self.live.contains_key(&(pair.tags, pair.sensor)) { ContactPhase::Stay } else { ContactPhase::Enter },
                    tags: pair.tags,
                    keys: pair.keys,
                    sensor: pair.sensor,
                    shapes: vec![pair],
                }),
            }
        }
        let live: BTreeMap<_, _> = now.iter().map(|t| ((t.tags, t.sensor), t.keys)).collect();
        let mut out: Vec<Transition> = self
            .live
            .iter()
            .filter(|(k, _)| !live.contains_key(k))
            .map(|(&(tags, sensor), &keys)| Transition { phase: ContactPhase::Exit, tags, keys, sensor, shapes: Vec::new() })
            .collect();
        out.append(&mut now);
        self.live = live;
        out
    }
}
