// SPDX-License-Identifier: MPL-2.0
//! What bends the background. Characters and slots in front of it stay as they are.

use super::{HEIGHT, WIDTH};
use crate::{
    bend::Bend,
    stage::{Glide, progress},
};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Angles are bytes, and grow by one in a tick.
fn turn(ticks: u64) -> f32 {
    (ticks % 256) as f32 / 256.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waves {
    /// Like water, or else rows go up and down.
    pub water: bool,
    /// The first number, 0 to 256.
    pub strength: Glide,
    pub start: u64,
}

impl Waves {
    pub fn bend(&self, now: u64) -> Bend {
        let strength = self.strength.value(now)[0];
        let turn = turn(now.saturating_sub(self.start));
        match self.water {
            true => Bend::Water {
                much: strength / 256.0,
                turn,
            },
            false => Bend::Waves {
                height: strength / 10.0,
                turn,
            },
        }
    }
}

/// A lens that goes from one end to the other and back.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Warp {
    pub round: bool,
    /// 0 to 255.
    pub level: i32,
    pub at: [f32; 2],
    pub start: u64,
    /// Ticks of one way.
    pub length: u64,
    /// How many ways it goes; 0 is without end.
    pub times: u64,
    /// Begins at the other end.
    pub back: bool,
}

impl Warp {
    pub fn over(&self, now: u64) -> bool {
        self.times > 0 && now >= self.start + self.length * self.times
    }

    pub fn bend(&self, now: u64) -> Bend {
        let time = now.saturating_sub(self.start);
        let length = self.length.max(1);
        let back = self.back ^ (time / length % 2 == 1);
        let turned = (time % length) as f32 / length as f32 / 2.0;
        let turned = turned + if back { 0.5 } else { 0.0 };
        let most = 4096.0 / (64 + 255 - self.level.clamp(0, 255)) as f32;
        Bend::Lens {
            at: self.at,
            pull: (turned * TAU).cos() * most,
            round: self.round,
        }
    }
}

/// The background sinks under falling drops and gets black.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drowning {
    pub start: u64,
    pub seed: u16,
}

impl Drowning {
    pub const LENGTH: u64 = 128;

    /// How it is bent, and how much of it is black.
    pub fn look(&self, now: u64) -> (Bend, f32) {
        let time = now.saturating_sub(self.start).min(Self::LENGTH);
        let half = Self::LENGTH / 2;
        let bend = Bend::Drops {
            time: time as f32,
            seed: self.seed % 1024,
        };
        (bend, progress(time, half, half))
    }
}

/// The middle of the screen.
pub const MIDDLE: [f32; 2] = [WIDTH / 2.0, HEIGHT / 2.0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lens_goes_back_and_forth() {
        let warp = Warp {
            round: false,
            level: 255,
            at: MIDDLE,
            start: 10,
            length: 20,
            times: 3,
            back: false,
        };
        let pull = |now| match warp.bend(now) {
            Bend::Lens { pull, .. } => pull.round(),
            _ => panic!(),
        };
        assert_eq!(
            [10, 20, 30, 40, 50].map(pull),
            [64.0, 0.0, -64.0, 0.0, 64.0]
        );
        assert!(!warp.over(69) && warp.over(70));
    }
}
