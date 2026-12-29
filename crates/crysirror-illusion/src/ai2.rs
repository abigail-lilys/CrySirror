// SPDX-License-Identifier: MPL-2.0
//! Actor sequence interpreter for AI2. The actor owns the PC, timer and
//! motion state. Scene observations are supplied afresh on each host tick.
mod dining;
mod encounter;
pub use dining::{DiningInput, DiningOutput, KitchenSound, Table};
pub use encounter::EncounterSound;
mod transition;
pub use transition::Transition;
mod activity;
pub use activity::Reaction;
mod decision;
pub use decision::{Decision, Destination, Planner, Stimuli, TimeChange, WorldReaction};
mod program;
pub use program::{Program, Selection};
pub mod checkpoint;
pub mod editor;
pub mod opening;
pub mod player;
pub mod points;
pub mod replay;
mod roam;
pub mod scene;

use anyhow::{Context, Result, bail, ensure};
use std::time::Duration;

/// 0x485010 consumes exactly one result per update, even for immediate actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Running = 0,
    Next = 1,
    Finished = 2,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Observations {
    /// +0x4340. Zero forces the one-second fallback on actions 1 and 5.
    pub use_selected_timeout: bool,
    /// +0x5ec, +0x5d8 and +0x73e4.
    pub intent: u32,
    pub alternate: bool,
    pub interrupted: bool,
    /// +0xef8, in the game's distance units.
    pub distance: Option<f32>,
    /// Signed angular error from the current pose to the target, in radians.
    /// The scene applies turns and feeds the resulting angle back next frame.
    pub facing_error: Option<f32>,
    pub location: Option<u32>,
    /// Difference to the chosen location's orientation, in radians.
    pub location_error: Option<f32>,
    pub same_map: bool,
    pub area: Option<u8>,
    pub dining: DiningInput,
    /// Random stream lookahead. Commit only samples_used.
    pub samples: Option<[u16; 2]>,
    pub transition_done: Option<Transition>,
    /// Actor and target distances from the same location transform.
    pub distances_to_place: Option<(f32, f32)>,
    pub target_visible: bool,
    pub target_height: Option<f32>,
    pub target_pose: Option<u32>,
    /// Action 151 reads the actor's effect level at +0x15fe4.
    pub effect_level: u8,
    /// Current and requested pairs at 0x6f12241..44 for action 153.
    pub route_variants: Option<([u8; 2], [u8; 2])>,
    pub target_displacement: Option<f32>,
    pub active_pose: Option<u32>,
    pub clip_frame: Option<f32>,
    pub signal_answered: bool,
    pub depart_now: bool,
    pub voice_variant: u8,
    pub alternate_approach: bool,
    pub release_approach: bool,
    pub scene_busy: bool,
    /// Six-frame scene average used by the animation-driven timers.
    pub frame_average: Option<Duration>,
    pub time: TimeChange,
    pub location_motion: Option<u32>,
    /// None means there is no route binding. Some(false) means arrived.
    pub walking: Option<bool>,
}

/// Observable actor outputs and completion signals for the native scene owner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub pose: u32,
    pub turn: u32,
    pub pose_flag: bool,
    pub turn_radians: f32,
    pub completed_wait: bool,
    pub release_target: bool,
    pub clear_location: bool,
    pub clear_interaction: bool,
    pub clear_special_wait: bool,
    pub location_event: Option<LocationEvent>,
    pub play_e00: bool,
    pub play_e0218: bool,
    pub reaction: Option<Reaction>,
    pub transition: Option<Transition>,
    pub fade: Option<f32>,
    pub activity_cue: bool,
    pub target_near: bool,
    pub encounter_sound: Option<EncounterSound>,
    pub voice: Option<[i32; 3]>,
    pub dining: DiningOutput,
    pub samples_used: u8,
    pub scene_cue: Option<[u8; 3]>,
    pub body_blend: Option<(u32, f32)>,
    pub palette: Option<u8>,
    pub route_variant: Option<[u8; 2]>,
    pub placement: Option<[f32; 3]>,
    pub release_scene: bool,
    pub mood: Option<u8>,
    pub prop_pose: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationEvent {
    EncounterFinished,
    DiningFinished,
    Rested,
    EndActivity,
    Interact,
    LoadB01,
    Detour(u8),
    Outbound,
    Return,
    Activity38Finished,
    Activity42Finished,
    Activity46Finished,
    Activity129Ready,
    Activity130Finished,
}

pub(crate) fn walking_action(op: u32) -> bool {
    matches!(
        op,
        0 | 4
            | 7
            | 9
            | 15
            | 21
            | 29
            | 44
            | 47
            | 49
            | 51
            | 94
            | 106
            | 108
            | 116
            | 119
            | 125
            | 128
            | 131
            | 137
            | 145
            | 148
            | 151
            | 153
    )
}

#[derive(Clone, Debug)]
pub struct Behavior {
    program: Program,
    pc: usize,
    hours: u8,
    route_cued: bool,
    palette: Option<u8>,
    activity: activity::Activity,
    travel: transition::Travel,
    dining: dining::Dining,
    encounter: encounter::Encounter,
    elapsed: f32,
    timeout: f32,
    fraction_ns: u32,
    status: Status,
    motion: Motion,
}

impl Behavior {
    pub fn new(program: Program) -> Self {
        Self {
            pc: 0,
            hours: 0,
            route_cued: false,
            palette: None,
            activity: Default::default(),
            travel: Default::default(),
            dining: Default::default(),
            encounter: Default::default(),
            elapsed: 0.,
            timeout: program.timeout(),
            program,
            fraction_ns: 0,
            status: Status::Running,
            motion: Motion::default(),
        }
    }
    pub fn program(&self) -> &Program {
        &self.program
    }
    /// Slot index, not a byte address. Some terminal actions retain the last index.
    pub fn pc(&self) -> usize {
        self.pc
    }
    pub fn current(&self) -> Option<u32> {
        if self.status == Status::Finished {
            None
        } else {
            self.program.slots().get(self.pc).copied()
        }
    }
    pub fn elapsed_seconds(&self) -> f32 {
        self.elapsed
    }
    pub fn timeout_seconds(&self) -> f32 {
        self.timeout
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn step(&mut self, delta: Duration, inputs: Observations) -> Result<Status> {
        let Some(op) = self.current() else {
            return Ok(Status::Finished);
        };
        let mut next = self.clone();
        let ms = clock(delta, &mut next.fraction_ns);
        next.status = next
            .execute(op, ms, inputs)
            .with_context(|| format!("AI2 action {op} at slot {}", self.pc))?;
        *self = next;
        Ok(self.status)
    }

    fn advance(&mut self, retain_last: bool) -> Status {
        self.pc += 1;
        if self.pc < self.program.slots().len() {
            return Status::Next;
        }
        if retain_last {
            self.pc -= 1
        }
        Status::Finished
    }

    // 0x46a3a0 tests the unsigned error against ten degrees. Action 66
    // keeps counting while turning. Actions 5 and 23 must face the target.
    fn face(&mut self, obs: Observations) -> Result<bool> {
        let angle = obs.facing_error.context("missing AI2 target direction")?;
        ensure!(
            angle.is_finite() && angle.abs() <= std::f32::consts::PI,
            "invalid AI2 facing angle"
        );
        let ready = angle.abs() <= 0.17453294;
        self.motion.turn_radians = if ready { 0. } else { angle };
        self.motion.turn = if ready {
            0
        } else if angle >= 0. {
            1
        } else {
            2
        };
        Ok(ready)
    }

    fn execute(&mut self, op: u32, ms: u32, obs: Observations) -> Result<Status> {
        use Status::{Finished, Running};
        // Retain the current pose while clearing one-frame requests.
        self.motion = Motion {
            pose: self.motion.pose,
            ..Default::default()
        };
        if matches!(op, 42 | 44 | 45) {
            self.check_approach(op, obs)?;
        }
        let mut limit = self.timeout;
        match op {
            // 0x48c15c. The target's live pose gates the two timed cues.
            155 => {
                let height = obs.target_height.context("missing AI2 target height")?;
                let pose = obs.target_pose.context("missing AI2 target pose")?;
                ensure!(height.is_finite(), "invalid AI2 target height");
                let angle = obs.facing_error.context("missing AI2 placement angle")?;
                ensure!(angle.is_finite(), "invalid AI2 placement angle");
                self.motion.turn_radians = angle;
                let low = height < 40.;
                self.motion.pose = if low { 19 } else { 1 };
                self.motion.placement = Some(if low {
                    [40.57, 0., -29.69]
                } else {
                    [17., 45.5, -66.94]
                });
                self.elapsed = add_seconds(self.elapsed, ms);
                if !self.route_cued && self.elapsed >= 3. {
                    self.motion.scene_cue = Some([3, 0, 1]);
                    self.route_cued = true;
                }
                if pose != 7 || self.elapsed >= 6. {
                    if !self.route_cued {
                        self.motion.scene_cue = Some([3, 1, 0]);
                    } else if pose == 7 {
                        self.motion.scene_cue = Some([3, 0, 0]);
                    }
                    self.route_cued = false;
                    self.motion.release_scene = true;
                    return Ok(Finished);
                }
                return Ok(Running);
            }
            119..=121 | 125 | 132..=134 | 136 => return self.signal(op, ms, obs),
            7 | 9 | 116..=118 | 137 | 138 => return self.encounter(op, ms, obs),
            48 | 50 | 53 | 54 | 55 | 112 | 113 => return self.dining_action(op, ms, obs),
            106..=108 => return self.invite(op, obs),
            // Route helper 0x4a7170. Stage owns the shared Gmap walk.
            op if walking_action(op) => {
                match op {
                    0 | 94 => self.motion.pose = 10,
                    29 => self.motion.pose = 12,
                    151 => {
                        self.motion.pose = 12;
                        if obs.effect_level >= 2 {
                            self.motion.body_blend = Some((ms, 0.64));
                        }
                        if obs.effect_level >= 3 && self.palette != Some(2) {
                            self.palette = Some(2);
                            self.motion.palette = Some(2);
                        }
                    }
                    153 => {
                        self.motion.pose = 12;
                        self.elapsed = add_seconds(self.elapsed, ms);
                        if !self.route_cued
                            && let Some((old, new)) = obs.route_variants
                            && old != new
                        {
                            self.motion.voice = Some([0, 2, -1]);
                            self.motion.route_variant = Some(new);
                            self.route_cued = true;
                        }
                    }
                    47 => {
                        self.reset_kitchen();
                        self.motion.pose = 1;
                    }
                    _ => {}
                }
                if obs.walking.is_none()
                    && (matches!(
                        op,
                        29 | 44 | 47 | 49 | 51 | 94 | 128 | 131 | 145 | 148 | 151 | 153
                    ) || op == 0
                        && matches!(self.program.selector(), Some(18 | 19 | 23 | 27 | 41 | 52)))
                {
                    bail!("AI2 location route required");
                }
                if obs.walking == Some(true) {
                    return Ok(Running);
                }
                if op == 153 {
                    self.route_cued = false;
                }
                self.motion.turn = 0;
                return Ok(self.advance(true));
            }
            1 | 5 => {
                if op == 5 && !self.face(obs)? {
                    return Ok(Running);
                }
                self.motion.pose = 1;
                self.motion.turn = 0;
                if !obs.use_selected_timeout {
                    self.timeout = 1.;
                    limit = 1.;
                }
            }
            12 | 13 => {
                let enabled = if op == 12 {
                    obs.intent != 3 || obs.alternate
                } else {
                    obs.intent == 3 || !obs.alternate
                };
                self.motion.pose_flag = enabled;
                if enabled {
                    self.motion.pose = if op == 12 { 19 } else { 21 };
                } else if op == 13 {
                    self.motion.pose = 1;
                }
                self.motion.turn = 0;
            }
            20 | 22 | 24 => {
                self.motion.pose = 1;
                self.motion.turn = 0;
                if op == 22 && obs.interrupted {
                    self.pc = self.program.slots().len() - 1;
                    self.motion.clear_special_wait = true;
                    return Ok(Finished);
                }
                if op == 24 && near(obs)? {
                    self.elapsed = 0.;
                    return Ok(Finished);
                }
            }
            23 => {
                if obs.interrupted {
                    self.pc = self.program.slots().len() - 1;
                    return Ok(Finished);
                }
                if near(obs)? {
                    return Ok(Finished);
                }
                if !self.face(obs)? {
                    return Ok(Running);
                }
                if !matches!(self.motion.pose, 19 | 21) {
                    self.motion.pose = 1;
                }
                return Ok(self.advance(true));
            }
            146 | 147 | 149 | 150 => return self.detour_pose(op, ms, obs),
            36 | 37 | 38 | 115 => return self.travel(op, ms, obs),
            46 => {
                self.motion.pose = 32;
                self.motion.turn = 0;
                limit = 8.;
            }
            32 | 33 | 35 | 42 | 45 | 52 | 96 | 97 | 99 | 100 | 114 | 129 | 130 => {
                let error = obs
                    .location_error
                    .context("missing AI2 location orientation")?;
                ensure!(
                    error.is_finite() && error.abs() <= std::f32::consts::PI,
                    "invalid AI2 location angle"
                );
                // 0x4a6df0. The host applies the requested turn to the transform.
                let aligned = error.abs() <= 2_f32.to_radians();
                if !aligned {
                    self.motion.turn_radians = error;
                }
                self.motion.turn = 0;
                if matches!(op, 32 | 33) {
                    let location = obs.location.context("missing AI2 rest location")?;
                    if op == 32 {
                        if !aligned {
                            return Ok(Running);
                        }
                        if location != 19 {
                            self.motion.pose = 25;
                        }
                        self.elapsed = 0.;
                    } else {
                        self.motion.pose = if location == 19 { 31 } else { 25 };
                        self.hours += u8::from(obs.time.hour_changed());
                        if self.hours < 5 {
                            return Ok(Running);
                        }
                        self.hours = 0;
                        self.motion.location_event = Some(LocationEvent::Rested);
                    }
                    return Ok(self.advance(false));
                }
                if op == 35 && obs.walking == Some(true) {
                    self.elapsed = 0.;
                    return Ok(Running);
                }
                if op == 45 {
                    self.motion.pose = if aligned { 6 } else { 9 };
                    if self.activity_blocked() {
                        self.elapsed = 0.;
                    }
                } else if op == 52 {
                    self.motion.pose = 1;
                } else if aligned || matches!(op, 35 | 42 | 129 | 130) {
                    self.motion.pose =
                        obs.location_motion.context("missing AI2 location motion")?;
                }
                if op == 100 || (!aligned && !matches!(op, 35 | 42 | 45 | 52 | 96 | 130)) {
                    return Ok(Running);
                }
                if op == 114 {
                    self.elapsed = 0.;
                    return Ok(self.advance(true));
                }
                limit = match op {
                    45 => 3.,
                    52 => 2.,
                    99 => 6.,
                    129 => 3.,
                    130 => 1.,
                    _ => limit,
                };
            }
            66 => {
                self.motion.pose = 1;
                self.face(obs)?;
                limit = 4.;
            }
            92 => return Ok(Finished),
            93 => {
                self.motion.pose = obs.location_motion.context("missing AI2 location motion")?;
                self.motion.turn = 0;
            }
            101 => {
                self.motion.pose = 1;
                self.motion.turn = 0;
                return Ok(Finished);
            }
            152 => {
                self.motion.pose = 1;
                limit = 1.;
            }
            154 => return Ok(self.advance(true)),
            _ => bail!("unsupported AI2 action {op}"),
        }
        // Original uses x87 arithmetic and rounds to a float on each store.
        let previous = self.elapsed;
        self.elapsed = if matches!(op, 42 | 45 | 46 | 52)
            && let Some(avg) = obs.frame_average
        {
            ensure!(
                avg <= Duration::from_millis(99),
                "invalid AI2 frame average"
            );
            previous + avg.as_secs_f32()
        } else {
            add_seconds(previous, ms)
        };
        if op == 42 {
            self.update_prop(obs);
        }
        if op == 46 && self.elapsed >= 2.5 {
            self.motion.play_e00 = previous < 2.5;
            self.motion.prop_pose = Some(if self.elapsed >= 6. { 3 } else { 1 });
        }
        if self.elapsed < limit {
            return Ok(Running);
        }
        self.elapsed = 0.;
        self.motion.location_event = match op {
            35 => Some(LocationEvent::EndActivity),
            42 => {
                self.activity = Default::default();
                self.motion.play_e0218 = self.program.selector() == Some(19) && obs.same_map;
                Some(LocationEvent::Activity42Finished)
            }
            46 => Some(LocationEvent::Activity46Finished),
            129 if obs.same_map && !obs.scene_busy => Some(LocationEvent::Activity129Ready),
            130 => Some(LocationEvent::Activity130Finished),
            99 => Some(if obs.same_map && distance(obs)? <= 50. {
                LocationEvent::Interact
            } else {
                LocationEvent::LoadB01
            }),
            _ => None,
        };
        let result = self.advance(!matches!(
            op,
            1 | 12 | 13 | 42 | 45 | 46 | 52 | 93 | 96 | 99
        ));
        if result == Finished {
            self.motion.completed_wait = matches!(op, 1 | 5 | 93);
            self.motion.release_target = op == 5;
            self.motion.clear_location = matches!(op, 66 | 152);
            self.motion.clear_interaction = op == 20;
            self.motion.clear_special_wait = op == 22;
        }
        Ok(result)
    }
}

fn near(obs: Observations) -> Result<bool> {
    Ok(distance(obs)? < 80.)
}

fn distance(obs: Observations) -> Result<f32> {
    let distance = obs.distance.context("missing AI2 target distance")?;
    ensure!(
        distance.is_finite() && distance >= 0.,
        "invalid AI2 target distance"
    );
    Ok(distance)
}

fn clock(delta: Duration, fraction_ns: &mut u32) -> u32 {
    // 0x43cf30 clamps a single host frame to 99 ms. Keep sub-ms host
    // precision without catching up discarded time after a long stall.
    let ns = delta.as_nanos() + u128::from(*fraction_ns);
    *fraction_ns = (ns % 1_000_000) as u32;
    (ns / 1_000_000).min(99) as u32
}
fn add_seconds(value: f32, ms: u32) -> f32 {
    (f64::from(value) + f64::from(ms) * f64::from(0.001_f32)) as f32
}

#[cfg(test)]
mod tests;
