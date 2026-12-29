// SPDX-License-Identifier: MPL-2.0
//! Message pages: a text that appears letter by letter, its window and what it waits for.

use crate::{
    animation::{Animation, FRAME},
    draw::{Canvas, SCREEN, black, with_opacity},
    geometry::{Affine, vec2},
    mo6tw::sprites,
    text::{self, Advance, Mode, Text},
    vars::{Vars, *},
    vm::Location,
};
use std::collections::BTreeSet;

pub const PAGES: usize = 3;
/// Words that describe one page.
pub const STRIDE: usize = 10;

const FADE: f32 = 0.33;

/// Bits of a page's window type.
pub mod window {
    pub const OWN_POSITION: i32 = 1;
    pub const NO_BACKLOG: i32 = 1 << 1;
    pub const NO_AUTOSAVE: i32 = 1 << 2;
    pub const NO_WINDOW: i32 = 1 << 3;
    pub const NO_TEXT: i32 = 1 << 5;
    pub const NO_SKIP_CHECK: i32 = 1 << 6;
    pub const NO_ICON: i32 = 1 << 7;
}

/// Page modes that draw a window.
const MODE_ADV: i32 = 0;
pub const MODE_NVL: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Initial,
    Showing,
    Shown,
    Hiding,
    Hidden,
}

/// The letters' way in and out.
#[derive(Default)]
pub struct Typing {
    pub run: Animation,
    first: usize,
    count: usize,
    parallel: BTreeSet<usize>,
    voiced: bool,
    /// Shows the rest at once.
    pub hurry: bool,
}

/// What the pages depend on in a frame.
#[derive(Clone, Copy)]
pub struct Pace {
    /// Letters a second; `None` for all at once.
    pub letters: Option<f32>,
    /// Letters a second that waiting for the reader is counted in.
    pub auto_letters: f32,
    pub auto: bool,
    /// Seconds left of the voice that a voiced line keeps time with.
    pub voice: Option<f32>,
    /// The matching voice is preparing or paused.
    pub hold_voice: bool,
}

#[derive(Default)]
pub struct Page {
    pub text: Text,
    pub typing: Typing,
    /// The window.
    pub fade: Animation,
    pub name_shown: bool,
    pub advance: Advance,
    pub voice: Option<i32>,
    pub character: i32,
    /// Letters still to wait for when the text goes on by itself.
    pub wait: f32,
    /// The string on the page, for the backlog.
    pub source: Option<Location>,
}

impl Typing {
    fn restart(&mut self, first: usize, count: usize, parallel: BTreeSet<usize>, voiced: bool) {
        *self = Self {
            run: Animation::new(1.0, FADE),
            first,
            count,
            parallel,
            voiced,
            hurry: false,
        };
    }

    fn update(&mut self, pace: Pace, skip: bool) {
        if !self.run.playing {
            return;
        }
        if skip {
            self.run.progress = if self.run.outward { 0.0 } else { 1.0 };
        }
        if self.run.outward {
            self.run.update();
            return;
        }
        if self.hurry {
            self.run.finish_in();
            return;
        }
        let left = 1.0 - self.run.progress;
        let step = match (pace.voice.filter(|_| self.voiced), pace.letters) {
            // So that the last letter comes with the end of the voice.
            (Some(seconds), _) => left * (FRAME / seconds.max(FRAME)),
            (None, None) => FRAME / FADE,
            (None, Some(speed)) => speed * FRAME / self.count.max(1) as f32,
        };
        self.run.advance(step);
    }

    /// When a letter starts to appear, 0..=1 within its block.
    fn start(&self, index: usize) -> f32 {
        let end = self.first + self.count;
        if index <= self.first {
            return 0.0;
        }
        if index >= end {
            return f32::MAX;
        }
        let from = self.parallel.range(..=index).next_back();
        let from = from.copied().unwrap_or(self.first).max(self.first);
        let to = self.parallel.range(index + 1..).next();
        let to = to.copied().unwrap_or(end).min(end);
        (index - from) as f32 / (to - from - 1).max(1) as f32
    }

    fn opacity(&self, text: &mut Text, pace: Pace, skip: bool) {
        if skip && !self.run.outward {
            text.parts_mut()
                .flatten()
                .for_each(|glyph| glyph.opacity = 1.0);
            return;
        }
        let progress = self.run.progress;
        if self.run.outward {
            let ruby = text.ruby.iter_mut().flat_map(|ruby| &mut ruby.glyphs);
            for glyph in ruby.chain(&mut text.glyphs) {
                glyph.opacity = glyph.opacity.min(progress);
            }
            return;
        }
        let at_once = self.hurry
            || pace.letters.is_none() && !(self.voiced && pace.voice.is_some())
            || self.run.is_in();
        let step = |opacity: &mut f32, start: f32| {
            *opacity = if at_once || self.run.playing && progress >= start {
                (*opacity + FRAME / FADE).min(1.0)
            } else {
                0.0
            };
        };
        for (index, glyph) in text.glyphs.iter_mut().enumerate() {
            if index < self.first {
                glyph.opacity = 1.0;
            } else {
                step(&mut glyph.opacity, self.start(index));
            }
        }
        for ruby in &mut text.ruby {
            let from = self.start(ruby.start);
            let to = self.start((ruby.start + ruby.length).saturating_sub(1));
            let last = ruby.glyphs.len().saturating_sub(1).max(1) as f32;
            for (index, glyph) in ruby.glyphs.iter_mut().enumerate() {
                step(&mut glyph.opacity, from + (to - from) * index as f32 / last);
            }
        }
    }
}

impl Page {
    pub fn new() -> Self {
        let mut page = Self {
            fade: Animation::new(FADE, FADE),
            ..Default::default()
        };
        page.typing.run = Animation::new(1.0, FADE);
        page
    }

    pub fn phase(&self) -> Phase {
        let run = &self.typing.run;
        match (run.outward, run.playing) {
            (false, _) if run.is_out() => Phase::Initial,
            (false, true) => Phase::Showing,
            (false, false) if !self.opaque() => Phase::Showing,
            (false, false) => Phase::Shown,
            (true, true) => Phase::Hiding,
            (true, false) => Phase::Hidden,
        }
    }

    pub fn opaque(&self) -> bool {
        self.text.glyphs.iter().all(|glyph| glyph.opacity >= 1.0)
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.name_shown = false;
        self.voice = None;
        self.source = None;
        self.advance = Advance::Skip;
    }

    /// Starts the letters from `first` on, which were just set.
    pub fn play(&mut self, first: usize, parallel: BTreeSet<usize>) {
        let count = self.text.glyphs.len() - first;
        self.typing
            .restart(first, count, parallel, self.voice.is_some());
        if count == 0 {
            self.typing.run.finish_in();
        } else {
            self.typing.run.start();
        }
        self.wait = count as f32;
        if self.advance == Advance::AutoWithVoice {
            self.wait *= 2.0;
        }
        for glyph in &mut self.text.glyphs[first..] {
            glyph.opacity = 0.0;
        }
    }

    pub fn update(&mut self, pace: Pace, skip: bool) {
        let hold = pace.hold_voice
            && self.typing.voiced
            && !self.typing.run.outward
            && !self.typing.hurry
            && !skip;
        if !hold {
            self.typing.update(pace, skip);
            self.typing.opacity(&mut self.text, pace, skip);
        }
        if !hold && !self.typing.run.outward && !self.typing.run.is_out() {
            let speed = match self.advance {
                Advance::AutoWithVoice if self.wait > self.typing.count as f32 => {
                    pace.letters.unwrap_or(f32::MAX)
                }
                Advance::AutoWithVoice => pace.auto_letters,
                Advance::Auto if self.opaque() => pace.auto_letters,
                _ if pace.auto && self.opaque() => pace.auto_letters,
                _ => 0.0,
            };
            self.wait = (self.wait - speed * FRAME).max(0.0);
        }
        if skip && self.fade.playing {
            self.fade.progress = if self.fade.outward { 0.0 } else { 1.0 };
        }
        self.fade.update();
    }

    pub fn draw(&self, canvas: &mut Canvas, id: usize, vars: &Vars, mode: &Mode, icon: f32) {
        if vars.flag(SF_UIHIDDEN) || self.fade.is_out() {
            return;
        }
        let opacity = self.fade.smooth();
        let kind = vars[SW_MESWIN0TYPE + STRIDE * id];
        let has_window = kind & window::NO_WINDOW == 0;
        let hiding = matches!(self.phase(), Phase::Hiding | Phase::Hidden);
        if has_window {
            let tint = with_opacity(vars.color(SW_MESWINDOW_COLOR), opacity);
            match vars[SW_MESMODE0 + STRIDE * id] {
                MODE_ADV => {
                    for (sprite, at) in sprites::MESSAGE_WINDOW {
                        canvas.sprite(sprite, at, tint);
                    }
                    if self.name_shown && !hiding && !self.text.name.is_empty() {
                        self.draw_name_tag(canvas, tint);
                    }
                }
                MODE_NVL => canvas.fill(SCREEN, black(opacity * 0.55)),
                _ => {}
            }
        }
        let mut at = vec2(
            vars[SW_MESWIN0POSX_OFS + 2 * id] as f32,
            vars[SW_MESWIN0POSY_OFS + 2 * id] as f32,
        );
        if kind & window::OWN_POSITION != 0 {
            let own = [SW_MESWIN0POSX, SW_MESWIN0POSY].map(|word| vars[word + STRIDE * id] as f32);
            at = at + vec2(own[0], own[1]) - mode.window;
        }
        if kind & window::NO_TEXT == 0 {
            if self.name_shown {
                text::draw(canvas, &self.text.name, at, opacity, true);
            }
            self.text.draw(canvas, at, opacity, true);
        }
        let waiting = vars.flag(SF_SHOWWAITICON + id)
            && vars[SW_GAMESTATE] & 0x84 == 0
            && kind & window::NO_ICON == 0
            && has_window;
        if waiting {
            let end = self.text.glyphs.last().map_or(vec2(0.0, 0.0), |glyph| {
                vec2(glyph.rect.right(), glyph.rect.bottom())
            });
            let at = match mode.icon_place {
                1 => mode.icon,
                2 => at + end + vec2(4.0, 4.0),
                3 => vec2(mode.icon.x, at.y + end.y),
                _ => return,
            };
            // A leaf that turns about a slanted axis, seen without perspective.
            let bounds = sprites::WAIT_ICON.bounds.at(at);
            let turn = Affine::rotate((icon * 65536.0) as i32, 0, 0x1872);
            let start = canvas.draws.len();
            canvas.sprite(sprites::WAIT_ICON, at, crate::draw::white(opacity));
            for draw in &mut canvas.draws[start..] {
                draw.transform = Affine::translate(bounds.center())
                    .after(turn)
                    .after(Affine::translate(-bounds.center()));
            }
        }
    }

    fn draw_name_tag(&self, canvas: &mut Canvas, tint: crate::draw::Color) {
        let [left, middle, right] = sprites::NAME_TAG;
        let mut at = vec2(100.0, 458.0);
        canvas.sprite(left, at, tint);
        at.x += left.bounds.w;
        let mut room = text::bounds(&self.text.name).w;
        while room > 0.0 {
            let mut part = middle;
            part.bounds.w = room.min(middle.bounds.w);
            canvas.sprite(part, at, tint);
            at.x += part.bounds.w;
            room -= part.bounds.w;
        }
        canvas.sprite(right, at, tint);
    }
}
