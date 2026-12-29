// SPDX-License-Identifier: MPL-2.0
//! AI2 selector 27. 28 and 29 are live intents within the existing
//! sequence (0x4a7920), not independent slot builders.
use super::{Behavior, LocationEvent, Observations, Status, add_seconds, distance};
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, Default)]
pub struct DiningInput {
    /// Native player area, independent of the actor's location.
    pub player_area: Option<u8>,
    pub player_height: Option<f32>,
    /// Native volume in hundredths of a decibel.
    pub volume: i32,
    /// Interaction bits at actor +73632 and +73636.
    pub engaged: bool,
    pub acknowledged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KitchenSound {
    Start(i32),
    Volume(i32),
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiningOutput {
    pub sound: Option<KitchenSound>,
    pub request_interaction: bool,
    pub move_to_table: bool,
    pub reset_counter: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Table {
    pub dishes: [f32; 4],
    pub food: [f32; 3],
}
impl Table {
    pub fn opacity(&self, name: &[u8]) -> Option<f32> {
        Some(match name {
            b"Dining_chawan" => self.dishes[0],
            b"Dining_misocup" => self.dishes[1],
            b"Dining_Plate" => self.dishes[2],
            b"Dining_Wine" => self.dishes[3],
            b"Dining_rice" => self.food[0],
            b"Dining_misosoup" => self.food[1],
            b"Dining_Plate_Gu" => self.food[2],
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Dining {
    table: Table,
    course: usize,
    phase: u8,
    gain: i32,
    audio_active: bool,
    fade_step: u8,
    announced: bool,
}

impl Behavior {
    pub fn table(&self) -> Option<Table> {
        (self.program.selector() == Some(27)).then_some(self.dining.table)
    }
    pub fn intent(&self) -> Option<u32> {
        if self.program.selector() == Some(27) {
            return Some(match self.dining.phase {
                10 => 28,
                20 | 30 => 29,
                _ => 27,
            });
        }
        self.program.selector()
    }

    fn extend_dining(&mut self, phase: u8, tail: &[u32], timeout: f32) -> Result<Status> {
        self.dining.phase = phase;
        self.elapsed = 0.;
        if self.pc + 1 == self.program.slots().len() {
            self.program.append(tail)?;
            self.timeout = timeout;
        }
        Ok(self.advance(false))
    }

    fn clear_table(&mut self, phase: u8) -> Result<Status> {
        self.dining.fade_step = 0;
        self.extend_dining(phase, &[53, 49, 50, 47, 48, 55], 6.)
    }

    fn wait_for_player(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        let area = obs
            .dining
            .player_area
            .context("AI2 dining needs player map")?;
        ensure!(area < 11, "invalid AI2 player map");
        let height = obs.dining.player_height;
        ensure!(
            height.is_none_or(f32::is_finite),
            "invalid AI2 player height"
        );
        if obs.target_visible
            && height.context("missing AI2 player height")? <= 20.
            && distance(obs)? <= 32.
        {
            return self.clear_table(20);
        }
        // These two actions use 0.01 per millisecond, unlike the wait slots.
        self.elapsed = (f64::from(self.elapsed) + f64::from(ms) * f64::from(0.01_f32)) as f32;
        if area != 1 {
            if self.elapsed < 60. {
                return Ok(Status::Running);
            }
            return if op == 54 {
                self.extend_dining(30, &[113], 10.)
            } else {
                self.clear_table(30)
            };
        }
        if op == 54 {
            if self.elapsed < 6. {
                return Ok(Status::Running);
            }
            let height = height.context("missing AI2 player height")?;
            if height > 20. {
                let index = usize::from(self.random(obs)? % 3);
                self.motion.voice = Some([3, [0, 1, 5][index], 2]);
            }
            if height < 20. {
                self.extend_dining(10, &[106, 107, 108, 112], 6.)
            } else {
                self.extend_dining(10, &[113], 10.)
            }
        } else {
            if self.elapsed >= 30. && !self.dining.announced {
                self.motion.voice = Some([3, 0, 0]);
                self.dining.announced = true;
            }
            if self.elapsed < 50. {
                return Ok(Status::Running);
            }
            self.clear_table(30)
        }
    }

    // 0x428510 uses the same six-frame average as the actor's turn.
    fn kitchen(&mut self, op: u32, dt: f32, ms: u32, obs: Observations) -> Result<Status> {
        let volume = obs.dining.volume;
        ensure!((-10000..=0).contains(&volume), "invalid AI2 sound level");
        let step = (dt * 8000.) as i32;
        let sound = &mut self.motion.dining.sound;
        let state = &mut self.dining;
        if op == 48 {
            let start = !state.audio_active && obs.same_map;
            if start {
                state.audio_active = true;
                state.gain = if state.phase == 0 { volume } else { -5000 };
            }
            self.elapsed = (self.elapsed + dt).min(2.);
            if self.elapsed < 2. {
                state.gain = (state.gain + step).min(volume);
                if state.audio_active {
                    *sound = Some(if start {
                        KitchenSound::Start(state.gain)
                    } else {
                        KitchenSound::Volume(state.gain)
                    });
                }
                return Ok(Status::Running);
            }
        } else {
            self.elapsed = add_seconds(self.elapsed, ms).min(4.);
            if self.elapsed < 4. {
                return Ok(Status::Running);
            }
        }
        if (op == 55 || state.phase == 0 && state.course == 0) && obs.same_map {
            state.gain = (state.gain - step).max(-6000);
            if state.gain > -5000 {
                if state.audio_active {
                    *sound = Some(KitchenSound::Volume(state.gain));
                }
                return Ok(Status::Running);
            }
        }
        if state.audio_active {
            *sound = Some(KitchenSound::Stop);
        }
        state.audio_active = false;
        if op == 55 {
            self.motion.dining.reset_counter = true;
            self.motion.location_event = Some(LocationEvent::DiningFinished);
            self.dining = Dining::default();
        }
        self.elapsed = 0.;
        Ok(self.advance(false))
    }

    fn dishes(&mut self, dt: f32) -> Status {
        self.elapsed = (self.elapsed + dt).min(1.);
        if self.elapsed < 1. {
            return Status::Running;
        }
        let state = &mut self.dining;
        if state.phase == 0 {
            let index = state.course;
            let value = (state.table.dishes[index] + dt).min(1.);
            state.table.dishes[index] = value;
            if index < 3 {
                state.table.food[index] = value;
            }
            if value < 1. {
                return Status::Running;
            }
            state.course = (index + 1).min(3);
        } else {
            let value = (state.table.dishes[0] - dt).max(0.);
            state.table.dishes.fill(value);
            state
                .table
                .food
                .fill(if state.phase == 30 { value } else { 0. });
            if value > 0. {
                return Status::Running;
            }
        }
        self.elapsed = 0.;
        self.advance(false)
    }

    fn dining_fade(&mut self, ms: u32, obs: Observations) -> Result<Status> {
        let area = obs
            .dining
            .player_area
            .context("AI2 dining needs player map")?;
        if area != 1 {
            self.dining.table.food.fill(0.);
            self.elapsed = 0.;
            return Ok(self.advance(false));
        }
        match self.dining.fade_step {
            0 => {
                self.elapsed = add_seconds(self.elapsed, ms).min(1.);
                self.motion.fade = Some(self.elapsed);
                if self.elapsed >= 1. {
                    self.dining.fade_step = 1;
                    self.dining.table.food.fill(0.);
                    self.motion.dining.move_to_table = true;
                }
            }
            1 => {
                self.elapsed = (self.elapsed - ms as f32 * 0.001).max(0.);
                self.motion.fade = Some(self.elapsed);
                if self.elapsed <= 0. {
                    self.dining.fade_step = 2;
                    self.motion.voice = Some([3, 6, if self.dining.phase == 30 { 1 } else { -1 }]);
                }
            }
            _ => {
                self.motion.dining.reset_counter = true;
                return Ok(self.advance(false));
            }
        }
        Ok(Status::Running)
    }

    pub(super) fn dining_action(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        self.motion.pose = 1;
        let dt = obs
            .frame_average
            .map_or(ms as f32 * 0.001, |avg| avg.as_secs_f32());
        ensure!(dt <= 0.099, "invalid AI2 frame average");
        if matches!(op, 48 | 50 | 54 | 55 | 113) {
            let angle = obs.location_error.context("missing AI2 dining direction")?;
            ensure!(
                angle.is_finite() && angle.abs() <= std::f32::consts::PI,
                "invalid dining direction"
            );
            if angle.abs() > 2_f32.to_radians() {
                self.motion.turn_radians = angle;
            }
        }
        match op {
            48 | 55 => self.kitchen(op, dt, ms, obs),
            50 => Ok(self.dishes(dt)),
            53 => self.dining_fade(ms, obs),
            54 | 113 => self.wait_for_player(op, ms, obs),
            112 => self.clear_table(20),
            _ => unreachable!(),
        }
    }
}

impl Behavior {
    pub(super) fn reset_kitchen(&mut self) {
        self.dining.gain = -5000;
    }
    pub(super) fn invite(&mut self, op: u32, obs: Observations) -> Result<Status> {
        use Status::{Finished, Running};
        let dining = self.intent() == Some(28);
        match op {
            106 => {
                if obs.dining.engaged {
                    return Ok(self.advance(false));
                }
                self.motion.pose = if dining { 10 } else { 12 };
                let range = distance(obs)?;
                if range <= 9. {
                    self.motion.pose = 1;
                    self.motion.dining.request_interaction = true;
                    self.face(obs)?;
                } else if !obs.walking.context("AI2 approach needs a route")? {
                    if dining {
                        self.motion.dining.request_interaction = true;
                    } else {
                        return Ok(Finished);
                    }
                }
                Ok(Running)
            }
            107 => {
                self.motion.pose = 1;
                self.motion.dining.request_interaction = true;
                if !obs.dining.acknowledged {
                    return Ok(Running);
                }
                let index = usize::from(self.random(obs)? % 3);
                self.motion.voice = if dining {
                    Some([[3, 1, 0], [3, 2, 0], [3, 5, 2]][index])
                } else if index == 1 {
                    Some([7, 0, 0])
                } else {
                    None
                };
                self.elapsed = 0.;
                Ok(self.advance(true))
            }
            108 => {
                if !obs.dining.engaged {
                    if dining {
                        self.motion.location_event = Some(LocationEvent::DiningFinished);
                    }
                    return Ok(Finished);
                }
                if obs.walking.context("AI2 return needs a route")? {
                    return Ok(Running);
                }
                self.motion.pose = if dining { 10 } else { 12 };
                Ok(self.advance(true))
            }
            _ => unreachable!(),
        }
    }
}
