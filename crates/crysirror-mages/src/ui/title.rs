// SPDX-License-Identifier: MPL-2.0
//! The title screen. Scripts count its stages; what each stage shows is here.

use super::Buttons;
use crate::{
    animation::Animation,
    draw::{
        Canvas, HEIGHT, Mask, SCREEN, Sprite, Texture, WIDTH, black, sprite, white, with_opacity,
    },
    engine::Engine,
    geometry::{Vec2, rect, vec2},
    mo6tw::sheet,
    vars::*,
};

const LOGO: Sprite = sprite(sheet::TITLE, 1.0, 1.0, 638.0, 190.0);
const LOGO_AT: Vec2 = vec2(321.0, 24.0);
const COPYRIGHT: Sprite = sprite(sheet::TITLE, 1.0, 225.0, 384.0, 30.0);
const PRESS: Sprite = sprite(sheet::TITLE, 257.0, 193.0, 302.0, 30.0);
const ENTRY: Sprite = sprite(sheet::TITLE, 641.0, 0.0, 254.0, 30.0);
/// To the sprite of a chosen entry.
const CHOSEN: f32 = 256.0;
const LOCKED: Sprite = sprite(sheet::TITLE, 641.0, 672.0, 254.0, 30.0);
/// The mask file that uncovers the logo.
const LOGO_MASK: u32 = 17;
const FULL: i32 = 287;

const ENTRIES: usize = 7;
const FIRST: Vec2 = vec2(513.0, 269.0);
const STEP: f32 = 32.0;
/// How far the entries of a second menu come in from the left.
const SLIDE: f32 = 110.0;
const SLANT: f32 = 20.0;

const EXTRA_STORY: usize = 1;
const MEMORIES: usize = 3;
/// Flags of the extra story and of the endings that open the memories.
const EXTRA_STORY_OPEN: usize = 867;
const ENDINGS: std::ops::RangeInclusive<usize> = 860..=864;

/// A menu that opens under an entry.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Submenu {
    parent: usize,
    /// Rows of the sheet.
    sprites: &'static [usize],
}

/// By the stage in which they open.
const SUBMENUS: [(i32, Submenu); 4] = [
    (5, submenu(EXTRA_STORY, &[7, 8, 9])),
    (7, submenu(2, &[10, 11])),
    (9, submenu(MEMORIES, &[13, 14, 15, 16, 17])),
    (11, submenu(5, &[18, 20])),
];

const fn submenu(parent: usize, sprites: &'static [usize]) -> Submenu {
    Submenu { parent, sprites }
}

pub struct Title {
    /// An entry was chosen that the script has not heard of yet.
    pub chosen: bool,
    shown: bool,
    main_shown: bool,
    press: Animation,
    fade: Animation,
    slide: Animation,
    submenu: Option<Submenu>,
    main: Buttons,
    second: Buttons,
}

impl Default for Title {
    fn default() -> Self {
        Self {
            chosen: false,
            shown: false,
            main_shown: false,
            press: Animation::swinging(0.5),
            fade: Animation::new(0.3, 0.3),
            slide: Animation::new(0.512, 0.512),
            submenu: None,
            main: Buttons::list([]),
            second: Buttons::list([]),
        }
    }
}

impl Title {
    pub fn update(&mut self, engine: &mut Engine, focused: bool) {
        self.press.update();
        self.fade.update();
        self.slide.update();
        let vars = &engine.vars;
        if vars.flag(SF_TITLEMODE) {
            self.shown = true;
        } else if vars[SW_TITLECT] < 32 {
            (self.shown, self.main_shown) = (false, false);
        }
        if !self.shown || !focused {
            return;
        }
        self.main.disabled.clear();
        if !vars.flag(EXTRA_STORY_OPEN) {
            self.main.disabled.push(EXTRA_STORY);
        }
        if !ENDINGS.into_iter().any(|flag| vars.flag(flag)) {
            self.main.disabled.push(MEMORIES);
        }
        self.follow(vars[SW_TITLEDISPCT], vars[SW_TITLECT]);
        self.place();
        if !self.main_shown || matches!(vars[SW_TITLEDISPCT], 1 | 20 | 21) {
            return;
        }
        let still = vec2(0.0, 0.0);
        let (chosen, word) = if self.submenu.is_some() {
            (self.second.update(&engine.input, still), SW_TITLECUR2)
        } else {
            (self.main.update(&engine.input, still), SW_TITLECUR1)
        };
        if let Some(entry) = chosen {
            engine.vars[word] = entry as i32;
            self.chosen = true;
        }
    }

    /// Opens and closes menus with the script's stage and its count.
    fn follow(&mut self, stage: i32, count: i32) {
        match stage {
            0 => {
                self.submenu = None;
                self.slide.finish_out();
            }
            3 if !self.main_shown && count == 0 => {
                self.main_shown = true;
                self.fade.restart();
            }
            10 if self.submenu.is_some() => self.main_shown = true,
            _ => {}
        }
        let Some((_, submenu)) = SUBMENUS.iter().find(|(opens, _)| *opens == stage) else {
            return;
        };
        match (self.submenu, count) {
            (None, 0) => {
                self.submenu = Some(*submenu);
                self.second.focus = None;
                self.slide.restart();
            }
            (Some(_), 32) if !self.slide.outward => self.slide.end(),
            (Some(_), 0) if self.slide.outward => {
                self.submenu = None;
                self.slide.finish_out();
            }
            _ => {}
        }
    }

    fn place(&mut self) {
        let part = self.slide.progress;
        let (parent, rows) = self
            .submenu
            .map_or((ENTRIES, 0), |menu| (menu.parent, menu.sprites.len()));
        let area = |x: f32, row: f32| rect(x, FIRST.y + STEP * row, ENTRY.bounds.w, 30.0);
        self.main.areas = (0..ENTRIES)
            .map(|entry| {
                let room = if entry > parent {
                    rows as f32 * part
                } else {
                    0.0
                };
                area(FIRST.x, entry as f32 + room)
            })
            .collect();
        self.second.areas = (0..rows)
            .map(|row| {
                let start = FIRST.x - SLANT * row as f32;
                let x = start + (SLIDE + SLANT * row as f32) * part;
                area(x, (parent + 1 + row) as f32)
            })
            .collect();
    }

    pub fn draw(&self, engine: &Engine, canvas: &mut Canvas) {
        let vars = &engine.vars;
        if !self.shown || !vars.flag(SF_TITLEMODE) {
            return;
        }
        if vars[SW_MENUCT] != 100 {
            self.draw_stage(canvas, vars[SW_TITLEDISPCT], vars[SW_TITLECT]);
        }
        let opacity = vars[SW_TITLEMASKALPHA] as f32 / 255.0;
        let color = with_opacity(vars.color(SW_TITLEMASKCOLOR), opacity.clamp(0.0, 1.0));
        canvas.fill(SCREEN, color);
    }

    fn draw_stage(&self, canvas: &mut Canvas, stage: i32, count: i32) {
        let at_bottom = vec2(465.0, 662.0);
        match stage {
            0 => {
                draw_back(canvas, sheet::TITLE_BACK, count.saturating_mul(FULL) / 48);
                if count > 48 {
                    draw_logo(canvas, count.saturating_mul(271).saturating_sub(13008) / 32);
                }
            }
            1 | 2 => {
                draw_back(canvas, sheet::TITLE_BACK, FULL);
                canvas.sprite(LOGO, LOGO_AT, white(1.0));
                canvas.sprite(COPYRIGHT, at_bottom, white(1.0));
                if stage == 1 {
                    canvas.sprite(PRESS, vec2(497.0, 402.0), white(self.press.smooth()));
                }
            }
            3..=12 => {
                draw_back(canvas, sheet::MENU_BACK, FULL);
                self.draw_entries(canvas);
            }
            20 | 21 => {
                draw_back(canvas, sheet::TITLE_BACK, FULL);
                draw_logo(canvas, FULL);
                canvas.sprite(COPYRIGHT, at_bottom, white(1.0));
                draw_back(canvas, sheet::MENU_BACK, count.saturating_mul(FULL) / 48);
            }
            _ => {}
        }
    }

    fn draw_entries(&self, canvas: &mut Canvas) {
        if !self.main_shown {
            return;
        }
        if let Some(submenu) = self.submenu {
            for (entry, row) in submenu.sprites.iter().enumerate() {
                let chosen = self.second.focus == Some(entry);
                let at = self.second.areas[entry].position();
                draw_entry(canvas, *row, chosen, at, self.slide.smooth());
            }
        }
        for (entry, area) in self.main.areas.iter().enumerate() {
            let (at, opacity) = (area.position(), self.fade.smooth());
            if self.main.disabled.contains(&entry) {
                draw_shadowed(canvas, LOCKED, at, opacity);
            } else {
                let chosen = self.main.focus == Some(entry);
                draw_entry(canvas, entry, chosen, at, opacity);
            }
        }
    }
}

fn draw_entry(canvas: &mut Canvas, row: usize, chosen: bool, at: Vec2, opacity: f32) {
    let x = if chosen { CHOSEN } else { 0.0 };
    draw_shadowed(canvas, ENTRY.step(x, STEP * row as f32), at, opacity);
}

fn draw_shadowed(canvas: &mut Canvas, sprite: Sprite, at: Vec2, opacity: f32) {
    canvas.sprite(sprite, at + vec2(0.0, 1.0), black(opacity));
    canvas.sprite(sprite, at, white(opacity));
}

/// A back uncovers itself in the order of its own opacity.
fn draw_back(canvas: &mut Canvas, file: u32, count: i32) {
    let source = rect(0.0, 0.0, WIDTH, HEIGHT);
    if count >= FULL {
        canvas.picture(Texture::Opaque(file), source, SCREEN, white(1.0));
    } else {
        let mask = Mask::new(Texture::Alpha(file), SCREEN, count, 32);
        canvas.masked(Texture::Opaque(file), source, SCREEN, mask);
    }
}

fn draw_logo(canvas: &mut Canvas, count: i32) {
    let target = LOGO.bounds.at(LOGO_AT);
    let mask = Mask::new(Texture::Mask(LOGO_MASK), target, count, 16);
    canvas.masked(Texture::System(LOGO.sheet), LOGO.bounds, target, mask);
}
