// SPDX-License-Identifier: MPL-2.0
//! The lines so far, with their voices.

use super::{Fade, Scroll, draw_highlight, draw_text};
use crate::{
    animation::FRAME,
    draw::{Canvas, Sprite, sprite},
    engine::Engine,
    files::Mount,
    geometry::{Rect, rect, vec2},
    input::pad,
    mo6tw::{BACKLOG_NAME_COLOR, COLORS, MODE_BACKLOG, sheet},
    sound::channel,
    text::Text,
    vars::*,
};
use std::collections::VecDeque;

const BACK: Sprite = sprite(sheet::BACKLOG, 0.0, 0.0, 1280.0, 720.0);
const VOICE: Sprite = sprite(sheet::BACKLOG, 1281.0, 1.0, 30.0, 30.0);
const THUMB: Sprite = sprite(sheet::BACKLOG, 1281.0, 32.0, 30.0, 30.0);
const BAR: Sprite = sprite(sheet::BACKLOG, 1500.0, 0.0, 8.0, 567.0);
const BAR_AT: crate::geometry::Vec2 = vec2(1165.0, 98.0);
const VIEW: Rect = rect(83.0, 83.0, 1117.0, 590.0);
/// Lines that are not completely in view can't be chosen.
const HOVER: Rect = rect(130.0, 83.0, 992.0, 590.0);
const TOP: f32 = 90.0;
const GAP: f32 = 22.0;
const PAGE: f32 = 520.0;
/// Pixels a second while a key is held.
const SPEED: f32 = 600.0;
const MOST: usize = 256;

struct Line {
    /// Set from its own top on.
    text: Text,
    top: f32,
    area: Rect,
    voice: Option<i32>,
    character: i32,
}

#[derive(Default)]
pub struct Backlog {
    pub fade: Fade,
    /// What the scripts want.
    pub wanted: bool,
    /// Whose voice was played last.
    pub speaker: i32,
    lines: VecDeque<Line>,
    scroll: Scroll,
    focus: Option<usize>,
}

impl Backlog {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.focus = None;
    }

    pub fn add(&mut self, mut text: Text, voice: Option<i32>, character: i32) {
        if text.is_empty() {
            return;
        }
        for glyph in &mut text.name {
            glyph.colors = COLORS[BACKLOG_NAME_COLOR];
        }
        if self.lines.len() == MOST {
            self.lines.pop_front();
        }
        self.lines.push_back(Line {
            area: text.bounds(),
            text,
            top: 0.0,
            voice,
            character,
        });
    }

    /// Places all lines, and shows the newest.
    fn open(&mut self) {
        let mut top = TOP;
        for line in &mut self.lines {
            line.top = top;
            top += line.area.h + GAP;
        }
        self.scroll.most = (top - VIEW.bottom()).max(0.0);
        self.scroll.at = self.scroll.most;
        self.focus = self.lines.len().checked_sub(1);
    }

    fn area(&self, index: usize) -> Rect {
        let line = &self.lines[index];
        rect(HOVER.x, line.top - self.scroll.at, HOVER.w, line.area.h)
    }

    fn in_view(&self, index: usize) -> bool {
        let area = self.area(index);
        // Rounding must not lock the last line.
        area.y >= HOVER.y - 0.5 && area.bottom() <= HOVER.bottom() + 0.5
    }

    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        if self.fade.follow(self.wanted) {
            self.open();
        }
        engine
            .vars
            .set_flag(SF_BACKLOG_NOLOG, self.lines.is_empty());
        if !focused || !self.fade.shown() || self.lines.is_empty() {
            return;
        }
        let input = &engine.input;
        let bar = BAR.bounds.at(BAR_AT);
        let held = self.scroll.update(input, VIEW, bar, 60.0);

        let page = i32::from(input.repeated & pad::RIGHT != 0)
            - i32::from(input.repeated & pad::LEFT != 0);
        self.scroll.by(page as f32 * PAGE);
        let step = i32::from(input.down & pad::DOWN != 0) - i32::from(input.down & pad::UP != 0);
        let next = self
            .focus
            .and_then(|focus| focus.checked_add_signed(step as isize))
            .filter(|next| *next < self.lines.len());
        match next {
            Some(next) if step != 0 && self.in_view(next) => {
                if input.repeated & (pad::UP | pad::DOWN) != 0 {
                    self.focus = Some(next);
                }
            }
            _ => self.scroll.by(step as f32 * SPEED * FRAME),
        }
        let hovered = (0..self.lines.len())
            .find(|index| self.in_view(*index) && self.area(*index).contains(input.pointer));
        if (input.pointer_moved || input.wheel != 0) && !held && hovered.is_some() {
            self.focus = hovered;
        }
        // Follows what scrolled out of view.
        if let Some(focus) = self.focus.filter(|focus| !self.in_view(*focus)) {
            let mut seen = (0..self.lines.len()).filter(|index| self.in_view(*index));
            let nearest = if self.area(focus).y < HOVER.y {
                seen.next()
            } else {
                seen.next_back()
            };
            self.focus = nearest.or(self.focus);
        }
        let chosen = if input.clicked() {
            hovered.filter(|_| !held)
        } else {
            self.focus.filter(|_| input.pressed & pad::A != 0)
        };
        let Some(line) = chosen.map(|chosen| &self.lines[chosen]) else {
            return;
        };
        if let Some(voice) = line.voice {
            self.speaker = line.character;
            if engine.has(Mount::Voice, voice) {
                engine
                    .sounds
                    .play(channel::BACKLOG, Mount::Voice, voice, false);
            }
        }
    }

    pub fn draw(&self, engine: &Engine, canvas: &mut Canvas) {
        let (tint, opacity) = (self.fade.tint(), self.fade.opacity());
        if opacity == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        canvas.clipped(VIEW, |canvas| {
            if let Some(focus) = self.focus {
                let line = &self.lines[focus];
                let at = vec2(line.area.x, self.area(focus).bottom() - 30.0);
                draw_highlight(canvas, at, engine.modes[MODE_BACKLOG].line_width, opacity);
            }
            for (index, line) in self.lines.iter().enumerate() {
                let area = self.area(index);
                if area.intersection(VIEW).is_none() {
                    continue;
                }
                if line.voice.is_some() {
                    let at = vec2(line.area.x - VOICE.bounds.w, area.y);
                    canvas.sprite(VOICE, at, tint);
                }
                let by = vec2(0.0, area.y - line.area.y);
                let mut name = line.text.name.clone();
                crate::text::shift(&mut name, by);
                draw_text(canvas, &name, opacity);
                line.text.draw(canvas, by, opacity, true);
            }
        });
        self.scroll.draw(canvas, BAR, THUMB, BAR_AT, tint);
    }
}
