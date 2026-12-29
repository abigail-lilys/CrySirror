// SPDX-License-Identifier: MPL-2.0
//! Selector 18 changes the destination twice while retaining its PC.
//! Scene callbacks resume the observed transition states 200, 300 and 3.
use super::{Behavior, LocationEvent, Observations, Status, add_seconds};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Begin,
    AtObject,
    Restore,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Travel {
    returning: bool,
    waiting: Option<Transition>,
    fading: bool,
    detour: bool,
    cued: bool,
}

impl Behavior {
    fn scene_ready(&mut self, request: Transition, obs: Observations) -> bool {
        if self.travel.waiting.is_none() {
            self.travel.waiting = Some(request);
            self.motion.transition = Some(request);
            return false;
        }
        if obs.transition_done == self.travel.waiting {
            self.travel.waiting = None;
            return true;
        }
        false
    }

    pub(super) fn travel(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        use Status::Running;
        self.motion.turn = 0;
        match op {
            36 => {
                self.motion.pose = 1;
                let returning = self.travel.returning;
                if !self.travel.fading
                    && (self.travel.waiting.is_some() || (obs.same_map && !obs.scene_busy))
                {
                    let request = if returning {
                        Transition::Restore
                    } else {
                        Transition::Begin
                    };
                    if !self.scene_ready(request, obs) {
                        return Ok(Running);
                    }
                } else if returning {
                    if !self.travel.fading {
                        self.motion.transition = Some(Transition::Restore);
                        self.travel.fading = true;
                    }
                    let avg = obs
                        .frame_average
                        .unwrap_or(std::time::Duration::from_millis(ms.into()));
                    ensure!(
                        avg <= std::time::Duration::from_millis(99),
                        "invalid AI2 frame average"
                    );
                    self.elapsed = (self.elapsed + avg.as_secs_f32()).min(1.);
                    self.motion.fade = Some(self.elapsed);
                    if self.elapsed < 1. {
                        return Ok(Running);
                    }
                } else {
                    self.motion.transition = Some(Transition::Begin);
                    self.motion.fade = Some(0.);
                }
                if returning && obs.area == Some(4) && !self.travel.detour {
                    self.detour(obs)?;
                } else if !returning {
                    self.motion.location_event = Some(LocationEvent::Outbound);
                }
            }
            37 | 115 => {
                let location = obs.location.context("missing AI2 activity location")?;
                ensure!(
                    matches!(location, 0 | 40 | 41),
                    "invalid AI2 activity location"
                );
                let error = obs
                    .location_error
                    .context("missing AI2 activity direction")?;
                ensure!(
                    error.is_finite() && error.abs() <= std::f32::consts::PI,
                    "invalid AI2 activity direction"
                );
                let aligned = error.abs() <= 2_f32.to_radians();
                if !aligned {
                    self.motion.turn_radians = error;
                }
                if location == 0 {
                    self.motion.pose = obs.location_motion.context("missing AI2 object motion")?;
                } else if aligned || op == 37 {
                    self.motion.pose = 21;
                }
                if op == 115 {
                    if !aligned {
                        return Ok(Running);
                    }
                } else {
                    if location == 0 {
                        if (obs.same_map || self.travel.waiting.is_some())
                            && !self.scene_ready(Transition::AtObject, obs)
                        {
                            return Ok(Running);
                        }
                    } else {
                        let previous = self.elapsed;
                        self.elapsed = add_seconds(previous, ms);
                        self.motion.activity_cue = [5., 20.]
                            .into_iter()
                            .any(|t| previous < t && self.elapsed >= t);
                        if self.elapsed < 30. {
                            return Ok(Running);
                        }
                    }
                    self.travel.returning = true;
                    if obs.area == Some(4) && self.random(obs)? % 101 <= 50 {
                        self.detour(obs)?;
                    } else {
                        self.motion.location_event = Some(LocationEvent::Return);
                    }
                }
            }
            38 => {
                self.travel = Travel::default();
                self.motion.location_event = Some(LocationEvent::Activity38Finished);
            }
            _ => unreachable!(),
        }
        self.elapsed = 0.;
        Ok(self.advance(false))
    }
}

impl Behavior {
    pub(super) fn random(&mut self, obs: Observations) -> Result<u16> {
        let pair = obs.samples.context("missing AI2 random samples")?;
        let sample = pair
            .get(self.motion.samples_used as usize)
            .context("AI2 random sample exhausted")?;
        self.motion.samples_used += 1;
        Ok(*sample)
    }
    fn detour(&mut self, obs: Observations) -> Result<()> {
        let (first, id) = if self.random(obs)? % 101 > 50 {
            (148, 63)
        } else {
            (145, 42)
        };
        self.program.insert_detour(self.pc + 1, first)?;
        self.travel.detour = true;
        self.motion.location_event = Some(LocationEvent::Detour(id));
        Ok(())
    }
    pub(super) fn detour_pose(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        let error = obs
            .location_error
            .context("missing AI2 detour orientation")?;
        ensure!(
            error.is_finite() && error.abs() <= std::f32::consts::PI,
            "invalid AI2 detour angle"
        );
        self.motion.turn = 0;
        self.motion.pose = 1;
        if error.abs() > 2_f32.to_radians() {
            self.motion.turn_radians = error;
            if matches!(op, 146 | 149) {
                return Ok(Status::Running);
            }
        }
        if matches!(op, 147 | 150) {
            if op == 150 || self.elapsed >= 5. {
                self.motion.pose = 19;
                if op == 147 {
                    self.motion.mood = Some(2);
                }
            }
            let threshold = if op == 147 { 8. } else { 5. };
            if self.elapsed >= threshold && obs.same_map && !self.travel.cued {
                self.motion.scene_cue = Some(if op == 147 {
                    [1, 2, 2]
                } else {
                    [1, 0, (self.random(obs)? % 2) as u8]
                });
                self.travel.cued = true;
            }
            self.elapsed = add_seconds(self.elapsed, ms);
            if self.elapsed < 10. {
                return Ok(Status::Running);
            }
            if op == 147 {
                self.motion.mood = Some(0);
            }
            if self.program.slots().get(self.pc + 1) == Some(&0) {
                self.motion.location_event = Some(LocationEvent::Return);
            }
        }
        self.elapsed = 0.;
        Ok(self.advance(false))
    }
}
