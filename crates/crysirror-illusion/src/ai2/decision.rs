// SPDX-License-Identifier: MPL-2.0
//! AI2 actor arbitration. Map object keys come from 0x4a9c50. A group
//! and kind select a set of transforms, never a Gmap waypoint index.
use super::{LocationEvent, add_seconds};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeChange {
    hour: Option<u8>,
}
impl TimeChange {
    // 0x41f2c0 observes the current hour once, including at midnight.
    pub fn between(before: u8, after: u8) -> Result<Self> {
        ensure!(before < 24 && after < 24, "invalid AI2 hour");
        Ok(Self {
            hour: (after != before).then_some(after),
        })
    }
    pub fn hour_changed(self) -> bool {
        self.hour.is_some()
    }
    pub fn three_hour_tick(self) -> bool {
        self.hour.is_some_and(|h| h % 3 == 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Destination {
    Here,
    Approach,
    Search { group: u8, kind: u8 },
    Fixed(u8),
    Object { map: u8, group: u8, kind: u8 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    pub selector: u32,
    pub destination: Destination,
    /// Override the selected object's pose, if specified by the request.
    pub pose: Option<u32>,
}
impl Decision {
    pub(crate) fn fixed(selector: u32, id: u8) -> Self {
        Self {
            selector,
            destination: Destination::Fixed(id),
            pose: None,
        }
    }
    fn object(selector: u32, map: u8, group: u8, kind: u8, pose: u32) -> Self {
        Self {
            selector,
            destination: Destination::Object { map, group, kind },
            pose: Some(pose),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WorldReaction {
    Signal = 4,
    Approach = 7,
}

/// World inputs to the actor's priority pass. One-shot roaming requests
/// are consumed only by a committed scene step.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stimuli {
    pub roam: bool,
    pub inhibit_mood_decay: bool,
    pub after_rest: bool,
    pub priority_19: bool,
    pub priority_40_enabled: bool,
    pub variant: u8,
    pub target_pose: u32,
    pub target_on_map: bool,
    /// One-shot result of the world reaction picker at actor +73612.
    pub reaction: Option<WorldReaction>,
    pub target_height: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Planner {
    pub stimuli: Stimuli,
    pub counters: [u8; 6],
    pub mood: u8,
    pub priority: u8,
    pub locked: bool,
    pub rested: bool,
    mood_elapsed: f32,
    seed: u32,
}
impl Planner {
    pub fn new(seed: u32) -> Self {
        Self {
            seed,
            ..Self::default()
        }
    }
    // The original CRT stream is part of the transaction, including retries.
    pub(crate) fn peek(&self) -> [u16; 2] {
        let mut copy = self.clone();
        [copy.sample(32768) as u16, copy.sample(32768) as u16]
    }
    pub(crate) fn sample(&mut self, count: usize) -> usize {
        self.seed = self.seed.wrapping_mul(214013).wrapping_add(2531011);
        ((self.seed >> 16) as usize & 0x7fff) % count
    }
    // 0x4aa6e0: a competing task cannot lower the current priority floor.
    fn rank(&self) -> u8 {
        let [a, b, c, d, e, f] = self.counters;
        let s = self.stimuli;
        [
            (1, true),
            (5, a >= 3),
            (7, self.rested && s.after_rest),
            (9, e >= 15),
            (10, c >= 8),
            (11, d >= 16),
            (19, s.priority_19),
            (24, d >= 20),
            (25, b >= 6),
            (26, b >= 8),
            (32, d >= 30),
            (33, b >= 10),
            (40, f >= 12 && s.priority_40_enabled),
        ]
        .into_iter()
        .rev()
        .find(|&(p, enabled)| enabled && p >= self.priority)
        .map_or(0, |(p, _)| p)
    }

    pub(crate) fn tick(
        &mut self,
        map: u8,
        intent: u32,
        time: TimeChange,
        ms: u32,
    ) -> Result<Option<Decision>> {
        let s = self.stimuli;
        ensure!(
            map < 11 && s.target_height.is_finite(),
            "invalid AI2 decision inputs"
        );
        if std::mem::take(&mut self.stimuli.roam) {
            if self.locked {
                return Ok(None);
            }
            // 0x4a7a50
            let kind = self.sample(3);
            return Ok(Some(Decision::object(
                55 + kind as u32,
                1,
                0,
                kind as u8,
                [1, 19, 29][kind],
            )));
        }
        if time.three_hour_tick() && !matches!(intent, 23 | 41) {
            for value in &mut self.counters {
                *value = value.saturating_add(1).min(99);
            }
        }
        self.mood_elapsed = if s.inhibit_mood_decay {
            0.
        } else {
            add_seconds(self.mood_elapsed, ms)
        };
        if self.mood_elapsed >= 30. {
            self.mood_elapsed = 0.;
            self.mood = match self.mood {
                1 | 3 => 0,
                2 => 3,
                4 => 1,
                other => other,
            };
        }
        if self.locked {
            return Ok(None);
        }
        let rank = self.rank();
        if rank == 0 {
            return Ok(None);
        }
        self.priority = rank;
        let plan = match rank {
            // 0x4a7c10. Existing actions continue until a reaction is selected.
            1 | 5 if s.reaction.is_some() => match self.stimuli.reaction.take() {
                Some(WorldReaction::Signal) => Decision::object(91, map, 0, 0, 1),
                Some(WorldReaction::Approach) => Decision {
                    selector: 89,
                    destination: Destination::Approach,
                    pose: None,
                },
                None => unreachable!(),
            },
            1 | 5 if map == 0 && s.target_on_map && s.target_height >= 40. => {
                Decision::fixed(88, 1)
            }
            1 | 5 if map == 1 && s.target_on_map && intent == 0 => {
                let pose = [19, 21, 23][self.sample(3)];
                self.sample(13);
                if self.sample(10) == 0 {
                    Decision::fixed(88, 2)
                } else {
                    Decision::object(56, 0, 0, 2, pose)
                }
            }
            1 | 5 => return Ok(None),
            7 => Decision::object(21, 1, 1, 1, 1),
            40 => Decision::object(61, 1, 1, 2, 1),
            9 | 19 => {
                ensure!(s.variant <= 2, "unknown AI2 activity variant");
                if map <= 1 && s.variant == 1 && self.sample(3) == 0 {
                    Decision::object(18, 1, 0, 9, 1)
                } else {
                    Decision::fixed(18, 38 + u8::from(map > 1) + 2 * u8::from(s.variant == 1))
                }
            }
            // 28/29 are live stages of selector 27. A new sequence always
            // starts in the preparation phase.
            10 => Decision::fixed(27, 51),
            // 0x4a74e0
            11 | 24 | 32 => match (s.target_pose, self.mood, s.target_height >= 40.) {
                (7, 2, true) => Decision::fixed(23, 17),
                (7, 2 | 3, _) => Decision::fixed(23, 16),
                (7, _, true) => Decision::fixed(41, 19),
                (7, _, false) => Decision::fixed(23, 17),
                _ => Decision::fixed(23, 16),
            },
            // 0x4a9570, ordinary map table.
            25 => {
                let (kind, pose, area) = [
                    (5, 29, 1),
                    (5, 29, 1),
                    (4, 19, 6),
                    (4, 19, 3),
                    (4, 19, 3),
                    (4, 19, 6),
                    (4, 19, 6),
                    (5, 29, 7),
                    (4, 19, 6),
                    (5, 29, 7),
                    (5, 29, 7),
                ][map as usize];
                Decision::object(19, area, 0, kind, pose)
            }
            26 => {
                if map == 1 || map == 0 && self.sample(2) == 1 {
                    Decision::object(24, 0, 0, 3, 19)
                } else {
                    Decision {
                        selector: 24,
                        destination: Destination::Search { group: 0, kind: 3 },
                        pose: Some(19),
                    }
                }
            }
            33 => Decision {
                selector: 26,
                destination: Destination::Here,
                pose: None,
            },
            _ => unreachable!(),
        };
        self.locked = true;
        Ok(Some(plan))
    }
    pub(crate) fn travel_destination(&mut self, area: u8, returning: bool) -> Decision {
        if returning {
            Decision::fixed(18, 38 + u8::from(area > 1))
        } else if area > 1 {
            Decision::fixed(18, 41)
        } else if self.sample(3) == 0 {
            Decision::object(18, 1, 0, 9, 1)
        } else {
            Decision::fixed(18, 40)
        }
    }
    // 0x4aad40 checks the pending needs even while the actor is locked.
    pub(crate) fn interrupt_wait(&self) -> bool {
        let [_, b, c, d, e, f] = self.counters;
        let s = self.stimuli;
        (s.after_rest && self.rested)
            || c >= 8
            || d >= 16
            || s.priority_19
            || e >= 15
            || b >= 6
            || (f >= 12 && s.priority_40_enabled)
    }
    pub(crate) fn complete(&mut self, event: LocationEvent) {
        match event {
            LocationEvent::Outbound | LocationEvent::Return | LocationEvent::Detour(_) => return,
            LocationEvent::EncounterFinished => self.priority = 0,
            LocationEvent::DiningFinished => {
                self.counters[2] = 0;
                self.priority = 0;
            }
            LocationEvent::Activity38Finished => {
                self.counters[0] = 0;
                self.counters[4] = 0;
                self.priority = 0;
                self.stimuli.variant = 0;
                self.stimuli.priority_19 = false;
            }
            LocationEvent::Activity42Finished => {
                self.counters[1] = 0;
                self.priority = 0;
            }
            LocationEvent::Activity46Finished => {
                self.counters[1] = 0;
                self.priority = 0;
                self.stimuli.priority_19 = true;
            }
            LocationEvent::Activity129Ready => return,
            LocationEvent::Activity130Finished => {
                self.counters[5] = 0;
                self.priority = 0;
            }
            LocationEvent::Rested => {
                self.counters[3] = 0;
                self.rested = true;
                self.priority = 0;
            }
            LocationEvent::EndActivity => self.counters[0] = 0,
            LocationEvent::Interact | LocationEvent::LoadB01 => self.priority = 0,
        }
        self.locked = false;
    }
}
