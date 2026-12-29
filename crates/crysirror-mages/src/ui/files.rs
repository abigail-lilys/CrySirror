// SPDX-License-Identifier: MPL-2.0
//! Saves to store into and to load.

use super::{Buttons, Fade, draw_text};
use crate::{
    draw::{Canvas, SCREEN, Sprite, Texture, sprite, white},
    engine::Engine,
    geometry::{rect, vec2},
    input::pad,
    mo6tw::sheet,
    save::{Entry, SLOTS},
    text::{self, Glyph},
    vars::*,
};

const BACK: Sprite = sprite(sheet::SAVE, 0.0, 0.0, 1280.0, 720.0);
const HEADING: Sprite = sprite(sheet::SAVE, 1281.0, 111.0, 262.0, 42.0);
const HEADING_ROWS: f32 = 44.0;
const ENTRY: Sprite = sprite(sheet::SAVE, 1.0, 721.0, 508.0, 128.0);
/// To the entry sprites of the next purpose, and to the chosen ones.
const ENTRY_STEP: [f32; 2] = [510.0, 130.0];
const NO_PICTURE: Sprite = sprite(sheet::SAVE, 1281.0, 1.0, 178.0, 108.0);

const COLUMNS: usize = 2;
const PER_PAGE: usize = 8;

/// Text table and entries of the menu's words.
const WORDS: usize = 0;
const EMPTY: usize = 1;
const PLAY_TIME: usize = 2;
const DATE: usize = 3;
/// The table of chapter titles.
const TITLES: usize = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    #[default]
    QuickLoad,
    Save,
    Load,
}

impl Purpose {
    pub fn from_script(value: u8) -> Option<Self> {
        [Self::QuickLoad, Self::Save, Self::Load]
            .get(usize::from(value))
            .copied()
    }
}

#[derive(Default)]
struct Row {
    texts: Vec<Vec<Glyph>>,
    picture: Option<Texture>,
}

/// The 48 slots on six pages; the page keys and the wheel turn them.
#[derive(Default)]
pub struct Files {
    pub fade: Fade,
    pub purpose: Purpose,
    /// A slot was chosen that the script has not heard of yet.
    pub chosen: bool,
    /// The rows no longer show what is in the slots.
    pub stale: bool,
    page: usize,
    buttons: Buttons,
    rows: Vec<Row>,
    number: Vec<Glyph>,
}

/// What is in a slot for a purpose.
pub fn entry(engine: &Engine, purpose: Purpose, slot: usize) -> Option<&Entry> {
    match purpose {
        Purpose::QuickLoad => engine.save.quick.get(slot)?.as_ref(),
        _ => engine.save.full.get(slot)?.as_ref(),
    }
}

impl Files {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        if self.fade.follow(engine.vars[SW_FILEALPHA] >= 256) {
            let areas = (0..PER_PAGE).map(|index| {
                let (row, column) = (index / COLUMNS, index % COLUMNS);
                let (x, y) = (153.0 + 512.0 * column as f32, 102.0 + 141.0 * row as f32);
                rect(x, y, ENTRY.bounds.w, ENTRY.bounds.h)
            });
            self.buttons = Buttons::new(COLUMNS, areas);
            self.buttons.focus = Some(0);
            self.stale = true;
        }
        if focused && self.fade.shown() {
            let input = &engine.input;
            let pages = SLOTS / PER_PAGE;
            let turn = i32::from(input.repeated & pad::R1 != 0)
                - i32::from(input.repeated & pad::L1 != 0)
                + input.wheel;
            if turn != 0 {
                self.page = (self.page as i32 + turn).rem_euclid(pages as i32) as usize;
                self.stale = true;
            }
            if let Some(chosen) = self.buttons.update(input, vec2(0.0, 0.0)) {
                let slot = self.page * PER_PAGE + chosen;
                let used = entry(engine, self.purpose, slot).is_some();
                if used || self.purpose == Purpose::Save {
                    engine.vars[SW_SAVEFILENO] = slot as i32;
                    engine.vars[SW_SAVEFILESTATUS] = used.into();
                    self.chosen = true;
                }
            }
        }
        if std::mem::take(&mut self.stale) && !self.fade.hidden() {
            self.fill(engine);
        }
    }

    fn fill(&mut self, engine: &mut Engine) {
        let page = format!("{}/{}", self.page + 1, SLOTS / PER_PAGE);
        self.number = text::own_line(&page, vec2(1120.0, 40.0), 28.0, 0);
        self.rows.clear();
        for (index, area) in self.buttons.areas.iter().enumerate() {
            let corner = area.position();
            let mut row = Row::default();
            let entry = entry(engine, self.purpose, self.page * PER_PAGE + index).cloned();
            let mut put = |engine: &mut Engine, table, string, x, y, size| {
                let words = engine.words(table, string);
                let line = text::plain_line(&words, corner + vec2(x, y), size, 0);
                row.texts.push(line);
            };
            let Some(entry) = entry else {
                put(engine, WORDS, EMPTY, 228.0, 50.0, 24.0);
                self.rows.push(row);
                continue;
            };
            put(engine, TITLES, entry.title(), 228.0, 10.0, 20.0);
            put(engine, WORDS, PLAY_TIME, 238.0, 45.0, 16.0);
            put(engine, WORDS, DATE, 238.0, 75.0, 16.0);
            let time = entry.play_time();
            let [minutes, seconds] = [time / 60 % 60, time % 60];
            let time = format!("{:3}:{minutes:02}:{seconds:02}", time / 3600);
            let [year, month, day, hour, minute, second] = entry.date();
            let date = format!("{year}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02}");
            for (line, x, y) in [(time, 372.0, 61.0), (date, 283.0, 93.0)] {
                row.texts
                    .push(text::own_line(&line, corner + vec2(x, y), 16.0, 0));
            }
            row.picture = entry.picture.map(Texture::Screen);
            self.rows.push(row);
        }
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let (tint, opacity) = (self.fade.tint(), self.fade.opacity());
        if opacity == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        let heading = match self.purpose {
            Purpose::QuickLoad => 0.0,
            Purpose::Save => 1.0,
            Purpose::Load => 2.0,
        };
        let title = HEADING.step(0.0, HEADING_ROWS * heading);
        canvas.sprite(title, vec2(62.0, 33.0), tint);
        draw_text(canvas, &self.number, opacity);
        for (index, (row, area)) in self.rows.iter().zip(&self.buttons.areas).enumerate() {
            let [next, chosen] = ENTRY_STEP;
            let lit = self.buttons.focus == Some(index);
            let back = ENTRY.step(next * heading, if lit { chosen } else { 0.0 });
            canvas.sprite(back, area.position(), tint);
            for line in &row.texts {
                draw_text(canvas, line, opacity);
            }
            let at = area.position() + vec2(41.0, 5.0);
            match &row.picture {
                Some(picture) => {
                    let target = NO_PICTURE.bounds.at(at);
                    canvas.picture(picture.clone(), SCREEN, target, white(opacity));
                }
                None => canvas.sprite(NO_PICTURE, at, tint),
            }
        }
    }
}
