// SPDX-License-Identifier: MPL-2.0
use crate::GroundMap;
use anyhow::{Context, Result, ensure};
use glam::{Vec3, Vec3Swizzles};
use std::{sync::Arc, time::Duration};

/// A caller-directed walk over the native point-pair table. There is no
/// implicit AI or alternate path search. A new route replaces the old walk.
#[derive(Clone)]
pub(crate) struct Walk {
    map: Arc<GroundMap>,
    from: usize,
    to: usize,
    segment: usize,
    along: f64,
    approach: Option<Vec3>,
    speed: f64,
}
impl Walk {
    pub fn new(map: Arc<GroundMap>, from: usize, to: usize, speed: f64) -> Result<Self> {
        let start = map
            .nodes()
            .get(from)
            .context("ILLUSION node outside map")?
            .position;
        Self::from_position(map, from, to, speed, start)
    }
    pub fn from_position(
        map: Arc<GroundMap>,
        from: usize,
        to: usize,
        speed: f64,
        start: Vec3,
    ) -> Result<Self> {
        ensure!(start.is_finite(), "invalid ILLUSION walk start");
        ensure!(
            speed.is_finite() && speed > 0.,
            "invalid ILLUSION route speed"
        );
        if from != to {
            map.route_distance(from, to)?
                .context("no recorded ILLUSION route")?;
        }
        let origin = map
            .nodes()
            .get(from)
            .context("ILLUSION node outside map")?
            .position;
        Ok(Self {
            map,
            from,
            to,
            speed,
            segment: 0,
            along: 0.,
            approach: (origin != start).then_some(start),
        })
    }
    pub fn segment_start(&self) -> Result<usize> {
        if self.from == self.to {
            return Ok(self.from);
        }
        Ok(self
            .map
            .route(self.from, self.to)?
            .context("missing ILLUSION segment")?[self.segment] as usize)
    }
    pub fn advance(&mut self, delta: Duration) -> Result<(Vec3, bool)> {
        self.along += delta.as_secs_f64() * self.speed;
        ensure!(self.along.is_finite(), "ILLUSION travel overflow");
        let origin = self.map.nodes()[self.from].position;
        if let Some(start) = self.approach {
            let length = f64::from(start.xz().distance(origin.xz()));
            if self.along < length {
                return Ok((start.lerp(origin, (self.along / length) as f32), false));
            }
            self.along -= length;
            self.approach = None;
        }
        if self.from == self.to {
            return Ok((origin, true));
        }
        let path = self
            .map
            .route(self.from, self.to)?
            .context("no recorded ILLUSION route")?;
        while self.segment + 1 < path.len() {
            let a = self.map.nodes()[path[self.segment] as usize].position;
            let b = self.map.nodes()[path[self.segment + 1] as usize].position;
            let length = f64::from(a.xz().distance(b.xz()));
            if self.along < length {
                return Ok((a.lerp(b, (self.along / length) as f32), false));
            }
            self.along -= length;
            self.segment += 1;
        }
        Ok((self.map.nodes()[self.to].position, true))
    }
}
