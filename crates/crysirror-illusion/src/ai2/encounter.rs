// SPDX-License-Identifier: MPL-2.0
//! Target-dependent movement, approach and departure actions.
use super::{Behavior, LocationEvent, Observations, Status, add_seconds, distance};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, Default)]
pub(super) struct Encounter {
    signalled: bool,
    entered: bool,
    nearby: bool,
}

impl Behavior {
    fn turn_to(&mut self, error: Option<f32>) -> Result<bool> {
        let angle = error.context("missing AI2 encounter direction")?;
        ensure!(
            angle.is_finite() && angle.abs() <= std::f32::consts::PI,
            "invalid AI2 encounter angle"
        );
        let aligned = angle.abs() <= 2_f32.to_radians();
        if !aligned {
            self.motion.turn_radians = angle;
        }
        Ok(aligned)
    }

    pub(super) fn encounter(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        use Status::{Finished, Running};
        match op {
            7 => {
                if !obs.use_selected_timeout {
                    self.motion.pose = 1;
                    return Ok(self.advance(false));
                }
                let moved = obs
                    .target_displacement
                    .context("missing AI2 tracked target displacement")?;
                ensure!(moved.is_finite() && moved >= 0., "invalid AI2 displacement");
                if moved >= 20. {
                    return Ok(self.advance(false));
                }
                self.motion.target_near = distance(obs)? <= 90.;
            }
            9 => {}
            116 => {
                if obs.active_pose == Some(33) && obs.same_map && !self.encounter.signalled {
                    self.elapsed = add_seconds(self.elapsed, ms);
                    if self.elapsed >= 3. {
                        self.motion.voice = Some([8, 4, -1]);
                        self.encounter.signalled = true;
                        self.elapsed = 0.;
                    }
                }
            }
            117 => {
                if !self.encounter.entered
                    && obs.same_map
                    && distance(obs)? > 30.
                    && self.random(obs)? % 2 == 1
                {
                    self.motion.voice = Some([8, 2, -1]);
                }
                self.encounter.entered = true;
                if obs.interrupted || !obs.same_map {
                    self.elapsed = 0.;
                    self.motion.location_event = Some(LocationEvent::EncounterFinished);
                    return Ok(Finished);
                }
                if distance(obs)? > 40. {
                    self.turn_to(obs.location_error)?;
                    self.motion.pose = obs.location_motion.context("missing AI2 waiting pose")?;
                    return Ok(Running);
                }
                self.elapsed = 0.;
                return Ok(self.advance(true));
            }
            118 => {
                self.motion.mood = Some(3);
                if obs.walking == Some(true) {
                    self.elapsed = 0.;
                    return Ok(Running);
                }
                self.turn_to(obs.facing_error)?;
                self.motion.pose = if obs.alternate_approach { 21 } else { 1 };
                self.elapsed = add_seconds(self.elapsed, ms);
                if distance(obs)? >= 30. && self.elapsed < self.timeout {
                    return Ok(Running);
                }
                self.elapsed = 0.;
                self.program.append(&[137, 138])?;
                return Ok(self.advance(false));
            }
            137 | 138 => {
                if !obs.same_map || (op == 138 && (obs.interrupted || distance(obs)? < 80.)) {
                    if op == 138 && obs.interrupted {
                        self.pc = self.program.slots().len() - 1;
                    }
                    self.motion.location_event = Some(LocationEvent::EncounterFinished);
                    return Ok(Finished);
                }
                if op == 138 {
                    if !self.turn_to(obs.facing_error)? {
                        return Ok(Running);
                    }
                    if !matches!(self.motion.pose, 19 | 21) {
                        self.motion.pose = 1;
                    }
                    self.motion.location_event = Some(LocationEvent::EncounterFinished);
                    return Ok(self.advance(true));
                }
            }
            _ => unreachable!(),
        }
        if obs.walking.context("missing AI2 encounter route")? {
            return Ok(Running);
        }
        let status = self.advance(true);
        if op == 9 && status == Status::Next && distance(obs)? < 40. {
            return Ok(Finished);
        }
        Ok(status)
    }
}

impl Behavior {
    fn follow_up(&mut self, slots: &[u32]) -> Result<Status> {
        self.elapsed = 0.;
        self.encounter = Encounter::default();
        self.program.append(slots)?;
        Ok(self.advance(false))
    }

    pub(super) fn signal(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        use Status::{Finished, Running};
        if op == 119 || op == 125 {
            if op == 119 {
                self.encounter.nearby = distance(obs)? < 140.;
                self.motion.pose = 10;
            } else {
                self.elapsed = add_seconds(self.elapsed, ms);
                if self.elapsed >= 1. && !self.encounter.signalled {
                    self.motion.voice = Some([8, 8, -1]);
                    self.encounter.signalled = true;
                }
            }
            return if obs.walking.context("missing AI2 signal route")? {
                Ok(Running)
            } else {
                Ok(self.advance(true))
            };
        }
        if !obs.same_map {
            self.elapsed = 0.;
            return Ok(Finished);
        }
        self.motion.pose = 1;
        let aligned = self.turn_to(obs.facing_error)?;
        let range = distance(obs)?;
        if op == 132 && !aligned {
            return Ok(Running);
        }
        if op == 136 {
            if range > 7. {
                self.motion.pose = 10;
                return Ok(Running);
            }
            self.motion.pose = 4;
            if obs.active_pose != Some(4) {
                return Ok(Running);
            }
            if !self.encounter.signalled {
                self.motion.encounter_sound = match obs.voice_variant {
                    0 | 3 => Some(EncounterSound::Contact0),
                    1 | 2 => Some(EncounterSound::Contact1),
                    _ => None,
                };
                self.encounter.signalled = true;
            }
            self.elapsed = add_seconds(self.elapsed, ms);
            if self.elapsed < 0.4 {
                return Ok(Running);
            }
            return self.follow_up(&[137, 138]);
        }
        self.elapsed = add_seconds(self.elapsed, ms);
        match op {
            120 => {
                if obs.signal_answered && self.encounter.signalled {
                    self.elapsed = 10.;
                }
                if self.encounter.nearby {
                    if self.elapsed >= 8. && !self.encounter.signalled {
                        self.motion.encounter_sound = Some(EncounterSound::Call);
                        self.encounter.signalled = true;
                    }
                } else if (3.0..7.0).contains(&self.elapsed) {
                    self.motion.pose = 37;
                } else if self.elapsed >= 7. {
                    self.encounter.signalled = true;
                }
                if range > 30. {
                    if self.elapsed < 20. {
                        return Ok(Running);
                    }
                    self.elapsed = 0.;
                    return Ok(Finished);
                }
            }
            121 => {
                self.motion.pose = 34;
                if obs.active_pose == Some(34)
                    && let Some(frame) = obs.clip_frame
                {
                    ensure!(
                        frame.is_finite() && frame >= 0.,
                        "invalid AI2 animation frame"
                    );
                    if frame < 1080. {
                        self.encounter.signalled = false;
                    } else if !self.encounter.signalled {
                        self.motion.encounter_sound = Some(EncounterSound::Pose34);
                        self.encounter.signalled = true;
                    }
                }
                if self.elapsed < 1.4 {
                    return Ok(Running);
                }
            }
            132 => {
                if !obs.target_visible {
                    if self.elapsed < 5. {
                        return Ok(Running);
                    }
                    self.elapsed = 0.;
                    return Ok(Finished);
                }
                self.encounter.nearby = range < 160.;
            }
            133 => {
                if self.elapsed >= 1. {
                    if !self.encounter.nearby {
                        self.motion.pose = 37;
                    } else if !self.encounter.signalled {
                        self.motion.encounter_sound = Some(EncounterSound::Call);
                        self.encounter.signalled = true;
                    }
                }
                if self.elapsed < 5. && range > 34. {
                    return Ok(Running);
                }
            }
            134 => {
                if range > 340. {
                    if self.elapsed < 18. {
                        return Ok(Running);
                    }
                    self.elapsed = 0.;
                    return Ok(Finished);
                }
                if obs.depart_now {
                    return self.follow_up(&[137, 138]);
                }
                if range <= 8. {
                    return self.follow_up(&[136]);
                }
                if self.elapsed < 10. && (self.random(obs)? % 101 > 60 || self.encounter.signalled)
                {
                    self.encounter.signalled = true;
                    return Ok(Running);
                }
                if matches!(obs.area, Some(0 | 5 | 8)) && self.random(obs)? % 2 == 0 {
                    return self.follow_up(&[119, 120, 121, 125, 23]);
                }
                return self.follow_up(&[137, 138]);
            }
            _ => unreachable!(),
        }
        self.encounter.signalled = false;
        self.elapsed = 0.;
        Ok(self.advance(op == 121))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncounterSound {
    Call,
    Pose34,
    Contact0,
    Contact1,
}
