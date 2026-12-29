// SPDX-License-Identifier: MPL-2.0
//! Drops that splash on the background, one in each tick, at places of their own.

use super::{HEIGHT, WIDTH, stage::picture};
use crate::scene::{Asset, Layer, Paint, Sizes};
use serde::{Deserialize, Serialize};

/// So many are there at a time.
const MOST: u64 = 100;
/// Pictures of a kind of drop, and in each the drop at three times side by side.
const LOOKS: u64 = 3;
const PHASES: u64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stains {
    /// How many kinds of drops there are, from small to large.
    kinds: u64,
    start: u64,
    length: u64,
    random: u64,
}

/// Numbers that look random, from a number.
fn mix(value: u64) -> u64 {
    let value = (value ^ value >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ value >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ value >> 31
}

fn image(kind: u64, look: u64) -> Asset {
    let mut asset = picture("grp", format!("e10{kind}{look}.bmp"));
    if let Asset::Picture { key, .. } = &mut asset {
        *key = Some([0; 3]);
    }
    asset
}

impl Stains {
    pub fn new(kind: i32, start: u64, length: u64, random: u64) -> Self {
        Self {
            kinds: kind.clamp(0, 2) as u64 + 1,
            start,
            length,
            random,
        }
    }

    pub fn over(&self, now: u64) -> bool {
        now >= self.start + self.length
    }

    pub fn wanted(&self, out: &mut Vec<Asset>) {
        let kinds = 0..self.kinds;
        out.extend(kinds.flat_map(|kind| (0..LOOKS).map(move |look| image(kind, look))));
    }

    pub fn layers(&self, now: u64, sizes: Sizes) -> Vec<Layer> {
        let age = now.saturating_sub(self.start);
        let drop = |number: u64| {
            let chance = mix(self.random.wrapping_add(number.wrapping_mul(0x9e37_79b9)));
            let asset = image(chance % self.kinds, chance / 8 % LOOKS);
            let [width, height] = sizes(&asset)?;
            let width = (width / PHASES as f32).trunc();
            let at = [
                (chance >> 16) as u16 as f32 / 65536.0 * WIDTH - width / 2.0,
                (chance >> 32) as u16 as f32 / 65536.0 * HEIGHT - height / 2.0,
            ];
            let phase = (age - number).min(PHASES - 1) as f32;
            let part = [phase * width, 0.0, width, height];
            let rect = [at[0].trunc(), at[1].trunc(), width, height];
            let mut layer = Layer::new(rect, Paint::Image { asset, part });
            layer.filter.multiply = [1.0, 0.0, 0.0];
            Some(layer)
        };
        let first = (age + 1).saturating_sub(MOST);
        (first..=age).filter_map(drop).collect()
    }
}
