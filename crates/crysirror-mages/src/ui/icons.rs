// SPDX-License-Identifier: MPL-2.0
//! What shows by itself: new tips, the date, loading and saving.

use super::{Fade, draw_text, width};
use crate::{
    animation::Animation,
    draw::{Canvas, Sprite, sprite, white},
    engine::Engine,
    geometry::{Rect, Vec2, rect, vec2},
    mo6tw::sheet,
    text::{self, Glyph},
    vars::*,
};
use std::collections::VecDeque;

/// Text table of the notice and its entries.
const WORDS: usize = 2;
const ALERT: usize = 0;
const BEFORE: usize = 1;
const AFTER: usize = 2;
const ALERT_COLOR: usize = 71;
const NAME_COLOR: usize = 2;
const NOTICE_SIZE: f32 = 26.0;
const NOTICE_AT: Vec2 = vec2(425.0, 39.0);
/// From where a notice runs in.
const NOTICE_START: f32 = 1045.0;
const NOTICE_VIEW: Rect = rect(323.0, 23.0, 690.0, 60.0);

/// Tells of tips that the story has just opened, one after the other.
pub struct Notice {
    fade: Fade,
    waiting: VecDeque<usize>,
    alert: Vec<Glyph>,
    line: Vec<Glyph>,
    /// How long one line stays.
    timer: Animation,
    run: Animation,
}

impl Default for Notice {
    fn default() -> Self {
        Self {
            fade: Fade::new(0.5),
            waiting: VecDeque::new(),
            alert: Vec::new(),
            line: Vec::new(),
            timer: Animation::new(5.0, 5.0),
            run: Animation::new(1.0, 1.0),
        }
    }
}

impl Notice {
    pub fn add(&mut self, tip: usize) {
        self.waiting.push_back(tip);
    }

    pub fn update(&mut self, engine: &mut Engine) {
        self.fade.update();
        self.timer.update();
        self.run.update();
        if !self.waiting.is_empty() && self.fade.hidden() {
            let words = engine.words(WORDS, ALERT);
            self.alert = text::plain_line(&words, vec2(140.0, 39.0), NOTICE_SIZE, ALERT_COLOR);
            self.line.clear();
            self.timer.finish_out();
            self.fade.show();
        }
        if !self.fade.shown() || self.timer.playing {
            return;
        }
        let Some(tip) = self.waiting.pop_front() else {
            self.fade.hide();
            return;
        };
        let mut at = NOTICE_AT;
        self.line.clear();
        let name = engine.tips.get(tip).map(|tip| tip.name);
        let name = name.map(|name| engine.words_at(name)).unwrap_or_default();
        let parts = [
            (engine.words(WORDS, BEFORE), 0),
            (name, NAME_COLOR),
            (engine.words(WORDS, AFTER), 0),
        ];
        for (words, color) in parts {
            let part = text::plain_line(&words, at, NOTICE_SIZE, color);
            at.x += width(&part);
            self.line.extend(part);
        }
        self.timer.restart();
        self.run.restart();
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        if self.fade.hidden() {
            return;
        }
        let opacity = self.fade.opacity();
        draw_text(canvas, &self.alert, opacity);
        let by = (NOTICE_START - NOTICE_AT.x) * (1.0 - self.run.progress);
        let mut line = self.line.clone();
        text::shift(&mut line, vec2(by, 0.0));
        canvas.clipped(NOTICE_VIEW, |canvas| draw_text(canvas, &line, opacity));
    }
}

const fn data(x: f32, y: f32, w: f32, h: f32) -> Sprite {
    sprite(sheet::DATA, x, y, w, h)
}

const DATE_BACK: Sprite = data(1525.0, 1.0, 450.0, 28.0);
const SLASH: Sprite = data(1897.0, 33.0, 10.0, 28.0);
const DOT: Sprite = data(1758.0, 63.0, 8.0, 20.0);
const BRACKETS: [Sprite; 2] = [data(1766.0, 63.0, 8.0, 20.0), data(1776.0, 63.0, 8.0, 20.0)];

/// A digit of a row in which the 1 is narrower.
fn digit(row: Sprite, narrow: f32, digit: i32) -> Sprite {
    let wide = row.bounds.w;
    let before = match digit {
        0 => 0.0,
        1 => wide,
        _ => wide * (digit - 1) as f32 + narrow,
    };
    let mut sprite = row.step(before, 0.0);
    if digit == 1 {
        sprite.bounds.w = narrow;
    }
    sprite
}

fn year_digit(value: i32) -> Sprite {
    digit(data(1525.0, 63.0, 25.0, 20.0), 8.0, value)
}

fn day_digit(value: i32) -> Sprite {
    digit(data(1524.0, 33.0, 40.0, 28.0), 12.0, value)
}

/// From Sunday; the name of Friday is shorter.
fn weekday(day: i32) -> Sprite {
    let mut sprite = match day {
        0 | 1 => data(1785.0 + 73.0 * day as f32, 63.0, 73.0, 20.0),
        2..=5 => data(1525.0 + 73.0 * (day - 2) as f32, 85.0, 73.0, 20.0),
        _ => data(1525.0 + 73.0 * 3.0 + 56.0, 85.0, 73.0, 20.0),
    };
    if day == 5 {
        sprite.bounds.w = 56.0;
    }
    sprite
}

/// Days since a Sunday, modulo seven, of a date in the Gregorian calendar.
fn day_of_week(year: i32, month: i32, day: i32) -> i32 {
    const MONTHS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let year = if month < 3 { year - 1 } else { year };
    let shift = MONTHS[(month.clamp(1, 12) - 1) as usize];
    (year + year / 4 - year / 100 + year / 400 + shift + day).rem_euclid(7)
}

/// The date in the story.
pub struct Date {
    fade: Fade,
    /// Two digits of the year, the month and the day.
    date: [i32; 3],
}

impl Default for Date {
    fn default() -> Self {
        Self {
            fade: Fade::new(0.5),
            date: [0; 3],
        }
    }
}

impl Date {
    pub fn update(&mut self, engine: &mut Engine) {
        let date = engine.vars[LR_DATE];
        let wanted = engine.vars.flag(SF_DATEDISPLAY) && date > 0;
        if self.fade.follow(wanted) {
            self.date = [date / 10000 % 100, date / 100 % 100, date % 100];
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        if self.fade.hidden() {
            return;
        }
        let opacity = self.fade.opacity();
        let tint = white(opacity);
        canvas.sprite(DATE_BACK, vec2(1088.0 - 256.0 * opacity, 73.0), tint);
        let [year, month, day] = self.date;
        let mut right = 1167.0;
        let mut put = |sprite: Sprite, gap: f32, top: f32| {
            right -= sprite.bounds.w + gap;
            canvas.sprite(sprite, vec2(right, top), tint);
        };
        let week = weekday(day_of_week(2000 + year, month, day));
        // The first part stands at the start instead of before it.
        put(BRACKETS[1], -BRACKETS[1].bounds.w, 60.0);
        put(week, 1.0, 60.0);
        put(BRACKETS[0], 1.0, 60.0);
        for value in [year % 10, year / 10, 0, 2] {
            put(year_digit(value), 0.0, 60.0);
        }
        put(DOT, 0.0, 60.0);
        put(day_digit(day % 10), 1.0, 52.0);
        put(day_digit(day / 10), 0.0, 52.0);
        put(SLASH, 0.0, 52.0);
        put(day_digit(month % 10), 1.0, 52.0);
        if month >= 10 {
            put(day_digit(month / 10), 0.0, 52.0);
        }
    }
}

const LOADING: Sprite = data(555.0, 544.0, 206.0, 58.0);
const LOADING_SAVE: Sprite = data(388.0, 0.0, 277.0, 81.0);
const DISC: Sprite = data(172.0, 1.0, 60.0, 60.0);
const LOADING_TEXT: Sprite = data(173.0, 91.0, 214.0, 21.0);
const SAVING: Sprite = data(257.0, 121.0, 96.0, 22.0);
const SAVING_BACK: Sprite = data(1439.0, 1.0, 84.0, 84.0);
const SAVING_AT: Vec2 = vec2(1072.0, 36.0);

pub struct Icons {
    loading: Animation,
    /// A save instead of a file of the story.
    loads_save: bool,
    saving: Fade,
    saving_at: Vec2,
    /// Until the icon goes by itself.
    timer: Option<Animation>,
    spin: Animation,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            loading: Animation::new(0.66, 0.33),
            loads_save: false,
            saving: Fade::new(0.25),
            saving_at: SAVING_AT,
            timer: None,
            spin: Animation::endless(0.8),
        }
    }
}

impl Icons {
    pub fn show_save(&mut self, at: Option<Vec2>) {
        self.saving_at = at.unwrap_or(SAVING_AT);
        self.saving.show();
    }

    pub fn show_save_for(&mut self, seconds: f32) {
        self.show_save(None);
        let mut timer = Animation::new(seconds, seconds);
        timer.start();
        self.timer = Some(timer);
    }

    pub fn hide_save(&mut self) {
        self.timer = None;
        if self.saving.open() {
            self.saving.hide();
        }
    }

    pub fn update(&mut self, engine: &mut Engine) {
        self.spin.update();
        self.loading.update();
        self.saving.update();
        if let Some(timer) = &mut self.timer {
            timer.update();
            if timer.is_in() {
                self.hide_save();
            }
        }
        let save = engine.vars.flag(SF_LOADINGFROMSAVE);
        let wanted = save || engine.vars.flag(SF_LOADING);
        if self.loading.is_out() && wanted {
            self.loads_save = save;
            self.loading.start();
        } else if self.loading.is_in() && !wanted {
            self.loading.end();
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        if !self.loading.is_out() {
            let tint = white(self.loading.smooth());
            let frame = |count: usize| self.spin.frame(count) as f32;
            if self.loads_save {
                let frame = self.spin.frame(4);
                let by = [(frame / 2) as f32 * 279.0, (frame % 2) as f32 * 83.0];
                canvas.sprite(LOADING_SAVE.step(by[0], by[1]), vec2(1019.0, 598.0), tint);
            } else {
                let sprite = LOADING.step(0.0, 60.0 * frame(8));
                canvas.sprite(sprite, vec2(1074.0, 611.0), tint);
            }
            // The disc turns there and back over three pictures.
            let disc = [0.0, 1.0, 2.0, 1.0][self.spin.frame(4)];
            canvas.sprite(DISC.step(62.0 * disc, 0.0), vec2(986.0, 608.0), tint);
            let words = LOADING_TEXT.step(0.0, 23.0 * frame(5));
            canvas.sprite(words, vec2(1025.0, 628.0), tint);
        }
        if !self.saving.hidden() {
            let opacity = self.saving.opacity();
            let at = self.saving_at;
            canvas.sprite(SAVING_BACK, at + vec2(-7.0, -4.0), white(opacity * 0.5));
            let sprite = SAVING.step(0.0, 24.0 * self.spin.frame(4) as f32);
            canvas.sprite(sprite, at, white(opacity));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_have_their_weekday() {
        assert_eq!(day_of_week(2008, 8, 7), 4);
        assert_eq!(day_of_week(2024, 2, 29), 4);
        assert_eq!(day_of_week(2000, 1, 1), 6);
    }

    #[test]
    fn a_narrow_digit_moves_the_ones_after_it() {
        assert_eq!(digit(data(10.0, 0.0, 40.0, 1.0), 12.0, 2).bounds.x, 62.0);
    }
}
