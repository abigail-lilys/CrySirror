// SPDX-License-Identifier: MPL-2.0
mod areas;
use super::{Actor, Walk};
use crate::{
    GroundMap,
    ai2::{Behavior, Decision, Destination, Planner, Program, Status, TimeChange},
};
use anyhow::{Context, Result, ensure};
use areas::Area;
use glam::{Vec3, Vec3Swizzles};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

/// Phase of the native day animation. One loop advances 24 game hours.
#[derive(Clone, Copy)]
pub struct DayClock {
    period: Duration,
    phase: Duration,
}
impl DayClock {
    pub fn new(period: Duration, phase: Duration) -> Result<Self> {
        ensure!(phase < period, "invalid AI2 day animation");
        Ok(Self { period, phase })
    }
    pub fn hour(self) -> u8 {
        (self.phase.as_nanos() * 24 / self.period.as_nanos()) as u8
    }
    pub(super) fn advance(&mut self, delta: Duration) -> Result<TimeChange> {
        let before = self.hour();
        let delta = delta.min(Duration::from_millis(99));
        let ns = (self.phase.as_nanos() + delta.as_nanos()) % self.period.as_nanos();
        self.phase = Duration::new((ns / 1_000_000_000) as u64, (ns % 1_000_000_000) as u32);
        TimeChange::between(before, self.hour())
    }
}

/// The scene owner resolves each usable transform to its ground-map point.
#[derive(Clone, Copy)]
pub struct Place {
    pub node: usize,
    pub yaw: f32,
    pub motion: u32,
}
#[derive(Clone)]
pub struct Controller {
    map: Arc<GroundMap>,
    area: u8,
    speed: f64,
    node: usize,
    areas: Arc<BTreeMap<u8, Area>>,
    current: Option<(Decision, Place)>,
    reroute: Option<Decision>,
    pub planner: Planner,
}
impl Controller {
    pub fn new(
        map: Arc<GroundMap>,
        area: u8,
        node: usize,
        speed: f64,
        planner: Planner,
    ) -> Result<Self> {
        ensure!(
            area < 11 && node < map.nodes().len() && speed > 0. && speed.is_finite(),
            "invalid AI2 control binding"
        );
        Ok(Self {
            map: map.clone(),
            area,
            speed,
            node,
            areas: Arc::new(BTreeMap::from([(area, Area::new(map, node))])),
            current: None,
            reroute: None,
            planner,
        })
    }
    // 0x4862d0, action 137. Prefer the farthest object in the
    // player's 110-degree half-angle. Fallback samples a group, then
    // a transform, so groups with many transforms do not dominate.
    fn departure(&mut self, target: Target) -> Result<(Destination, Place)> {
        let mut groups = Vec::new();
        let mut best = None;
        let forward = glam::Vec2::new(target.yaw.sin(), target.yaw.cos());
        for (&key, places) in &self.areas[&self.area].places {
            if !matches!(key, Destination::Object { .. }) {
                continue;
            }
            groups.push((key, places));
            for &place in places {
                let delta = self.map.nodes()[place.node].position.xz() - target.position.xz();
                let dist = delta.length();
                if dist > 0.
                    && delta.dot(forward) > dist * 1.9198623_f32.cos()
                    && best.is_none_or(|(old, _, _)| dist > old)
                {
                    best = Some((dist, key, place));
                }
            }
        }
        if let Some((_, key, place)) = best {
            return Ok((key, place));
        }
        ensure!(!groups.is_empty(), "AI2 departure needs object transforms");
        let (key, places) = groups[self.planner.sample(groups.len())];
        Ok((key, places[self.planner.sample(places.len())]))
    }
    pub(super) fn handle(&mut self, event: crate::ai2::LocationEvent) {
        use crate::ai2::LocationEvent;
        if matches!(
            event,
            LocationEvent::DiningFinished | LocationEvent::EncounterFinished
        ) {
            self.current = None;
        }
        if let LocationEvent::Detour(id) = event {
            self.reroute = Some(Decision::fixed(18, id));
        } else if matches!(event, LocationEvent::Outbound | LocationEvent::Return) {
            self.reroute = Some(
                self.planner
                    .travel_destination(self.area, event == LocationEvent::Return),
            );
            self.planner.stimuli.priority_19 = false;
        }
        self.planner.complete(event);
    }
    fn plan_dining(
        &mut self,
        action: Option<u32>,
        target: Option<Target>,
        engaged: bool,
        position: Vec3,
        walk: &mut Option<Walk>,
    ) -> Result<Option<Decision>> {
        // 0x4862d0 initializes a new route only on changes of location.
        if action == Some(108) && !engaged {
            return Ok(None);
        }
        let id = match action {
            Some(47) => Some(51),
            Some(49 | 108) => Some(52),
            Some(51) => Some(53),
            _ => None,
        };
        if let Some(id) = id
            && self
                .current()
                .is_none_or(|d| d.destination != Destination::Fixed(id))
        {
            return Ok(Some(Decision::fixed(27, id)));
        }
        if action == Some(106) && !engaged {
            let target = target.context("AI2 invitation needs player target")?;
            if position.distance(target.position) <= 9. {
                if let Some(previous) = walk.take() {
                    self.node = previous.segment_start()?;
                }
            } else if walk.is_none() {
                let mut nearest = None;
                for (index, node) in self.map.nodes().iter().enumerate() {
                    let distance = node.position.distance(target.position);
                    if distance <= 9.
                        && (index == self.node || self.map.route(self.node, index)?.is_some())
                        && nearest.is_none_or(|(_, best)| distance < best)
                    {
                        nearest = Some((index, distance));
                    }
                }
                let (node, _) = nearest.context("no reachable AI2 player waypoint")?;
                *walk = Some(Walk::from_position(
                    self.map.clone(),
                    self.node,
                    node,
                    self.speed,
                    position,
                )?);
                self.current = Some((
                    Decision {
                        selector: 27,
                        destination: Destination::Here,
                        pose: None,
                    },
                    Place {
                        node,
                        yaw: 0.,
                        motion: 10,
                    },
                ));
            }
        }

        Ok(None)
    }
    pub fn current(&self) -> Option<Decision> {
        self.current.map(|v| v.0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Target {
    pub position: Vec3,
    pub yaw: f32,
    pub area: Option<u8>,
    pub pose: u32,
}
pub(super) fn angle_delta(target: f32, yaw: f32) -> f32 {
    let delta = target - yaw;
    delta.sin().atan2(delta.cos())
}
impl Actor {
    pub fn set_controller(&mut self, control: Controller) {
        self.position = control.map.nodes()[control.node].position;
        self.walk = None;
        self.behavior = None;
        self.applied_pose = None;
        self.controller = Some(control);
    }
    pub fn area(&self) -> Option<u8> {
        self.controller
            .as_ref()
            .map(Controller::area)
            .or(self.observations.area)
    }
    pub fn controller(&self) -> Option<&Controller> {
        self.controller.as_ref()
    }
    pub fn planner_mut(&mut self) -> Option<&mut Planner> {
        self.controller.as_mut().map(|c| &mut c.planner)
    }
    pub fn set_target(&mut self, name: Option<&[u8]>) -> Result<()> {
        if let Some(name) = name {
            ensure!(
                !name.is_empty() && name.len() <= 1024 && name != self.name.as_ref(),
                "invalid AI2 actor target"
            );
        }
        self.target = name.map(Arc::from);
        Ok(())
    }
    pub(super) fn plan(
        &mut self,
        delta: Duration,
        time: TimeChange,
        target: Option<Target>,
    ) -> Result<()> {
        let Some(c) = self.controller.as_mut() else {
            return Ok(());
        };
        c.planner.stimuli.target_on_map =
            target.is_some_and(|t| t.area.is_none_or(|id| id == c.area));
        if let Some(target) = target {
            c.planner.stimuli.target_pose = target.pose;
            c.planner.stimuli.target_height = target.position.y;
        }
        let intent = self
            .behavior
            .as_ref()
            .and_then(Behavior::intent)
            .unwrap_or(0);
        let decision = c
            .planner
            .tick(c.area, intent, time, delta.as_millis().min(99) as u32)?;
        let running = self
            .behavior
            .as_ref()
            .is_some_and(|vm| vm.status() != Status::Finished);
        let mut reroute = c.reroute.take();
        let mut departure = None;
        // Route initializers run only on entry, never on every walking tick.
        if let Some(vm) = &self.behavior
            && vm.status() == Status::Next
        {
            match vm.current() {
                Some(125 | 137) if c.planner.stimuli.target_on_map => {
                    let (key, place) =
                        c.departure(target.context("AI2 departure needs player target")?)?;
                    reroute = Some(Decision {
                        selector: intent,
                        destination: key,
                        pose: None,
                    });
                    departure = Some(place);
                }
                Some(119) => {
                    reroute = Some(Decision {
                        selector: intent,
                        destination: Destination::Approach,
                        pose: None,
                    })
                }
                _ => {}
            }
        }
        if self.behavior.as_ref().and_then(Behavior::current) == Some(136)
            && let Some(t) = target
        {
            let d = t.position - self.position;
            let length = d.xz().length();
            if length > 7. && length <= 8. {
                let step = (delta.as_secs_f64().min(0.099) * c.speed) as f32;
                self.position += Vec3::new(d.x, 0., d.z) * (step.min(length - 7.) / length);
            }
        }
        if running && c.current().is_some_and(|d| d.selector == 27) {
            let action = self.behavior.as_ref().and_then(Behavior::current);
            reroute = c.plan_dining(
                action,
                target,
                self.observations.dining.engaged,
                self.position,
                &mut self.walk,
            )?;
        }
        if running && reroute.is_none() && (decision.is_none() || decision == c.current()) {
            return Ok(());
        }
        let Some(mut d) = reroute.or(decision).or_else(|| c.current()) else {
            return Ok(());
        };
        if d.destination == Destination::Here {
            self.walk = None;
            c.current = None;
            self.behavior = Some(Behavior::new(Program::select(
                d.selector,
                Default::default(),
            )?));
            return Ok(());
        }
        if let Destination::Search { group, kind } = d.destination {
            d.destination = c.search(group, kind)?;
        }
        if let Destination::Object { map, .. } = d.destination
            && map != c.area
        {
            let area = c
                .areas
                .get(&map)
                .with_context(|| format!("unbound AI2 map {map}"))?;
            c.area = map;
            c.map = area.map.clone();
            c.node = area.entry;
            self.position = c.map.nodes()[c.node].position;
            self.walk = None;
        }
        let place = if d.destination == Destination::Approach {
            let pos = target
                .context("AI2 approach needs player target")?
                .position
                .xz();
            let choices = c.areas[&c.area]
                .places
                .get(&d.destination)
                .context("unbound AI2 approach points")?;
            let distance = |p: &Place| c.map.nodes()[p.node].position.xz().distance_squared(pos);
            *choices
                .iter()
                .min_by(|a, b| distance(a).total_cmp(&distance(b)))
                .context("no AI2 approach points")?
        } else if let Some(place) = departure {
            place
        } else if decision.is_none() && reroute.is_none() {
            c.current.context("missing AI2 previous place")?.1
        } else {
            c.choose(d.destination)?
        };
        if let Some(walk) = &self.walk {
            // Replan from the current segment without snapping back to the spawn point.
            c.node = walk.segment_start()?;
        }
        self.walk = if c.node == place.node && self.position == c.map.nodes()[place.node].position {
            None
        } else {
            Some(Walk::from_position(
                c.map.clone(),
                c.node,
                place.node,
                c.speed,
                self.position,
            )?)
        };
        c.current = Some((d, place));
        if reroute.is_none() {
            self.behavior = Some(Behavior::new(Program::select(
                d.selector,
                Default::default(),
            )?));
        }
        Ok(())
    }

    pub(super) fn observe(
        &self,
        time: TimeChange,
        target: Option<Target>,
    ) -> crate::ai2::Observations {
        let mut obs = self.observations;
        obs.time = time;
        if obs.active_pose.is_none() {
            obs.active_pose = self.behavior().map(|vm| vm.motion().pose);
        }
        if let Some(target) = target {
            let delta = target.position - self.position;
            obs.distance = Some(delta.length());
            obs.target_pose = Some(target.pose);
            obs.target_height = Some(target.position.y);
            obs.facing_error = Some(if delta.x == 0. && delta.z == 0. {
                0.
            } else {
                angle_delta(delta.x.atan2(delta.z), self.yaw)
            });
            obs.same_map = target
                .area
                .is_none_or(|map| self.area().is_none_or(|id| map == id));
            obs.target_visible &= obs.same_map;
        }
        if let Some(c) = &self.controller
            && let Some((d, place)) = c.current
        {
            if let Some(t) = target {
                let pos = c.map.nodes()[place.node].position;
                obs.distances_to_place =
                    Some((self.position.distance(pos), t.position.distance(pos)));
            }
            obs.area = Some(c.area);
            if let Some(t) = target {
                obs.dining.player_height = Some(t.position.y);
                obs.dining.player_area = Some(t.area.unwrap_or(c.area));
            }
            if self.behavior().and_then(Behavior::current) == Some(117) {
                obs.interrupted |= c.planner.interrupt_wait();
            }
            if c.area == 4 || matches!(d.selector, 27 | 88 | 91) {
                obs.samples = Some(c.planner.peek());
            }
            obs.intent = self
                .behavior()
                .and_then(Behavior::intent)
                .unwrap_or(d.selector);
            obs.walking = Some(self.walk.is_some());
            obs.location = Some(match d.destination {
                Destination::Fixed(id) => id as u32,
                _ => 0,
            });
            obs.location_motion = Some(d.pose.unwrap_or(place.motion));
            let yaw = match (self.behavior().and_then(Behavior::current), obs.location) {
                (Some(37 | 115), Some(40)) => 0.,
                (Some(37 | 115), Some(41)) => std::f32::consts::PI,
                (Some(146 | 147), _) => 83_f32.to_radians(),
                (Some(149 | 150), _) => 323_f32.to_radians(),
                (Some(50 | 54 | 113), _) => std::f32::consts::PI,
                (Some(48 | 55 | 52), _) => (-90_f32).to_radians(),
                (Some(32 | 33), Some(17 | 18)) => (-60_f32).to_radians(),
                (Some(32 | 33), Some(19)) => 90_f32.to_radians(),
                (Some(32 | 33), _) => 0.,
                _ => place.yaw,
            };
            obs.location_error = Some(angle_delta(yaw, self.yaw));
        }
        obs
    }
    pub(super) fn place_at_table(&mut self) -> Result<()> {
        let Some(c) = &mut self.controller else {
            return Ok(());
        };
        let place = c.areas[&c.area]
            .places
            .get(&Destination::Fixed(52))
            .and_then(|p| p.first())
            .context("AI2 missing table transform")?;
        c.node = place.node;
        self.position = c.map.nodes()[c.node].position;
        self.yaw = std::f32::consts::PI;
        self.walk = None;
        Ok(())
    }

    pub(super) fn arrived(&mut self) {
        if let Some(c) = self.controller.as_mut()
            && let Some((_, place)) = c.current
        {
            c.node = place.node;
        }
    }
}
