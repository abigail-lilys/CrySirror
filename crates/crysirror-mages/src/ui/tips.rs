// SPDX-License-Identifier: MPL-2.0
//! The encyclopedia.

use super::{Buttons, Fade, draw_highlight, draw_text, width};
use crate::{
    draw::{Canvas, Sprite, sprite},
    engine::Engine,
    geometry::{Rect, Vec2, rect, vec2},
    input::pad,
    mo6tw::{MODE_TIPS, sheet},
    text::{self, Glyph, Kind, Text, Token},
    vars::*,
    vm::Location,
};
use std::collections::BTreeMap;

const BACK: Sprite = sprite(sheet::TIPS, 0.0, 0.0, 1280.0, 720.0);
const NO_PICTURE: Sprite = sprite(sheet::TIPS, 1300.0, 0.0, 256.0, 192.0);
const PICTURE: Sprite = sprite(sheet::TIP_PICTURES, 0.0, 0.0, 256.0, 192.0);
const PICTURES_PER_ROW: u16 = 8;
const PICTURE_AT: Vec2 = vec2(413.0, 45.0);

/// Text table and entries of the menu's words.
const WORDS: usize = 2;
const SORT: usize = 5;
const LOCKED: usize = 7;
const NUMBER: usize = 8;
const SEPARATOR: usize = 9;
const UNREAD_COLOR: usize = 70;

const LEFT: f32 = 69.0;
const TOP: f32 = 87.0;
const STEP: f32 = 20.0;
const SMALL: f32 = 20.0;
const LARGE: f32 = 32.0;
const CATEGORIES_PER_PAGE: usize = 5;

/// Categories side by side, one page after the other.
#[derive(Default)]
struct Page {
    categories: Vec<Vec<Glyph>>,
    tips: Vec<usize>,
    buttons: Buttons,
}

/// The words of a tip in the list.
#[derive(Default)]
struct Words {
    number: Vec<Glyph>,
    name: Vec<Glyph>,
    new: Option<Vec<Glyph>>,
}

/// The tip on the right.
struct Shown {
    tip: usize,
    page: usize,
    lines: Vec<Vec<Glyph>>,
    picture: Sprite,
    text: Text,
    page_number: Vec<Glyph>,
}

#[derive(Default)]
pub struct TipsMenu {
    pub fade: Fade,
    /// The list no longer shows what the player has.
    pub stale: bool,
    pages: Vec<Page>,
    page: usize,
    words: BTreeMap<usize, Words>,
    shown: Option<Shown>,
}

impl TipsMenu {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        if self.fade.follow(engine.vars[SW_TIPSALPHA] >= 256) {
            self.stale = true;
            self.shown = None;
        }
        if std::mem::take(&mut self.stale) {
            self.fill(engine);
        }
        if !focused || !self.fade.shown() || self.pages.is_empty() {
            return;
        }
        let input = &engine.input;
        let turn = i32::from(input.repeated & pad::RIGHT != 0)
            - i32::from(input.repeated & pad::LEFT != 0)
            + input.wheel;
        if turn != 0 {
            let pages = self.pages.len() as i32;
            self.page = (self.page as i32 + turn).rem_euclid(pages) as usize;
        }
        let page = &mut self.pages[self.page];
        let chosen = page.buttons.update(input, vec2(0.0, 0.0));
        let next = input.pressed & pad::X != 0;
        if let Some(tip) = chosen.map(|chosen| page.tips[chosen]) {
            if engine.save.tip(tip).unlocked {
                self.show(engine, tip);
            }
        } else if next && let Some(shown) = &mut self.shown {
            let pages = &engine.tips[shown.tip].pages;
            if pages.len() > 1 {
                shown.page = (shown.page + 1) % pages.len();
                let at = pages[shown.page];
                shown.set(engine, at);
            }
        }
    }

    fn fill(&mut self, engine: &mut Engine) {
        let order: Vec<u16> = glyphs(&engine.words(WORDS, SORT)).collect();
        let locked = engine.words(WORDS, LOCKED);
        self.pages.clear();
        self.words.clear();
        let mut category = None;
        let mut top = TOP;
        for (id, tip) in engine.tips.clone().into_iter().enumerate() {
            let page = tip.category / CATEGORIES_PER_PAGE;
            if self.pages.len() <= page {
                self.pages.resize_with(page + 1, Page::default);
                top = TOP;
            }
            let page = &mut self.pages[page];
            if category.replace(tip.category) != Some(tip.category) {
                let mut code = text::encode("【 】");
                if let Some(letter) = order.get(tip.category) {
                    code[1] = *letter;
                }
                let line = text::line(&code, vec2(LEFT, top), SMALL, crate::mo6tw::COLORS[0]);
                page.categories.push(line);
                top += STEP;
            }
            let state = engine.save.tip(id);
            let at = vec2(LEFT + 50.0, top);
            let name = if state.unlocked {
                let words = engine.words_at(tip.name);
                let color = if state.unread { UNREAD_COLOR } else { 0 };
                text::plain_line(&words, at, SMALL, color)
            } else {
                text::plain_line(&locked, at, SMALL, UNREAD_COLOR)
            };
            let number = format!("{:3}.", id + 1);
            let new = vec2(LEFT + 261.0, top);
            self.words.insert(
                id,
                Words {
                    number: text::own_line(&number, vec2(LEFT, top), SMALL, 0),
                    name,
                    new: (state.unlocked && state.new)
                        .then(|| text::own_line("New", new, SMALL, 0)),
                },
            );
            page.tips.push(id);
            page.buttons.areas.push(rect(LEFT, top, 300.0, STEP));
            top += STEP;
        }
        self.pages.retain(|page| !page.tips.is_empty());
        for page in &mut self.pages {
            (page.buttons.columns, page.buttons.wrap) = (1, true);
        }
        self.page = self.page.min(self.pages.len().saturating_sub(1));
    }

    fn show(&mut self, engine: &mut Engine, id: usize) {
        let mut state = engine.save.tip(id);
        (state.new, state.unread) = (false, false);
        engine.save.set_tip(id, state);
        self.stale = true;

        let tip = engine.tips[id].clone();
        let mut lines = Vec::new();
        for (at, x, y, size) in [
            (tip.name, 703.0, 117.0, LARGE),
            (tip.reading, 703.0, 87.0, SMALL),
        ] {
            let words = engine.words_at(at);
            lines.push(text::plain_line(&words, vec2(x, y), size, 0));
        }
        let mut kind = text::plain_line(&engine.words_at(tip.kind), vec2(1200.0, 206.0), LARGE, 0);
        let by = -width(&kind);
        text::shift(&mut kind, vec2(by, 0.0));
        lines.push(kind);
        for (string, x, y) in [(NUMBER, 1070.0, 45.0), (SEPARATOR, 1154.0, 645.0)] {
            let words = engine.words(WORDS, string);
            lines.push(text::plain_line(&words, vec2(x, y), LARGE, 0));
        }
        let own = |line: String, x, y| text::own_line(&line, vec2(x, y), LARGE, 0);
        lines.push(own(format!("{:4}", id + 1), 1130.0, 45.0));
        lines.push(own(tip.pages.len().to_string(), 1184.0, 645.0));
        let picture = tip.picture.map_or(NO_PICTURE, |picture| {
            let [column, row] = [picture % PICTURES_PER_ROW, picture / PICTURES_PER_ROW];
            PICTURE.step(256.0 * f32::from(column), 192.0 * f32::from(row))
        });
        let mut shown = Shown {
            tip: id,
            page: 0,
            lines,
            picture,
            text: Text::default(),
            page_number: Vec::new(),
        };
        if let Some(page) = tip.pages.first() {
            shown.set(engine, *page);
        }
        self.shown = Some(shown);
    }

    pub fn draw(&self, canvas: &mut Canvas) {
        let (tint, opacity) = (self.fade.tint(), self.fade.opacity());
        if opacity == 0.0 {
            return;
        }
        canvas.sprite(BACK, vec2(0.0, 0.0), tint);
        if let Some(page) = self.pages.get(self.page) {
            for category in &page.categories {
                draw_text(canvas, category, opacity);
            }
            let focused: Option<Rect> = page.buttons.focused();
            if let Some(area) = focused {
                let at = area.position() + vec2(0.0, -9.0);
                draw_highlight(canvas, at, area.w, opacity);
            }
            for words in page.tips.iter().filter_map(|tip| self.words.get(tip)) {
                draw_text(canvas, &words.number, opacity);
                draw_text(canvas, &words.name, opacity);
                if let Some(new) = &words.new {
                    draw_text(canvas, new, opacity);
                }
            }
        }
        if let Some(shown) = &self.shown {
            for line in shown.lines.iter().chain([&shown.page_number]) {
                draw_text(canvas, line, opacity);
            }
            shown.text.draw(canvas, vec2(0.0, 0.0), opacity, true);
            canvas.sprite(shown.picture, PICTURE_AT, tint);
        }
    }
}

impl Shown {
    fn set(&mut self, engine: &mut Engine, at: Location) {
        self.text.clear();
        let words = engine.words_at(at);
        let setting = engine.setting(Kind::Plain, MODE_TIPS);
        if let Err(error) = setting.set(&words, &mut self.text) {
            engine.note(format!("tip {}: {error:#}", self.tip));
        }
        let number = (self.page + 1).to_string();
        self.page_number = text::own_line(&number, vec2(1130.0, 645.0), LARGE, 0);
    }
}

fn glyphs(words: &[Token]) -> impl Iterator<Item = u16> {
    words.iter().filter_map(|token| match token {
        Token::Glyph(code) => Some(*code),
        _ => None,
    })
}
