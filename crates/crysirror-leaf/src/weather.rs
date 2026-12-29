// SPDX-License-Identifier: MPL-2.0
//! Weather: small things that drift over the picture. They come one by one, sway, and
//! enter again on the other side until there are to be fewer of them. Rain falls
//! straight, and all of it at once.

use crate::stage::{HEIGHT, WIDTH};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// The older engine that this follows drew on a screen of so many lines.
const LINES: f32 = 600.0;
/// How far outside of the screen something enters.
const EDGE: f32 = 40.0;
const MOST: i32 = 512;
/// Ticks between two new ones.
const EACH: u32 = 5;
/// New drops of rain in a tick.
const DROPS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// The engines have a number for it and draw nothing, so its look is this crate's own.
    Rain,
    Petals,
    /// These rise.
    Sparks,
    Snow,
}

impl Kind {
    /// By the number that scripts have. *White Album 2* has 4 for snow, older games 3.
    pub fn from_number(number: i32) -> Option<Self> {
        match number {
            0 => Some(Self::Rain),
            1 => Some(Self::Petals),
            2 => Some(Self::Sparks),
            3 | 4 => Some(Self::Snow),
            _ => None,
        }
    }

    /// Sizes that there are, the first one the largest and fastest.
    fn sizes(self) -> u8 {
        match self {
            Self::Snow | Self::Rain => 4,
            Self::Petals | Self::Sparks => 6,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Flake {
    size: u8,
    at: [f32; 2],
    /// Pixels per tick, before wind and speed.
    drift: [f32; 2],
    age: u32,
}

/// Strengths as scripts give them; 10 is a usual speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strength {
    pub wind: i32,
    pub speed: i32,
    pub amount: i32,
}

impl Strength {
    /// What scripts leave at nothing would not show.
    fn usual(self) -> Self {
        let or = |value: i32, other: i32| if value > 0 { value } else { other };
        Self {
            wind: self.wind.clamp(-1000, 1000),
            speed: or(self.speed, 10).min(1000),
            amount: or(self.amount, 160).min(MOST),
        }
    }
}

/// Middle, half the width and height, and colour of something to draw.
pub type Dot = ([f32; 4], [u8; 4]);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    kind: Kind,
    /// Behind the characters.
    pub behind: bool,
    #[serde(default = "wide")]
    screen: [f32; 2],
    wind: f32,
    speed: f32,
    to: Strength,
    flakes: Vec<Flake>,
    clock: u32,
    ending: bool,
    random: u64,
}

fn wide() -> [f32; 2] {
    [WIDTH, HEIGHT]
}

fn approach(value: f32, to: i32) -> f32 {
    value + (to as f32 - value).clamp(-1.0, 1.0)
}

impl Weather {
    pub fn new(kind: Kind, strength: Strength, behind: bool, random: u64) -> Self {
        let to = strength.usual();
        Self {
            kind,
            behind,
            screen: wide(),
            wind: to.wind as f32,
            speed: to.speed as f32,
            to,
            flakes: Vec::new(),
            clock: 0,
            ending: false,
            random,
        }
    }

    /// The same on a screen of another size.
    pub fn on(self, screen: [f32; 2]) -> Self {
        Self { screen, ..self }
    }

    /// Goes over to other strengths little by little.
    pub fn change(&mut self, strength: Strength) {
        self.to = strength.usual();
    }

    /// Nothing new comes, and the rest drifts away.
    pub fn end(&mut self) {
        self.ending = true;
    }

    pub(crate) fn target(&self) -> Strength {
        self.to
    }

    pub fn ending(&self) -> bool {
        self.ending
    }

    pub fn over(&self) -> bool {
        self.ending && self.flakes.is_empty()
    }

    /// From 0 to 1.
    fn random(&mut self) -> f32 {
        self.random = (self.random)
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(0x1405_7b7e_f767_814f);
        (self.random >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn tick(&mut self) {
        self.clock = self.clock.wrapping_add(1);
        self.wind = approach(self.wind, self.to.wind);
        self.speed = approach(self.speed, self.to.speed);
        let most = if self.ending {
            0
        } else {
            self.to.amount as usize
        };
        let new = match self.kind {
            Kind::Rain => DROPS,
            _ => usize::from(self.clock.is_multiple_of(EACH)),
        };
        for _ in 0..new.min(most.saturating_sub(self.flakes.len())) {
            let flake = self.flake();
            self.flakes.push(flake);
        }
        let (wind, speed) = (self.wind / 10.0, self.speed / 10.0);
        let down = if self.kind == Kind::Sparks { -1.0 } else { 1.0 };
        let rain = self.kind == Kind::Rain;
        let screen = self.screen;
        let scale = screen[1] / LINES;
        let mut index = 0;
        self.flakes.retain_mut(|flake| {
            let sway = match rain {
                true => 0.0,
                false => (flake.age as f32 / 256.0 * TAU).cos(),
            };
            flake.at[0] += flake.drift[0] * (sway + wind) * scale;
            flake.at[1] += flake.drift[1] * speed * down * scale;
            flake.age = flake.age.wrapping_add(1);
            // Those above the wanted number leave at the edge.
            let stays = index < most;
            let mut inside = true;
            for (place, screen) in flake.at.iter_mut().zip(screen) {
                let across = screen + EDGE;
                if *place >= screen {
                    (*place, inside) = (*place - across, false);
                } else if *place < -EDGE {
                    (*place, inside) = (*place + across, false);
                }
            }
            let kept = inside || stays;
            index += usize::from(kept);
            kept
        });
    }

    fn flake(&mut self) -> Flake {
        let sizes = self.kind.sizes();
        let size = (self.random() * f32::from(sizes)) as u8;
        let fastest = f32::from(sizes - size);
        let outside = self.random() * EDGE;
        let y = match self.kind {
            Kind::Sparks => self.screen[1] - 1.0 - outside,
            _ => -outside,
        };
        Flake {
            size,
            at: [self.random() * self.screen[0], y],
            drift: match self.kind {
                Kind::Rain => [2.0, 12.0 + 2.0 * fastest],
                _ => std::array::from_fn(|_| (self.random() * fastest + 1.0) / 2.0),
            },
            age: (self.random() * 256.0) as u32,
        }
    }

    pub fn dots(&self) -> Vec<Dot> {
        if self.kind == Kind::Rain {
            return self
                .flakes
                .iter()
                .flat_map(|drop| self.streak(drop))
                .collect();
        }
        let dot = |flake: &Flake| {
            let near = f32::from(self.kind.sizes() - flake.size);
            let (radius, color) = match self.kind {
                Kind::Snow => {
                    let opacity = 130.0 + 25.0 * near;
                    (1.0 + near * 1.5, [255, 255, 255, opacity as u8])
                }
                Kind::Petals => (2.5 + near * 0.6, [255, 190, 205, 230]),
                Kind::Sparks => {
                    let glow = (flake.age as f32 * 0.15).sin() * 40.0;
                    let green = (150.0 + glow) as u8;
                    (1.5 + near * 0.6, [255, green, 80, 230])
                }
                Kind::Rain => (0.0, [0; 4]),
            };
            let [x, y] = flake.at;
            ([x, y, radius, radius], color)
        };
        self.flakes.iter().map(dot).collect()
    }

    /// A drop of rain: pieces along its way.
    fn streak(&self, drop: &Flake) -> [Dot; 4] {
        let near = f32::from(self.kind.sizes() - drop.size);
        let long = 12.0 + 5.0 * near;
        let steps = [
            drop.drift[0] * self.wind / 10.0,
            drop.drift[1] * self.speed / 10.0,
        ];
        let way = steps[0].hypot(steps[1]).max(1.0);
        std::array::from_fn(|piece| {
            let at = (piece as f32 + 0.5) / 4.0 * long;
            let [x, y]: [f32; 2] =
                std::array::from_fn(|axis| drop.at[axis] - steps[axis] / way * at);
            let color = [205, 220, 240, (50.0 + 25.0 * near) as u8];
            ([x, y, 0.5 + 0.25 * near, long / 5.0], color)
        })
    }
}
