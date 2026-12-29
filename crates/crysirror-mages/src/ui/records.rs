// SPDX-License-Identifier: MPL-2.0
//! What the player has seen: totals, chapters and endings.

use super::{Buttons, Fade, HIGHLIGHT, Scroll, width};
use crate::{
    animation::Animation,
    draw::{Canvas, Color, Sprite, sprite},
    engine::Engine,
    geometry::{Rect, Vec2, rect, vec2},
    input::pad,
    mo6tw::sheet,
    save::Progress,
    text::{self, Glyph},
    vars::*,
};

const fn on_sheet(x: f32, y: f32, w: f32, h: f32) -> Sprite {
    sprite(sheet::RECORDS, x, y, w, h)
}

const BACK: Sprite = on_sheet(0.0, 0.0, 1280.0, 720.0);
/// Headings of the pages.
const HEADINGS: [Sprite; PAGES] = [
    on_sheet(1291.0, 659.0, 410.0, 62.0),
    on_sheet(1291.0, 595.0, 410.0, 62.0),
    on_sheet(1291.0, 723.0, 410.0, 62.0),
];
const HEADING_AT: Vec2 = vec2(790.0, 32.0);
/// Endings, chapters, lines read, pictures, play time and the back of the numbers.
const LABEL: Sprite = on_sheet(105.0, 725.0, 576.0, 48.0);
const LABEL_STEP: f32 = 49.0;
const LABELS: [Vec2; 5] = [
    vec2(64.0, 116.0),
    vec2(128.0, 228.0),
    vec2(96.0, 340.0),
    vec2(128.0, 452.0),
    vec2(64.0, 564.0),
];
/// End of the numbers behind a label's left side, and how far below it.
const NUMBER: Vec2 = vec2(560.0, 56.0);
const WINDOW: Sprite = on_sheet(1291.0, 1.0, 638.0, 554.0);
const WINDOW_WIDE: [Sprite; 2] = [
    on_sheet(1291.0, 1.0, 538.0, 554.0),
    on_sheet(1629.0, 1.0, 300.0, 554.0),
];
const WINDOW_AT: Vec2 = vec2(85.0, 115.0);
const BAR: Sprite = on_sheet(1939.0, 17.0, 8.0, 514.0);
const THUMB: Sprite = on_sheet(65.0, 725.0, 38.0, 46.0);
const BAR_AT: Vec2 = vec2(870.0, 130.0);
const ARROWS: [(Sprite, Vec2); 2] = [
    (on_sheet(1.0, 725.0, 30.0, 46.0), vec2(58.0, 337.0)),
    (on_sheet(33.0, 725.0, 30.0, 46.0), vec2(1190.0, 337.0)),
];

/// Text tables: words of the menu, endings and chapters.
const WORDS: usize = 0;
const ENDING_NAMES: usize = 3;
const CHAPTER_NAMES: usize = 4;
const SECONDS: usize = 9;
const MINUTES: usize = 8;
const HOURS: usize = 10;
const SEPARATOR: usize = 13;
const LOCKED: usize = 15;

const ENDINGS: usize = 14;
const CHAPTERS: usize = 158;
const PAGES: usize = 3;
const CHAPTERS_PAGE: usize = 1;
const LINE: f32 = 36.0;
const VIEW: Rect = rect(90.0, 120.0, 795.0, 538.0);
/// How far the pages are apart while they change.
const SLIDE: f32 = 750.0;
const SIZE: f32 = 32.0;

pub struct Records {
    pub fade: Fade,
    page: usize,
    /// The page that goes out, and its direction.
    leaving: (usize, f32),
    slide: Animation,
    blink: Animation,
    texts: [Vec<Vec<Glyph>>; PAGES],
    chapters: Buttons,
    scroll: Scroll,
}

impl Default for Records {
    fn default() -> Self {
        let mut slide = Animation::new(0.4, 0.4);
        slide.finish_in();
        let areas = (0..CHAPTERS).map(|row| rect(108.0, 140.0 + LINE * row as f32, 740.0, 30.0));
        Self {
            fade: Fade::default(),
            page: 0,
            leaving: (0, 0.0),
            slide,
            blink: Animation::swinging(0.3),
            texts: Default::default(),
            chapters: Buttons {
                view: Some(VIEW),
                ..Buttons::list(areas)
            },
            scroll: Scroll {
                most: 140.0 + LINE * CHAPTERS as f32 - VIEW.bottom(),
                ..Default::default()
            },
        }
    }
}

impl Records {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.slide.update();
        self.blink.update();
        if self.fade.follow(engine.vars[SW_PLAYDATA_ALPHA] >= 256) {
            self.fill(engine);
        }
        if !focused || !self.fade.shown() {
            return;
        }
        let input = &engine.input;
        let mut turn =
            i32::from(input.pressed & pad::RIGHT != 0) - i32::from(input.pressed & pad::LEFT != 0);
        if input.clicked() {
            for ((arrow, at), direction) in ARROWS.iter().zip([-1, 1]) {
                if arrow.bounds.at(*at).contains(input.pointer) {
                    turn = direction;
                }
            }
        }
        if turn != 0 {
            self.slide.restart();
            self.leaving = (self.page, turn as f32);
            self.page = (self.page as i32 + turn).rem_euclid(PAGES as i32) as usize;
        }
        if self.page == CHAPTERS_PAGE && !self.slide.playing {
            let bar = BAR.bounds.at(BAR_AT);
            self.scroll.update(input, VIEW, bar, LINE);
            self.chapters.update(input, vec2(0.0, -self.scroll.at));
            let moved = input.repeated & (pad::UP | pad::DOWN) != 0;
            if let Some(area) = self.chapters.focused().filter(|_| moved) {
                self.scroll.reveal(area, VIEW);
            }
        }
    }

    fn fill(&mut self, engine: &mut Engine) {
        let count = |engine: &Engine, first: usize, all: usize| Progress {
            seen: (0..all)
                .filter(|index| engine.vars.flag(first + index))
                .count(),
            all,
        };
        let separator = engine.words(WORDS, SEPARATOR);
        let of = |Progress { seen, all }: Progress| {
            let mut line = text::own_line(&seen.to_string(), vec2(0.0, 0.0), SIZE, 0);
            let behind = vec2(width(&line), 0.0);
            line.extend(text::plain_line(&separator, behind, SIZE, 0));
            let behind = vec2(width(&line), 0.0);
            line.extend(text::own_line(&all.to_string(), behind, SIZE, 0));
            line
        };
        let lines = engine.save.lines();
        let part = lines.seen as f32 / lines.all.max(1) as f32 * 100.0;
        let numbers = [
            of(count(engine, SF_CLR_END1, ENDINGS)),
            of(count(engine, SF_SCN_CLR1, CHAPTERS)),
            text::own_line(&format!("{part:.2}%"), vec2(0.0, 0.0), SIZE, 0),
            of(engine.save.pictures()),
            play_time(engine),
        ];
        self.texts[0] = (numbers.into_iter().zip(LABELS))
            .map(|(mut line, label)| {
                let left = label + NUMBER - vec2(width(&line), 0.0);
                text::shift(&mut line, left);
                line
            })
            .collect();
        let locked = engine.words(WORDS, LOCKED);
        for (page, table, first, all, top, size) in [
            (1, CHAPTER_NAMES, SF_SCN_CLR1, CHAPTERS, 140.0, 24.0),
            (2, ENDING_NAMES, SF_CLR_END1, ENDINGS, 142.0, 28.0),
        ] {
            let mut rows = Vec::new();
            for row in 0..all {
                let y = top + LINE * row as f32;
                let mut line = text::own_line(&format!("{:2}", row + 1), vec2(108.0, y), size, 0);
                let words = if engine.vars.flag(first + row) {
                    engine.words(table, row)
                } else {
                    locked.clone()
                };
                line.extend(text::plain_line(&words, vec2(156.0, y), size, 0));
                rows.push(line);
            }
            self.texts[page] = rows;
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        if self.fade.opacity() == 0.0 {
            return;
        }
        let tint = self.fade.tint();
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        let (leaving, direction) = self.leaving;
        if self.slide.playing {
            let by = SLIDE * direction * self.slide.progress;
            self.draw_page(canvas, leaving, by, tint);
            self.draw_page(canvas, self.page, by - SLIDE * direction, tint);
        } else {
            self.draw_page(canvas, self.page, 0.0, tint);
        }
        if self.blink.progress >= 0.5 {
            for (arrow, at) in ARROWS {
                canvas.sprite(arrow, at, tint);
            }
        }
    }

    fn draw_page(&self, canvas: &mut Canvas, page: usize, by: f32, tint: Color) {
        let by = vec2(by, 0.0);
        canvas.sprite(HEADINGS[page], HEADING_AT + by, tint);
        if page == 0 {
            for (row, at) in LABELS.iter().enumerate() {
                let label = LABEL.step(0.0, LABEL_STEP * row as f32);
                canvas.sprite(label, *at + by, tint);
                let back = LABEL.step(0.0, LABEL_STEP * LABELS.len() as f32);
                canvas.sprite(back, *at + vec2(0.0, 48.0) + by, tint);
            }
        } else if page == CHAPTERS_PAGE {
            let [left, right] = WINDOW_WIDE;
            canvas.sprite(left, WINDOW_AT + by, tint);
            let beside = vec2(left.bounds.w, 0.0);
            canvas.sprite(right, WINDOW_AT + beside + by, tint);
            self.scroll.draw(canvas, BAR, THUMB, BAR_AT + by, tint);
        } else {
            canvas.sprite(WINDOW, WINDOW_AT + by, tint);
        }
        let draw = |canvas: &mut Canvas, by: Vec2| {
            for line in &self.texts[page] {
                text::draw(canvas, line, by, tint[3], false);
            }
        };
        if page != CHAPTERS_PAGE {
            draw(canvas, by);
            return;
        }
        let by = by - vec2(0.0, self.scroll.at);
        canvas.clipped(VIEW, |canvas| {
            if let Some(area) = self.chapters.focused() {
                canvas.sprite_to(HIGHLIGHT, area.moved(by), tint);
            }
            draw(canvas, by);
        });
    }
}

/// Hours only from the first one on.
fn play_time(engine: &mut Engine) -> Vec<Glyph> {
    let time = engine.vars[SW_TOTALPLAYTIME];
    let [hours, minutes, seconds] = [time / 3600, time / 60 % 60, time % 60];
    let mut line = Vec::new();
    for (value, words) in [(hours, HOURS), (minutes, MINUTES), (seconds, SECONDS)] {
        if words == HOURS && value == 0 {
            continue;
        }
        let words = engine.words(WORDS, words);
        let behind = vec2(width(&line), 0.0);
        line.extend(text::own_line(&format!("{value:2}"), behind, SIZE, 0));
        let behind = vec2(width(&line), 0.0);
        line.extend(text::plain_line(&words, behind, SIZE, 0));
    }
    line
}
