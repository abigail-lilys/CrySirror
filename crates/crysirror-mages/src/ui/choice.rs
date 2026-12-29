// SPDX-License-Identifier: MPL-2.0
//! The choices in the story.

use super::{Buttons, Fade, draw_text, width};
use crate::{
    draw::{Canvas, HEIGHT, Sprite, WIDTH, sprite},
    engine::Engine,
    geometry::{Rect, rect, vec2},
    mo6tw::{FONT_SIZE, sheet},
    text::{self, Glyph},
    vm::Location,
};

pub const HIGHLIGHT: Sprite = sprite(sheet::DATA, 65.0, 33.0, 94.0, 30.0);
const BACK: Sprite = sprite(sheet::DATA, 1.0, 535.0, 829.0, 69.0);
const LEFT: f32 = 228.0;
/// Top of the first choice by how many there are.
const TOPS: [f32; 5] = [277.0, 277.0, 196.0, 129.0, 95.0];
const STEP: f32 = 81.0;

/// Nine parts of 16 pixels around choices without backs.
const FRAME: Sprite = sprite(sheet::DATA, 0.0, 0.0, FRAME_PART, FRAME_PART);
const FRAME_PART: f32 = 16.0;
const PLAIN_GAP: f32 = 10.0;

#[derive(Default)]
pub struct Choice {
    pub fade: Fade,
    /// In one frame instead of a back for each.
    plain: bool,
    choices: Vec<Vec<Glyph>>,
    buttons: Buttons,
    pub chosen: Option<usize>,
}

impl Choice {
    pub fn start(&mut self, plain: bool) {
        *self = Self {
            plain,
            ..Default::default()
        };
    }

    pub fn add(&mut self, engine: &mut Engine, at: Location) {
        let words = engine.words_at(at);
        self.choices
            .push(text::plain_line(&words, vec2(0.0, 0.0), FONT_SIZE, 0));
    }

    pub fn show(&mut self) {
        let count = self.choices.len();
        let (mut top, step) = if self.plain {
            let step = FONT_SIZE + PLAIN_GAP;
            ((HEIGHT - count as f32 * step) / 2.0, step)
        } else {
            let top = TOPS[count.clamp(1, TOPS.len()) - 1];
            (top + (BACK.bounds.h - FONT_SIZE) / 2.0, STEP)
        };
        let mut areas = Vec::new();
        for choice in &mut self.choices {
            let width = width(choice);
            let left = (WIDTH - width) / 2.0;
            text::shift(choice, vec2(left, top));
            areas.push(if self.plain {
                rect(left, top, width, FONT_SIZE)
            } else {
                let back = top - (BACK.bounds.h - FONT_SIZE) / 2.0;
                rect(LEFT, back, BACK.bounds.w, BACK.bounds.h)
            });
            top += step;
        }
        self.buttons = Buttons::list(areas);
        self.fade.show();
    }

    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.fade.update();
        if focused && self.fade.open() && self.chosen.is_none() {
            self.chosen = self.buttons.update(&engine.input, vec2(0.0, 0.0));
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let tint = self.fade.tint();
        if self.plain {
            let around = self.buttons.areas.iter().copied().reduce(Rect::union);
            for (row, y, h) in frame_parts(around.map(|around| (around.y, around.h))) {
                for (column, x, w) in frame_parts(around.map(|around| (around.x, around.w))) {
                    let part = FRAME.step(column * FRAME_PART, row * FRAME_PART);
                    canvas.sprite_to(part, rect(x, y, w, h), tint);
                }
            }
        }
        for area in self.buttons.areas.iter().filter(|_| !self.plain) {
            canvas.sprite(BACK, area.position(), tint);
        }
        if let Some(focus) = self.buttons.focus.filter(|_| self.fade.open()) {
            let area = text::bounds(&self.choices[focus]);
            canvas.sprite_to(HIGHLIGHT, rect(area.x, area.y, area.w, 30.0), tint);
        }
        for choice in &self.choices {
            draw_text(canvas, choice, tint[3]);
        }
    }
}

/// The three parts of a frame along one axis: number, start and length.
fn frame_parts(inside: Option<(f32, f32)>) -> impl Iterator<Item = (f32, f32, f32)> {
    inside.into_iter().flat_map(|(start, length)| {
        [
            (0.0, start - FRAME_PART, FRAME_PART),
            (1.0, start, length),
            (2.0, start + length, FRAME_PART),
        ]
    })
}
