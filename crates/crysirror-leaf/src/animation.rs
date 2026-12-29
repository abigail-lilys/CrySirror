// SPDX-License-Identifier: MPL-2.0
//! Animations (`.ani`, tagged `INAS`): pictures cut into parts, arrangements of parts,
//! and for each sprite a list of which arrangement is shown for how long.

use crate::bytes::{self, slice};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

const TAG: &[u8] = b"INAS";
const HEAD: usize = 16;
const SHEET: usize = 20;
const CHIP: usize = 24;
const PART: usize = 40;
const SPRITE: usize = 8;
const STEP: usize = 8;
/// Far more than any animation has.
const MOST: usize = 65_536;
/// Steps without a picture in a row, before an animation counts as broken.
const IDLE: usize = 4096;

/// A piece of an image, and where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub image: usize,
    pub from: [i16; 2],
    pub size: [i16; 2],
    pub at: [i16; 2],
    pub mirror: [bool; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chip {
    /// How it is drawn, as a number of the older engine's own.
    pub drawing: u16,
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Show {
        chip: usize,
        frames: u16,
        /// Something that happens with it; 0 is nothing.
        #[serde(default)]
        event: u16,
    },
    /// Starts a stretch that is repeated so many times more, or without end for 0.
    Repeat(u16),
    /// Ends that stretch.
    Again,
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    /// Frames per second.
    pub rate: u32,
    pub chips: Vec<Chip>,
    pub sprites: Vec<Vec<Step>>,
    pub images: Vec<String>,
}

fn short(data: &[u8], at: usize) -> Result<i16> {
    Ok(bytes::u16(data, at)? as i16)
}

fn pair(data: &[u8], at: usize) -> Result<[i16; 2]> {
    Ok([short(data, at)?, short(data, at + 2)?])
}

fn mirror(data: &[u8], at: usize) -> Result<[bool; 2]> {
    let bits = bytes::u32(data, at)?;
    Ok([bits & 0x10 != 0, bits & 0x20 != 0])
}

fn count(data: &[u8], at: usize) -> Result<usize> {
    let count = bytes::u32(data, at)? as usize;
    ensure!(count <= MOST, "an animation with {count} entries");
    Ok(count)
}

impl Animation {
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(data.starts_with(TAG), "not an animation");
        let mut at = HEAD;
        let mut take = |length: usize| {
            let part = slice(data, at, length);
            at += length;
            part
        };
        let sheet = take(SHEET)?;
        let rate = bytes::u32(sheet, 4)?;
        ensure!((1..=1000).contains(&rate), "{rate} frames per second");
        let [chip_count, sprite_count, image_count] =
            [count(sheet, 8)?, count(sheet, 12)?, count(sheet, 16)?];

        let mut chips = Vec::new();
        for _ in 0..chip_count {
            let head = take(CHIP)?;
            let whole = mirror(head, 8)?;
            let mut parts = Vec::new();
            for _ in 0..count(head, 20)? {
                let raw = take(PART)?;
                // The first byte switches a part on.
                if raw[0] == 0 {
                    continue;
                }
                let own = mirror(raw, 12)?;
                let image = usize::from(raw[4]);
                ensure!(image < image_count, "there is no image {image}");
                parts.push(Part {
                    image,
                    from: pair(raw, 24)?,
                    size: pair(raw, 28)?,
                    at: pair(raw, 32)?,
                    mirror: [whole[0] ^ own[0], whole[1] ^ own[1]],
                });
            }
            if head[0] == 0 {
                parts.clear();
            }
            chips.push(Chip {
                drawing: bytes::u16(head, 4)?,
                parts,
            });
        }

        let mut sprites = Vec::new();
        for _ in 0..sprite_count {
            let length = count(take(SPRITE)?, 4)?;
            let mut steps = Vec::new();
            // The end is not counted.
            for _ in 0..=length {
                let raw = take(STEP)?;
                let value = bytes::u16(raw, 2)?;
                steps.push(match bytes::u16(raw, 0)? {
                    0 => Step::End,
                    1 => {
                        let chip = usize::from(value);
                        ensure!(chip < chips.len(), "there is no arrangement {chip}");
                        let (frames, event) = (bytes::u16(raw, 4)?, bytes::u16(raw, 6)?);
                        Step::Show {
                            chip,
                            frames,
                            event,
                        }
                    }
                    2 => Step::Repeat(value),
                    3 => Step::Again,
                    other => bail!("an animation step of kind {other}"),
                });
            }
            if steps.last() != Some(&Step::End) {
                steps.push(Step::End);
            }
            sprites.push(steps);
        }

        let mut rest = data.get(at..).unwrap_or_default();
        let mut images = Vec::new();
        for _ in 0..image_count {
            let length = rest.iter().position(|byte| *byte == 0);
            let length = length.context("the names of images are cut off")?;
            images.push(bytes::name(&rest[..=length]));
            rest = &rest[length + 1..];
        }
        Ok(Self {
            rate,
            chips,
            sprites,
            images,
        })
    }
}

/// A sprite of an animation on its way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playing {
    pub animation: Animation,
    sprite: usize,
    step: usize,
    /// Frames that the step was shown.
    shown: u16,
    /// Frames times ticks per second that are still to go by.
    due: u32,
    /// Where stretches start, and how often each goes on; nothing goes on without end.
    repeats: Vec<(usize, Option<u16>)>,
    /// How often the whole is played; 0 is without end.
    rounds: u32,
    /// Whether the last picture stays.
    stays: bool,
    running: bool,
    /// What happened since someone asked.
    #[serde(default)]
    events: Vec<u16>,
    /// How often a stretch came to its end.
    #[serde(default)]
    turns: u32,
    /// Leaves the next stretch when it is over.
    #[serde(default)]
    leaves: bool,
}

impl Playing {
    pub fn new(animation: Animation, sprite: usize, rounds: u32, stays: bool) -> Self {
        Self {
            running: sprite < animation.sprites.len(),
            animation,
            sprite,
            step: 0,
            shown: 0,
            due: 0,
            repeats: Vec::new(),
            rounds,
            stays,
            events: Vec::new(),
            turns: 0,
            leaves: false,
        }
    }

    /// Goes on after the current stretch.
    pub fn leave(&mut self) {
        self.leaves = true;
    }

    /// Stops when it is through.
    pub fn last_round(&mut self) {
        self.rounds = 1;
    }

    pub fn turns(&self) -> u32 {
        self.turns
    }

    pub fn take_events(&mut self) -> Vec<u16> {
        std::mem::take(&mut self.events)
    }

    /// Goes to the last picture, if there is one.
    pub fn finish(&mut self) {
        if self.running && !self.endless() {
            self.stop();
        }
    }

    fn stop(&mut self) {
        self.repeats.clear();
        self.running = false;
        let shows = |step: &Step| matches!(step, Step::Show { .. });
        self.step = self.steps().iter().rposition(shows).unwrap_or(0);
    }

    /// Whether something waits for it in vain.
    pub fn endless(&self) -> bool {
        let steps = self.steps();
        self.rounds == 0 || steps.contains(&Step::Repeat(0))
    }

    pub fn running(&self) -> bool {
        self.running
    }

    pub fn pause(&mut self) {
        self.running = false;
    }

    fn steps(&self) -> &[Step] {
        let steps = self.animation.sprites.get(self.sprite);
        steps.map_or(&[], |steps| &**steps)
    }

    /// The arrangement on the screen.
    pub fn chip(&self) -> Option<&Chip> {
        if !self.running && !self.stays {
            return None;
        }
        // Before the first frame, and while a stretch starts, the next one is there.
        let steps = self.steps().get(self.step..)?;
        let chip = steps.iter().find_map(|step| match step {
            Step::Show { chip, .. } => Some(*chip),
            _ => None,
        })?;
        self.animation.chips.get(chip)
    }

    /// Lets one tick of so many in a second pass.
    pub fn tick(&mut self, ticks_per_second: u32) {
        if !self.running {
            return;
        }
        self.due += self.animation.rate;
        while self.running && self.due >= ticks_per_second {
            self.due -= ticks_per_second;
            self.frame();
        }
    }

    fn frame(&mut self) {
        for _ in 0..IDLE {
            match self.steps().get(self.step).copied() {
                Some(Step::Show { frames, event, .. }) => {
                    if self.shown < frames {
                        self.shown += 1;
                        if self.shown == 1 && event != 0 {
                            self.events.push(event);
                        }
                        let next = self.steps().get(self.step + 1);
                        if self.shown == frames && next == Some(&Step::Again) {
                            self.turns = self.turns.wrapping_add(1);
                        }
                        return;
                    }
                    (self.step, self.shown) = (self.step + 1, 0);
                }
                Some(Step::Repeat(times)) => {
                    let left = (times > 0).then_some(times);
                    self.repeats.push((self.step + 1, left));
                    self.step += 1;
                }
                Some(Step::Again) => match self.repeats.last_mut() {
                    Some(_) if self.leaves => {
                        self.leaves = false;
                        self.repeats.pop();
                        self.step += 1;
                    }
                    Some((start, None)) => self.step = *start,
                    Some((start, Some(left))) if *left > 0 => {
                        *left -= 1;
                        self.step = *start;
                    }
                    _ => {
                        self.repeats.pop();
                        self.step += 1;
                    }
                },
                Some(Step::End) | None => {
                    if self.rounds == 1 {
                        self.stop();
                        return;
                    }
                    self.repeats.clear();
                    self.rounds = self.rounds.saturating_sub(1);
                    self.step = 0;
                }
            }
        }
        // Nothing in it takes time.
        self.running = false;
    }
}
