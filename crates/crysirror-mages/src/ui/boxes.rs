// SPDX-License-Identifier: MPL-2.0
//! System messages with their answers.

use super::{Buttons, Fade, choice::HIGHLIGHT, draw_text};
use crate::{
    draw::{Canvas, Sprite, sprite, white},
    engine::Engine,
    geometry::{Vec2, rect, vec2},
    mo6tw::{MODE_SYSTEM, sheet},
    text::{Kind, Text},
    vars::*,
    vm::Location,
};
use anyhow::Result;

const LEFT: Sprite = sprite(sheet::DATA, 1.0, 606.0, 181.0, 212.0);
const MIDDLE: Sprite = sprite(sheet::DATA, 182.0, 606.0, 140.0, 212.0);
const TOP: f32 = 204.0;
const MIDDLE_START: f32 = 783.0;
/// The box's parts take this from the width of the text.
const SIDES: f32 = 154.0;
/// End of the right part on the sheet, and what it is wider than the rest.
const RIGHT_END: f32 = 370.0;
const RIGHT_EXTRA: f32 = 48.0;

const NARROWEST: f32 = 768.0;
const TEXT_TOP: f32 = 236.0;
const CENTER: f32 = 640.0;
const ANSWERS_TOP: f32 = 365.0;
const ANSWERS_CENTER: f32 = 680.0;
const ANSWERS_GAP: f32 = 40.0;

pub struct MessageBox {
    pub fade: Fade,
    lines: Vec<Text>,
    answers: Vec<Text>,
    buttons: Buttons,
    pub answered: bool,
}

impl Default for MessageBox {
    fn default() -> Self {
        Self {
            fade: Fade::new(0.256),
            lines: Vec::new(),
            answers: Vec::new(),
            buttons: Buttons::default(),
            answered: false,
        }
    }
}

impl MessageBox {
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn has_answers(&self) -> bool {
        !self.answers.is_empty()
    }

    fn set(engine: &Engine, at: Location) -> Result<Text> {
        let mut text = Text::default();
        let setting = engine.setting(Kind::Plain, MODE_SYSTEM);
        setting.set(&engine.tokens(at)?, &mut text)?;
        Ok(text)
    }

    pub fn add_line(&mut self, text: Text) {
        self.lines.push(text);
    }

    pub fn add_answer(&mut self, text: Text) {
        if !text.is_empty() {
            self.answers.push(text);
        }
    }

    /// The text of a line or an answer.
    pub fn text(engine: &mut Engine, at: Location) -> Text {
        Self::set(engine, at).unwrap_or_else(|error| {
            engine.note(format!("system message: {error:#}"));
            Text::default()
        })
    }

    fn width(&self) -> f32 {
        let lines = self.lines.iter().map(|line| line.bounds().w);
        lines.fold(NARROWEST, f32::max)
    }

    /// Puts everything in its place and starts to show it.
    pub fn show(&mut self, line_height: f32) {
        let left = CENTER - self.width() / 2.0;
        for (row, line) in self.lines.iter_mut().enumerate() {
            let at = vec2(left, TEXT_TOP + row as f32 * line_height);
            line.shift(at - line.bounds().position());
        }
        let widths = self.answers.iter().map(|answer| answer.bounds().w);
        let all: f32 = widths.map(|width| width + ANSWERS_GAP).sum();
        let mut at = vec2(
            self.width().max(all) / 2.0 - all + ANSWERS_CENTER,
            ANSWERS_TOP,
        );
        let mut areas = Vec::new();
        for answer in &mut self.answers {
            answer.shift(at - answer.bounds().position());
            areas.push(answer.bounds());
            at.x += answer.bounds().w + ANSWERS_GAP;
        }
        self.buttons = Buttons {
            wrap: true,
            ..Buttons::new(areas.len().max(2), areas)
        };
        self.fade.show();
    }

    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.fade.update();
        if !focused || !self.fade.shown() {
            return;
        }
        if let Some(answer) = self.buttons.update(&engine.input, vec2(0.0, 0.0)) {
            engine.vars[SW_SYSSEL] = answer as i32;
            self.answered = true;
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let opacity = self.fade.opacity();
        let tint = white(opacity);
        let width = self.width();
        canvas.sprite(LEFT, vec2(602.0 - width / 2.0, TOP), tint);
        let mut rest = width - SIDES;
        let mut at = vec2(MIDDLE_START - width / 2.0, TOP);
        while rest >= MIDDLE.bounds.w {
            canvas.sprite(MIDDLE, at, tint);
            at.x += MIDDLE.bounds.w;
            rest -= MIDDLE.bounds.w;
        }
        let end = rest + RIGHT_EXTRA;
        let right = sprite(sheet::DATA, RIGHT_END - end, 606.0, end - 1.0, 212.0);
        canvas.sprite(right, at, tint);
        for line in &self.lines {
            line.draw(canvas, Vec2::default(), opacity, true);
        }
        if let Some(area) = self.buttons.focused() {
            canvas.sprite_to(HIGHLIGHT, rect(area.x, area.y, area.w, 30.0), tint);
        }
        for answer in &self.answers {
            draw_text(canvas, &answer.glyphs, opacity);
        }
    }
}
