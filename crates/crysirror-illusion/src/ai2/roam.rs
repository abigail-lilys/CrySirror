// SPDX-License-Identifier: MPL-2.0
//! The roam request at 0x4a7a50 selects one of three house activities.
//! The observer can follow this actor independently of the navigation camera.
use super::{Behavior, Observations, Planner, Program, Status, points::Points};
use crate::{
    GroundMap,
    stage::{Controller, Place, route::Walk},
};
use anyhow::{Context, Result};
use glam::{Vec3, Vec3Swizzles};
use std::{sync::Arc, time::Duration};

pub(super) struct Roam {
    control: Controller,
    map: Arc<GroundMap>,
    node: usize,
    active: Option<Activity>,
    pub position: Vec3,
    pub yaw: f32,
}
struct Activity {
    route: Option<Walk>,
    place: Place,
    behavior: Behavior,
}
impl Roam {
    pub fn new(points: &Points, map: Arc<GroundMap>, node: usize, yaw: f32) -> Result<Self> {
        let mut control = Controller::new(map.clone(), 1, node, 24., Planner::new(1))?;
        points.bind(&mut control, &map, 1)?;
        let position = map.nodes()[node].position;
        Ok(Self {
            control,
            map,
            node,
            active: None,
            position,
            yaw,
        })
    }
    pub fn behavior(&self) -> Option<&Behavior> {
        self.active.as_ref().map(|a| &a.behavior)
    }
    pub fn advance(&mut self, dt: Duration) -> Result<bool> {
        if self.active.is_none() {
            let mut pending = self.control.clone();
            pending.planner.stimuli.roam = true;
            let decision = pending
                .planner
                .tick(1, 0, Default::default(), 0)?
                .context("missing AI2 roam decision")?;
            let mut place = pending.choose(decision.destination)?;
            place.motion = decision.pose.context("missing AI2 roam pose")?;
            let behavior = Behavior::new(Program::select(decision.selector, Default::default())?);
            let route =
                Walk::from_position(self.map.clone(), self.node, place.node, 24., self.position)?;
            self.control = pending;
            self.active = Some(Activity {
                route: Some(route),
                place,
                behavior,
            });
        }
        let activity = self.active.as_mut().context("no AI2 roam activity")?;
        let before = (self.position, self.yaw);
        if let Some(route) = &mut activity.route {
            let (pos, arrived) = route.advance(dt)?;
            let delta = pos - self.position;
            if delta.xz().length_squared() > 1e-7 {
                self.yaw = delta.x.atan2(delta.z);
            }
            self.position = pos;
            if arrived {
                self.node = activity.place.node;
                activity.route = None;
            }
        }
        let error = activity.place.yaw - self.yaw;
        let status = activity.behavior.step(
            dt,
            Observations {
                walking: Some(activity.route.is_some()),
                location_error: Some(error.sin().atan2(error.cos())),
                location_motion: Some(activity.place.motion),
                area: Some(1),
                ..Default::default()
            },
        )?;
        self.yaw += activity.behavior.motion().turn_radians;
        if status == Status::Finished {
            self.active = None;
        }
        Ok(before != (self.position, self.yaw))
    }
}
