// SPDX-License-Identifier: MPL-2.0
//! Menus, choices and notices, which the original's program draws itself. Scripts open
//! and close most of them through shared words and read the choice from others.

mod album;
mod backlog;
mod boxes;
mod choice;
pub mod files;
mod icons;
mod movies;
mod music;
mod options;
mod records;
mod system;
mod tips;
mod title;
mod voices;

pub use backlog::Backlog;
pub use boxes::MessageBox;
pub use choice::Choice;
pub use files::{Files, Purpose};

use crate::{
    animation::Animation,
    draw::{Canvas, Color, Sprite, sprite, white},
    engine::{Engine, component},
    geometry::{Rect, Vec2, rect, vec2},
    input::{Input, pad},
    mo6tw::sheet,
    text::{self, Glyph},
    vars::*,
};
use std::collections::BTreeMap;

const FADE: f32 = 0.2;
/// Lies under what is chosen.
const HIGHLIGHT: Sprite = sprite(sheet::DATA, 65.0, 1.0, 94.0, 30.0);

#[derive(Default)]
pub struct Ui {
    pub title: title::Title,
    pub system: system::SystemMenu,
    pub files: Files,
    pub backlog: Backlog,
    pub tips: tips::TipsMenu,
    pub options: options::Options,
    pub records: records::Records,
    pub album: album::Album,
    pub music: music::Music,
    pub movies: movies::MovieMenu,
    pub voices: voices::Voices,
    pub choice: Choice,
    /// System messages by the thread that shows them.
    pub boxes: BTreeMap<usize, MessageBox>,
    pub notice: icons::Notice,
    pub date: icons::Date,
    pub icons: icons::Icons,
}

impl Ui {
    /// Updates everything; only the front menu gets the player's input.
    pub fn update(&mut self, engine: &mut Engine) {
        let mut free = true;
        for message in self.boxes.values_mut().rev() {
            let takes = free && message.fade.open();
            message.update(engine, takes);
            free &= !takes;
        }
        let takes = free && self.choice.fade.open();
        self.choice.update(engine, takes);
        free &= !takes;
        // In the order in which they can lie over each other.
        macro_rules! update {
            ($($menu:ident),*) => {$(
                let takes = free && self.$menu.fade.open();
                self.$menu.update(engine, takes);
                free &= !takes;
            )*};
        }
        update!(
            files, options, tips, backlog, records, album, music, movies, voices, system
        );
        self.title.update(engine, free);
        self.date.update(engine);
        self.icons.update(engine);
        if engine.vars[SW_GAMESTATE] & 5 != 0
            && !engine.vars.flag(SF_GAMEPAUSE)
            && !engine.vars.flag(SF_MOVIEPLAY)
        {
            self.notice.update(engine);
        }
    }

    pub fn draw(&self, engine: &Engine, kind: i32, canvas: &mut Canvas) {
        match kind {
            component::BACKLOG => self.backlog.draw(engine, canvas),
            component::ICONS => self.icons.draw(canvas),
            component::TITLE => self.title.draw(engine, canvas),
            component::SYSTEM_MENU => {
                self.system.draw(canvas);
                self.files.draw(canvas);
                self.options.draw(engine, canvas);
                self.tips.draw(canvas);
            }
            component::SYSTEM_MESSAGE => {
                for message in self.boxes.values() {
                    message.draw(canvas);
                }
            }
            component::RECORDS => self.records.draw(canvas),
            component::ALBUM => self.album.draw(canvas),
            component::MUSIC | component::VOICES => {
                self.music.draw(canvas);
                self.voices.draw(engine, canvas);
            }
            component::MOVIES => self.movies.draw(canvas),
            _ => {}
        }
    }
}

/// Whether a menu is there, and how far it has faded in.
pub struct Fade {
    animation: Animation,
    open: bool,
}

impl Default for Fade {
    fn default() -> Self {
        Self::new(FADE)
    }
}

impl Fade {
    pub const fn new(seconds: f32) -> Self {
        Self {
            animation: Animation::new(seconds, seconds),
            open: false,
        }
    }

    pub fn show(&mut self) {
        self.open = true;
        self.animation.start();
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.animation.end();
    }

    /// Opens or closes as wanted, but not in the middle of a fade. Returns true when it
    /// starts to open.
    pub fn follow(&mut self, wanted: bool) -> bool {
        self.animation.update();
        let turns = wanted != self.open && !self.moving();
        if turns && wanted {
            self.show();
        } else if turns {
            self.hide();
        }
        turns && wanted
    }

    pub fn update(&mut self) {
        self.animation.update();
    }

    /// Open or opening.
    pub fn open(&self) -> bool {
        self.open
    }

    pub fn moving(&self) -> bool {
        self.animation.playing
    }

    /// Completely open.
    pub fn shown(&self) -> bool {
        self.open && !self.moving()
    }

    pub fn hidden(&self) -> bool {
        !self.open && !self.moving()
    }

    pub fn opacity(&self) -> f32 {
        self.animation.smooth()
    }

    pub fn tint(&self) -> Color {
        white(self.opacity())
    }
}

/// Things to choose from, in rows.
#[derive(Default)]
pub struct Buttons {
    pub areas: Vec<Rect>,
    /// Those that can't be reached.
    pub disabled: Vec<usize>,
    pub focus: Option<usize>,
    pub columns: usize,
    /// Goes on at the other end.
    pub wrap: bool,
    /// Where the pointer counts, if not everywhere.
    pub view: Option<Rect>,
}

impl Buttons {
    pub fn new(columns: usize, areas: impl IntoIterator<Item = Rect>) -> Self {
        Self {
            areas: areas.into_iter().collect(),
            columns,
            ..Default::default()
        }
    }

    /// Below each other, with the keys going around.
    pub fn list(areas: impl IntoIterator<Item = Rect>) -> Self {
        Self {
            wrap: true,
            ..Self::new(1, areas)
        }
    }

    fn step(&self, input: &Input) -> Option<isize> {
        let columns = self.columns as isize;
        [
            (pad::UP, -columns),
            (pad::DOWN, columns),
            (pad::LEFT, -1),
            (pad::RIGHT, 1),
        ]
        .into_iter()
        .filter(|(pad, _)| *pad & (pad::LEFT | pad::RIGHT) == 0 || columns > 1)
        .find(|(pad, _)| input.repeated & pad != 0)
        .map(|(_, step)| step)
    }

    fn next(&self, step: isize) -> Option<usize> {
        let count = self.areas.len() as isize;
        let Some(mut at) = self.focus.map(|focus| focus as isize) else {
            let mut order: Box<dyn Iterator<Item = usize>> = Box::new(0..self.areas.len());
            if step < 0 {
                order = Box::new((0..self.areas.len()).rev());
            }
            return order
                .into_iter()
                .find(|index| !self.disabled.contains(index));
        };
        for _ in 0..count {
            let last_row = (count - 1) / step.abs() * step.abs();
            at = match at + step {
                next if self.wrap => next.rem_euclid(count),
                // The last row may be shorter.
                next if step > 1 && next >= count && at < last_row => count - 1,
                next => next,
            };
            let index = usize::try_from(at).ok()?;
            if index >= self.areas.len() {
                return None;
            }
            if !self.disabled.contains(&index) {
                return Some(index);
            }
        }
        None
    }

    /// Moves the focus, and returns what the player chose. `by` is how far the whole
    /// list was scrolled.
    pub fn update(&mut self, input: &Input, by: Vec2) -> Option<usize> {
        let hovered = self.areas.iter().enumerate().position(|(index, area)| {
            area.moved(by).contains(input.pointer)
                && self.view.is_none_or(|view| view.contains(input.pointer))
                && !self.disabled.contains(&index)
        });
        if input.pointer_moved && hovered.is_some() {
            self.focus = hovered;
        }
        if let Some(step) = self.step(input) {
            self.focus = self.next(step).or(self.focus);
        }
        if input.clicked() {
            self.focus = hovered.or(self.focus);
            return hovered;
        }
        self.focus.filter(|_| input.pressed & pad::A != 0)
    }

    pub fn focused(&self) -> Option<Rect> {
        self.focus.map(|focus| self.areas[focus])
    }
}

/// The highlight stretched to a width.
fn draw_highlight(canvas: &mut Canvas, at: Vec2, width: f32, opacity: f32) {
    let target = rect(at.x, at.y, width, HIGHLIGHT.bounds.h);
    canvas.sprite_to(HIGHLIGHT, target, white(opacity));
}

/// Something to drag along a track.
#[derive(Default)]
pub struct Slider {
    held: bool,
}

impl Slider {
    /// Where the pointer drags it to, 0 to 1. `thumb` is the handle's length.
    pub fn drag(&mut self, input: &Input, track: Rect, thumb: f32) -> Option<f32> {
        if input.clicked() && track.contains(input.pointer) {
            self.held = true;
        }
        self.held &= input.mouse_down & pad::A != 0;
        let vertical = track.h > track.w;
        let (at, start, length) = if vertical {
            (input.pointer.y, track.y, track.h)
        } else {
            (input.pointer.x, track.x, track.w)
        };
        let part = (at - start - thumb / 2.0) / (length - thumb).max(1.0);
        self.held.then(|| part.clamp(0.0, 1.0))
    }
}

/// A list longer than its window, with a scroll bar.
#[derive(Default)]
pub struct Scroll {
    /// How far down, 0 to [`Scroll::most`].
    pub at: f32,
    pub most: f32,
    slider: Slider,
}

impl Scroll {
    pub fn by(&mut self, by: f32) {
        self.at = (self.at + by).clamp(0.0, self.most);
    }

    /// The wheel over `view` and the handle on its track. Returns whether it is held.
    pub fn update(&mut self, input: &Input, view: Rect, track: Rect, step: f32) -> bool {
        if input.wheel != 0 && view.contains(input.pointer) {
            self.by(input.wheel as f32 * step);
        }
        // Easier to hit than the thin line.
        let wide = rect(track.x - 12.0, track.y, track.w + 24.0, track.h);
        let part = self.slider.drag(input, wide, 0.0);
        if let Some(part) = part {
            self.at = part * self.most;
        }
        part.is_some()
    }

    /// Scrolls so that `area` is within `view`.
    pub fn reveal(&mut self, area: Rect, view: Rect) {
        if area.y - self.at < view.y {
            self.by(area.y - self.at - view.y);
        } else if area.bottom() - self.at > view.bottom() {
            self.by(area.bottom() - self.at - view.bottom());
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, bar: Sprite, thumb: Sprite, at: Vec2, tint: Color) {
        canvas.sprite(bar, at, tint);
        let part = if self.most > 0.0 {
            self.at / self.most
        } else {
            0.0
        };
        let center = at + vec2(bar.bounds.w / 2.0, bar.bounds.h * part);
        let half = vec2(thumb.bounds.w, thumb.bounds.h) * 0.5;
        canvas.sprite(thumb, center - half, tint);
    }
}

fn draw_text(canvas: &mut Canvas, glyphs: &[Glyph], opacity: f32) {
    text::draw(canvas, glyphs, vec2(0.0, 0.0), opacity, true);
}

fn width(glyphs: &[Glyph]) -> f32 {
    glyphs.iter().map(|glyph| glyph.rect.w).sum()
}

/// Four corners around what is chosen, which twitch.
struct Corners {
    sprites: [Sprite; 4],
}

impl Corners {
    const fn new(sheet: u32, x: f32, y: f32) -> Self {
        Self {
            sprites: [
                sprite(sheet, x, y, 22.0, 22.0),
                sprite(sheet, x + 24.0, y, 22.0, 22.0),
                sprite(sheet, x, y + 24.0, 22.0, 22.0),
                sprite(sheet, x + 24.0, y + 24.0, 22.0, 22.0),
            ],
        }
    }

    fn draw(&self, canvas: &mut Canvas, around: Rect, step: f32, tint: Color) {
        let by = if step >= 0.5 { 2.0 } else { 0.0 };
        let (right, bottom) = (around.right(), around.bottom());
        let places = [
            vec2(around.x - 8.0 + by, around.y - 8.0 + by),
            vec2(right - 12.0 - by, around.y - 9.0 + by),
            vec2(around.x - 8.0 + by, bottom - 14.0 - by),
            vec2(right - 13.0 - by, bottom - 14.0 - by),
        ];
        for (sprite, at) in self.sprites.iter().zip(places) {
            canvas.sprite(*sprite, at, tint);
        }
    }
}
