// SPDX-License-Identifier: MPL-2.0
//! Characters: a sheet of tiles, and a `LAY` file that says how to lay them for each
//! face, eye and mouth.
//!
//! `LAY` is big-endian: the number of states, a word, `{id, first tile, tiles}` for
//! each, and then tiles of four floats: the place on the screen from the character's
//! position, and the place on the sheet in parts of 2048×1024.

use super::{OFFSET_STRIDE, STRIDE};
use crate::{
    bytes::{f32_be, u32_be},
    draw::{Canvas, Draw, Paint, Texture, with_opacity},
    geometry::{Affine, Rect, rect, vec2},
    vars::{Vars, *},
};
use anyhow::{Context, Result, ensure};
use crysirror_image::ImageSurface;
use std::collections::BTreeMap;

const TILE: usize = 30;
const SHEET: [f32; 2] = [2048.0, 1024.0];

struct Tile {
    at: [i32; 2],
    source: [usize; 2],
}

struct State {
    tiles: Vec<Tile>,
    /// Around its tiles.
    bounds: [i32; 4],
}

pub struct Layout(BTreeMap<u32, State>);

impl Layout {
    pub fn read(data: &[u8]) -> Result<Self> {
        let count = u32_be(data, 0)? as usize;
        ensure!(count <= data.len() / 12, "LAY states");
        let tiles = 8 + 12 * count;
        let mut states = BTreeMap::new();
        for index in 0..count {
            let at = 8 + 12 * index;
            let word = |word: usize| u32_be(data, at + 4 * word);
            let (id, first, length) = (word(0)?, word(1)? as usize, word(2)? as usize);
            ensure!(length <= data.len() / 16, "LAY tiles of state {id:#x}");
            let mut state = State {
                tiles: Vec::with_capacity(length),
                bounds: [i32::MAX, i32::MAX, i32::MIN, i32::MIN],
            };
            for tile in first..first + length {
                let part = |part: usize| f32_be(data, tiles + 16 * tile + 4 * part);
                let at = [part(0)?.round() as i32, part(1)?.round() as i32];
                let source = [part(2)? * SHEET[0], part(3)? * SHEET[1]];
                for axis in 0..2 {
                    state.bounds[axis] = state.bounds[axis].min(at[axis]);
                    let end = at[axis].saturating_add(TILE as i32);
                    state.bounds[axis + 2] = state.bounds[axis + 2].max(end);
                }
                state.tiles.push(Tile {
                    at,
                    source: source.map(|value| value.round() as usize),
                });
            }
            if !state.tiles.is_empty() {
                states.insert(id, state);
            }
        }
        Ok(Self(states))
    }

    pub fn states(&self) -> impl Iterator<Item = u32> {
        self.0.keys().copied()
    }

    fn bounds(&self, state: u32) -> Option<Rect> {
        let [x0, y0, x1, y1] = self.0.get(&state)?.bounds.map(|edge| edge as f32);
        Some(rect(x0, y0, x1 - x0, y1 - y0))
    }

    /// Lays out the tiles of a state.
    pub fn compose(&self, sheet: &ImageSurface, state: u32) -> Result<ImageSurface> {
        let state = self.0.get(&state).context("character state")?;
        let [x0, y0, x1, y1] = state.bounds;
        let [width, height] = [x1 - x0, y1 - y0].map(|size| size as usize);
        ensure!(width <= 8192 && height <= 8192, "character size");
        let mut rgba = vec![0; 4 * width * height];
        let sheet_width = sheet.width as usize;
        for tile in &state.tiles {
            let [sx, sy] = tile.source;
            let [x, y] = [tile.at[0] - x0, tile.at[1] - y0].map(|at| at as usize);
            let columns = TILE.min(sheet_width.saturating_sub(sx));
            for row in 0..TILE.min((sheet.height as usize).saturating_sub(sy)) {
                let from = 4 * ((sy + row) * sheet_width + sx);
                let to = 4 * ((y + row) * width + x);
                rgba[to..to + 4 * columns].copy_from_slice(&sheet.rgba[from..from + 4 * columns]);
            }
        }
        Ok(ImageSurface {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}

pub struct Character {
    pub file: u32,
    pub layout: Layout,
}

/// Mouth shapes and how many frames each stays while someone speaks.
const SPEECH: [(i32, u32); 20] = [
    (1, 10),
    (2, 5),
    (1, 10),
    (2, 4),
    (1, 7),
    (2, 6),
    (1, 9),
    (2, 8),
    (1, 15),
    (0, 2),
    (1, 9),
    (2, 3),
    (1, 7),
    (0, 2),
    (1, 10),
    (2, 5),
    (1, 7),
    (2, 5),
    (1, 7),
    (2, 3),
];

/// Blinking eyes and speaking mouths.
#[derive(Default)]
pub struct Mouths {
    /// Eye shape and frames left of it, by character.
    eyes: [(i32, u32); super::CHARACTERS],
    speech: (usize, u32),
    /// Whether text appears without anyone waiting for it.
    pub skipping: bool,
    /// By message page: whether it has a voice, and how loud that is now (0 to 3)
    /// while it plays.
    pub voices: [(bool, Option<u8>); 3],
}

impl Mouths {
    pub fn update(&mut self, mut random: impl FnMut(i32) -> i32) {
        for (shape, left) in &mut self.eyes {
            if *left > 0 {
                *left -= 1;
                continue;
            }
            *left = 4;
            *shape += 1;
            if *shape == 3 {
                *shape = 0;
                // One blink in twenty is followed by another at once.
                if random(100) < 95 {
                    *left = (random(230) + 200) as u32;
                }
            }
        }
        let (index, left) = &mut self.speech;
        if *left > 0 {
            *left -= 1;
        } else {
            *index = (*index + 1) % SPEECH.len();
            *left = SPEECH[*index].1;
        }
    }

    fn mouth(&self, vars: &Vars, id: usize) -> i32 {
        if self.skipping {
            return 0;
        }
        let speaker = (0..self.voices.len()).find(|page| {
            vars.flag(SF_CHAANIME + page) && vars[SW_ANIME0CHANO + page] & 1 << id != 0
        });
        match speaker.map(|page| self.voices[page]) {
            Some((true, Some(1..))) => SPEECH[self.speech.0].0,
            Some((false, Some(level))) => level.into(),
            _ => 0,
        }
    }
}

impl Character {
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas,
        vars: &Vars,
        id: usize,
        layer: i32,
        mouths: &Mouths,
    ) {
        let word = |index: usize| vars[index + STRIDE * id];
        if !vars.flag(SF_CHA1DISP + id)
            || word(SW_CHA1NO) == 0xFF_FFFF
            || layer != word(SW_CHA1PRI) && layer != word(SW_CHA1PRI2)
        {
            return;
        }
        let sum = |index: usize, offset: usize| {
            word(index).wrapping_add(vars[offset + OFFSET_STRIDE * id])
        };
        let mut opacity = sum(SW_CHA1ALPHA, SW_CHA1ALPHA_OFS) as f32 / 256.0;
        if word(SW_CHA1FADETYPE) == 1 {
            opacity *= word(SW_CHA1FADECT) as f32 / 256.0;
        }
        let color = with_opacity(
            vars.color(SW_CHA1FILTER + STRIDE * id),
            opacity.clamp(0.0, 1.0),
        );
        let at = vec2(
            sum(SW_CHA1POSX, SW_CHA1POSX_OFS) as f32,
            sum(SW_CHA1POSY, SW_CHA1POSY_OFS) as f32,
        );
        let scale = vec2(
            sum(SW_CHA1SIZEX, SW_CHA1SIZEX_OFS) as f32,
            sum(SW_CHA1SIZEY, SW_CHA1SIZEY_OFS) as f32,
        ) * 0.001;
        let turn = Affine::rotate(
            sum(SW_CHA1ROTX, SW_CHA1ROTX_OFS),
            sum(SW_CHA1ROTY, SW_CHA1ROTY_OFS),
            sum(SW_CHA1ROTZ, SW_CHA1ROTZ_OFS),
        );
        let transform = Affine::translate(at)
            .after(turn)
            .after(Affine::scale(scale.x, scale.y));

        let face = word(SW_CHA1FACE) as u32 & 0xFFFF;
        let eye = match word(SW_CHA1ANIME_EYE) {
            0xFF => mouths.eyes[id].0,
            eye => eye,
        };
        let mouth = match word(SW_CHA1ANIME_MOUTH) {
            0xFF => mouths.mouth(vars, id),
            mouth => mouth,
        };
        let states = [
            1,
            0x2000_0000 | face,
            0x4000_0000 | face << 8 | mouth as u32,
            0x6000_0000 | face << 8 | eye.wrapping_mul(3).wrapping_add(mouth) as u32,
            0x3000_0000 | face << 8,
        ];
        for state in states {
            let Some(target) = self.layout.bounds(state) else {
                continue;
            };
            let texture = Texture::Character {
                file: self.file,
                state,
            };
            canvas.push(Draw {
                paint: Paint::Picture(texture, rect(0.0, 0.0, target.w, target.h)),
                target,
                transform,
                color,
                clip: None,
                mask: None,
            });
        }
    }
}
