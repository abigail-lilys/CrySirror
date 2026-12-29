// SPDX-License-Identifier: MPL-2.0
//! Visual effects and transitions. The references name them but do not record how they
//! look, so shapes, sizes and times here are this crate's own.

use crate::{
    player::{Asset, Draw, HEIGHT, Layer, WIDTH},
    profile::{Effect, Transition},
    prt::Image,
};
use std::f32::consts::{PI, TAU};

const FULL: [f32; 4] = [0.0, 0.0, WIDTH, HEIGHT];
const SHAKE_MS: u64 = 400;
const FLASH_MS: u64 = 250;
/// The eye opening or closing: Ever17's scripts wait 30 ticks after starting it, and
/// only the group that ends everything stops it.
const EYE_MS: u64 = 500;
const TEXTURE: [u32; 2] = [200, 150];
const BARS: usize = 16;

pub fn transition_ms(transition: Transition) -> u64 {
    match transition {
        Transition::Cut => 0,
        // As in the reference.
        Transition::Fade => 100,
        Transition::Bars { .. } => 800,
    }
}

impl Effect {
    /// Milliseconds after which the effect ends by itself.
    pub fn length(self) -> Option<u64> {
        match self {
            Self::StrongShake | Self::Shake => Some(SHAKE_MS),
            Self::Flash => Some(FLASH_MS),
            Self::PinkBars { .. } => Some(EYE_MS),
            _ => None,
        }
    }

    /// Whether the effect needs [`Asset::Effect`].
    pub fn has_texture(self) -> bool {
        matches!(
            self,
            Self::Mist | Self::Rays | Self::Petals | Self::Rain | Self::Snow
        )
    }
}

/// How far the picture is moved.
pub fn shake(effect: Effect, time: u64) -> [f32; 2] {
    let t = time as f32;
    let rest = (1.0 - t / SHAKE_MS as f32).max(0.0);
    let size = match effect {
        Effect::StrongShake => 16.0 * rest,
        Effect::Shake => 8.0 * rest,
        Effect::LongShake => 4.0,
        _ => 0.0,
    };
    [size * (t * 0.07).sin(), size * (t * 0.09).cos()]
}

pub fn shift(draws: &mut [Draw], [x, y]: [f32; 2]) {
    for draw in draws {
        if let Draw::Fill { rect, .. } | Draw::Image { target: rect, .. } = draw {
            rect[0] += x;
            rect[1] += y;
        }
    }
}

/// What lies over the picture. `direction` is the variable the effect names.
pub fn overlay(effect: Effect, time: u64, direction: i32) -> Option<Layer> {
    let seconds = time as f32 / 1000.0;
    let texture = |x: f32, y: f32| Draw::Image {
        asset: Asset::Effect(effect),
        source: [0.0, 0.0, TEXTURE[0] as f32, TEXTURE[1] as f32],
        target: [x, y, WIDTH, HEIGHT],
    };
    let pulse = 0.8 + 0.2 * (seconds * PI).sin();
    // Two copies that follow each other down the screen.
    let falling = |speed: f32| {
        let y = (seconds * speed) % HEIGHT;
        Layer {
            opacity: 1.0,
            draws: vec![texture(0.0, y), texture(0.0, y - HEIGHT)],
        }
    };
    let plain = |color: [u8; 4], opacity: f32| Layer {
        opacity,
        draws: vec![Draw::Fill { rect: FULL, color }],
    };
    Some(match effect {
        Effect::Rays => Layer {
            opacity: pulse,
            draws: vec![texture(0.0, 0.0)],
        },
        Effect::Petals => falling(90.0),
        Effect::Snow => falling(60.0),
        Effect::Rain => falling(1400.0),
        Effect::Filter => plain([24, 32, 64, 255], 0.35),
        Effect::Blink => plain([0, 0, 0, 255], 0.35 + 0.35 * (seconds * TAU).sin()),
        Effect::Flash => plain([255; 4], 1.0 - (time as f32 / FLASH_MS as f32).min(1.0)),
        Effect::Mist => {
            let x = (seconds * 40.0) % WIDTH;
            Layer {
                opacity: 1.0,
                draws: vec![texture(x, 0.0), texture(x - WIDTH, 0.0)],
            }
        }
        Effect::WhiteEdges => {
            let mut draws = Vec::new();
            for i in 0..12u8 {
                let at = f32::from(i) * 5.0;
                let color = [255, 255, 255, 230 - i * 19];
                let (width, height) = (WIDTH - at * 2.0, HEIGHT - at * 2.0);
                for rect in [
                    [at, at, width, 5.0],
                    [at, HEIGHT - at - 5.0, width, 5.0],
                    [at, at + 5.0, 5.0, height - 10.0],
                    [WIDTH - at - 5.0, at + 5.0, 5.0, height - 10.0],
                ] {
                    draws.push(Draw::Fill { rect, color });
                }
            }
            Layer {
                opacity: 1.0,
                draws,
            }
        }
        Effect::PinkBars { .. } => {
            let step = WIDTH / 8.0;
            let shift = (seconds * 120.0) % step;
            let mut draws = Vec::new();
            for right in [true, false] {
                if (right && direction == 1) || (!right && direction == 0) {
                    continue;
                }
                for i in 0..=8 {
                    let x = (i as f32 - 1.0) * step + if right { shift } else { step - shift };
                    let rect = [x, 0.0, step / 2.0, HEIGHT];
                    draws.push(Draw::Fill {
                        rect,
                        color: [255, 150, 190, 255],
                    });
                }
            }
            Layer {
                opacity: 0.35,
                draws,
            }
        }
        _ => return None,
    })
}

/// Distance to the nearest of some scattered points; each is `length` high. The
/// pattern repeats at the edges.
fn spot(x: u32, y: u32, length: u32) -> f32 {
    let [width, height] = TEXTURE;
    let mut near = f32::MAX;
    let mut seed = 0x2545_f491u32;
    for _ in 0..70 {
        seed = seed.wrapping_mul(0x41c6_4e6d).wrapping_add(0x3039);
        let point = [(seed >> 8) % width, (seed >> 17) % height];
        let across = x.abs_diff(point[0]);
        let across = across.min(width - across);
        let down = (y + height - point[1]) % height;
        let down = if down < length {
            0
        } else {
            (down - length + 1).min(height - down)
        };
        near = near.min((across as f32).hypot(down as f32));
    }
    near
}

/// The image behind [`Asset::Effect`].
pub fn texture(effect: Effect) -> Image {
    let [width, height] = TEXTURE;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let (color, strength) = match effect {
                Effect::Rays => {
                    // From the upper right corner.
                    let (dx, dy) = (1.05 - u, v + 0.05);
                    let angle = dy.atan2(dx);
                    let beams = ((angle * 23.0).sin() + (angle * 41.0 + 1.0).sin()) / 2.0;
                    ([255, 250, 220], beams * (1.0 - dx.hypot(dy) / 1.4))
                }
                Effect::Snow => ([255; 3], 2.0 - spot(x, y, 1) * 1.2),
                Effect::Petals => ([255, 190, 215], 2.4 - spot(x, y, 1)),
                Effect::Rain => ([200, 215, 235], 1.1 - spot(x, y, 12) * 0.8),
                // Whole waves, so that the left and right edges meet.
                _ => {
                    let wave = (TAU * u + v * 5.0).sin() + (TAU * u * 3.0 - v * 9.0).sin() * 0.5;
                    ([255; 3], 0.35 + wave * 0.2)
                }
            };
            rgba.extend(color);
            rgba.push((strength.clamp(0.0, 1.0) * 200.0) as u8);
        }
    }
    let base_width = width;
    Image {
        width,
        height,
        offset: [0; 2],
        base_width,
        has_alpha: true,
        rgba,
    }
}

/// The part of `draw` between `left` and `left + width`, squeezed around its middle.
fn slice(draw: &Draw, left: f32, width: f32, squeeze: f32) -> Option<Draw> {
    let cut = |rect: &[f32; 4]| {
        let (start, end) = (rect[0].max(left), (rect[0] + rect[2]).min(left + width));
        (end > start && rect[2] > 0.0).then_some((start, end))
    };
    let place = |start: f32, end: f32, rect: &[f32; 4]| {
        let middle = left + width / 2.0;
        [
            middle + (start - middle) * squeeze,
            rect[1],
            (end - start) * squeeze,
            rect[3],
        ]
    };
    Some(match draw {
        Draw::Fill { rect, color } => {
            let (start, end) = cut(rect)?;
            Draw::Fill {
                rect: place(start, end, rect),
                color: *color,
            }
        }
        Draw::Image {
            asset,
            source,
            target,
        } => {
            let (start, end) = cut(target)?;
            let scale = source[2] / target[2];
            let x = source[0] + (start - target[0]) * scale;
            let source = [x, source[1], (end - start) * scale, source[3]];
            Draw::Image {
                asset: asset.clone(),
                source,
                target: place(start, end, target),
            }
        }
        Draw::Text { .. } => return None,
    })
}

/// Blends two pictures; `part` runs from 0 to 1.
pub fn blend(transition: Transition, old: &[Draw], new: Vec<Draw>, part: f32) -> Vec<Layer> {
    let Transition::Bars { reverse } = transition else {
        return vec![
            Layer {
                opacity: 1.0,
                draws: old.to_vec(),
            },
            Layer {
                opacity: part,
                draws: new,
            },
        ];
    };
    let mut draws = vec![Draw::Fill {
        rect: FULL,
        color: [0, 0, 0, 255],
    }];
    let width = WIDTH / BARS as f32;
    for i in 0..BARS {
        // The turn runs across the screen; each bar takes half of the time.
        let order = if reverse { BARS - 1 - i } else { i };
        let turned = (part * 2.0 - order as f32 / (BARS - 1) as f32).clamp(0.0, 1.0);
        let squeeze = (turned * PI).cos();
        let side = if squeeze > 0.0 { old } else { &new };
        let left = i as f32 * width;
        draws.extend(
            side.iter()
                .filter_map(|draw| slice(draw, left, width, squeeze.abs())),
        );
    }
    vec![Layer {
        opacity: 1.0,
        draws,
    }]
}
