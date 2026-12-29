// SPDX-License-Identifier: MPL-2.0
//! Script strings and how they are set into lines.

use crate::{
    draw::{Canvas, Color, Sprite, rgb, with_opacity},
    expression::{self, Expression},
    geometry::{Rect, Vec2, rect, vec2},
    mo6tw::{self, COLORS},
    script::Script,
};
use anyhow::{Context, Result};
use std::collections::BTreeSet;

/// Sheet cells: 64 to a row, 39 rows in 2048×1184.
const COLUMNS: u16 = 64;
const CELL: Vec2 = vec2(32.0, 1184.0 / 39.0);
const EM: f32 = 32.0;

/// Character classes for line breaks.
pub mod class {
    pub const SPACE: u8 = 1;
    /// No break behind these.
    pub const OPENING: u8 = 2;
    /// No break before these.
    pub const CLOSING: u8 = 4;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Break,
    NameStart,
    LineStart,
    End(Advance),
    Color(u8),
    RubyBase,
    RubyText,
    RubyEnd,
    RubyPerCharacter,
    /// In 1/1000 of the mode's size.
    Size(u16),
    Parallel,
    Center,
    Top(u16),
    Left(u16),
    Tip(u16),
    /// Of unknown use.
    Constant(u16),
    Evaluate(Option<Expression>),
    Glyph(u16),
}

/// How a page goes on after its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Advance {
    /// At once.
    #[default]
    Skip,
    Wait,
    WaitAndClear,
    /// Keeps the text on the screen (`0x18`).
    WaitAndKeep,
    AutoWithVoice,
    Auto,
}

/// Reads a string up to its end mark.
pub fn tokens(script: &Script, mut at: usize) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    loop {
        let code = script.u8(at)?;
        at += 1;
        let mut short = || {
            at += 2;
            script.u16(at - 2).map(u16::swap_bytes)
        };
        tokens.push(match code {
            0x00 | 0x1F => Token::Break,
            0x01 => Token::NameStart,
            0x02 => Token::LineStart,
            0x03 => Token::End(Advance::Wait),
            0x08 => Token::End(Advance::WaitAndClear),
            0x18 => Token::End(Advance::WaitAndKeep),
            0x19 => Token::End(Advance::AutoWithVoice),
            0x1A => Token::End(Advance::Auto),
            0x04 => {
                at += 1;
                Token::Color(script.u8(at - 1)?)
            }
            0x09 => Token::RubyBase,
            0x0A => Token::RubyText,
            0x0B => Token::RubyEnd,
            0x1E => Token::RubyPerCharacter,
            0x0C => Token::Size(short()?),
            0x0E => Token::Parallel,
            0x0F => Token::Center,
            0x11 => Token::Top(short()?),
            0x12 => Token::Left(short()?),
            0x13 => Token::Constant(short()?),
            0x16 => Token::Tip(short()?),
            0x15 => {
                let (value, end) = expression::parse(script, at)?;
                at = end;
                Token::Evaluate(value)
            }
            0x80..=0xFE => {
                at += 1;
                Token::Glyph(u16::from(code & 0x7F) << 8 | u16::from(script.u8(at - 1)?))
            }
            0xFF => return Ok(tokens),
            _ => {
                log::warn!(
                    "MAGES.: text code {code:#04x} ends a string of script {}",
                    script.id
                );
                return Ok(tokens);
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub code: u16,
    pub rect: Rect,
    /// Fill and outline.
    pub colors: [u32; 2],
    pub opacity: f32,
}

fn advance(code: u16) -> f32 {
    f32::from(mo6tw::advance(code))
}

fn glyph(code: u16, at: Vec2, size: f32, colors: [u32; 2]) -> Glyph {
    Glyph {
        code,
        rect: rect(at.x, at.y, size / EM * advance(code), size),
        colors,
        opacity: 1.0,
    }
}

pub fn bounds(glyphs: &[Glyph]) -> Rect {
    let mut rects = glyphs.iter().map(|glyph| glyph.rect);
    let first = rects.next().unwrap_or_default();
    rects.fold(first, Rect::union)
}

pub fn shift(glyphs: &mut [Glyph], by: Vec2) {
    for glyph in glyphs {
        glyph.rect = glyph.rect.moved(by);
    }
}

pub fn draw(canvas: &mut Canvas, glyphs: &[Glyph], by: Vec2, opacity: f32, outlined: bool) {
    let offsets: &[Vec2] = if outlined {
        &[vec2(-1.0, -1.0), vec2(1.0, 1.0)]
    } else {
        &[]
    };
    let mut pass = |offset: Vec2, color: &dyn Fn(&Glyph) -> Color| {
        for glyph in glyphs {
            let (column, row) = (glyph.code % COLUMNS, glyph.code / COLUMNS);
            let sprite = Sprite {
                sheet: mo6tw::sheet::FONT,
                bounds: rect(
                    f32::from(column) * CELL.x + 1.0,
                    f32::from(row) * CELL.y + 1.0,
                    advance(glyph.code) - 2.0,
                    CELL.y - 2.0,
                ),
            };
            canvas.sprite_to(sprite, glyph.rect.moved(by + offset), color(glyph));
        }
    };
    for offset in offsets {
        pass(*offset, &|glyph| {
            with_opacity(rgb(glyph.colors[1]), opacity * glyph.opacity)
        });
    }
    pass(vec2(0.0, 0.0), &|glyph| {
        with_opacity(rgb(glyph.colors[0]), opacity * glyph.opacity)
    });
}

/// How a kind of text is set; scripts fill these in (`010E`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mode {
    pub window: Vec2,
    /// 0 relative to the window, 1 hidden, 2 within the text, 3 fixed.
    pub name_place: u16,
    pub name_width: f32,
    pub name: Vec2,
    pub name_size: f32,
    pub line_width: f32,
    /// 0 hidden, 1 fixed, 2 behind the text, 3 fixed column.
    pub icon_place: u16,
    pub icon: Vec2,
    pub size: f32,
    pub ruby_size: f32,
    pub line_gap: f32,
    pub ruby_gap: f32,
    /// Leaves room for ruby above every line.
    pub ruby_always: bool,
    /// 0 left, 1 centered, 2 right.
    pub name_align: u16,
}

impl Mode {
    pub fn read(script: &Script, at: usize) -> Result<Self> {
        let word = |index: usize| script.u16(at + 2 * index);
        let number = |index| word(index).map(f32::from);
        let signed = |index| word(index).map(|value| f32::from(value as i16));
        // Words 0, 1, 8, 14, 16, 21 and 23 (display mode, window number, glyph widths,
        // line feed gap and a name length) have no known effect in this game.
        Ok(Self {
            window: vec2(signed(2)?, signed(3)?),
            name_place: word(4)?,
            name_width: number(5)?,
            name: vec2(signed(6)?, signed(7)?),
            name_size: number(9)?,
            line_width: number(10)?,
            icon_place: word(11)?,
            icon: vec2(number(12)?, number(13)?),
            size: number(15)?,
            ruby_size: number(17)?,
            line_gap: number(18)?,
            ruby_gap: number(19)?,
            ruby_always: word(20)? != 0,
            name_align: word(22)? & 7,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Ruby {
    /// First character below it, and how many.
    pub start: usize,
    pub length: usize,
    code: Vec<u16>,
    pub glyphs: Vec<Glyph>,
    per_character: bool,
}

/// Text that was set.
#[derive(Clone, Debug, Default)]
pub struct Text {
    pub glyphs: Vec<Glyph>,
    pub ruby: Vec<Ruby>,
    pub name: Vec<Glyph>,
    /// Where the next line starts, below the window's top.
    pub top: f32,
}

impl Text {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    /// Around the text and its ruby, and the name if there is text.
    pub fn bounds(&self) -> Rect {
        if self.is_empty() {
            return Rect::default();
        }
        let parts = self.ruby.iter().map(|ruby| &ruby.glyphs);
        parts
            .chain([&self.name])
            .filter(|glyphs| !glyphs.is_empty())
            .fold(bounds(&self.glyphs), |all, part| all.union(bounds(part)))
    }

    pub fn shift(&mut self, by: Vec2) {
        for part in self.parts_mut() {
            shift(part, by);
        }
    }

    pub fn parts_mut(&mut self) -> impl Iterator<Item = &mut Vec<Glyph>> {
        let ruby = self.ruby.iter_mut().map(|ruby| &mut ruby.glyphs);
        [&mut self.glyphs, &mut self.name].into_iter().chain(ruby)
    }

    pub fn draw(&self, canvas: &mut Canvas, by: Vec2, opacity: f32, outlined: bool) {
        draw(canvas, &self.glyphs, by, opacity, outlined);
        for ruby in &self.ruby {
            draw(canvas, &ruby.glyphs, by, opacity, outlined);
        }
    }
}

/// Which codes a string may use, and how they work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dialogue,
    /// Colors and sizes are left out.
    Backlog,
    /// Tips and system messages, which have no names.
    Plain,
}

/// What a string says beside its text.
#[derive(Clone, Debug, Default)]
pub struct Notes {
    pub advance: Advance,
    /// Characters that start to appear together with the first one.
    pub parallel: BTreeSet<usize>,
    pub tips: Vec<u16>,
}

pub struct Setting<'a> {
    pub kind: Kind,
    pub mode: Mode,
    /// Classes by character.
    pub classes: &'a [u8],
    /// Colors that stand for the numbers 255, 254 and 253.
    pub special_colors: [i32; 3],
    pub color: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Text,
    Name,
    RubyBase,
    Ruby,
}

struct Setter<'a> {
    setting: &'a Setting<'a>,
    text: &'a mut Text,
    line: usize,
    x: f32,
    margin: f32,
    size: f32,
    centered: bool,
    colors: [u32; 2],
}

impl Setting<'_> {
    fn color(&self, index: u8) -> [u32; 2] {
        let index = match index {
            253.. => self.special_colors[usize::from(255 - index)],
            _ => index.into(),
        };
        usize::try_from(index)
            .ok()
            .and_then(|index| COLORS.get(index).copied())
            .unwrap_or(COLORS[0])
    }

    /// Sets a string behind what `text` holds already.
    pub fn set(&self, tokens: &[Token], text: &mut Text) -> Result<Notes> {
        let mut notes = Notes::default();
        let mut part = Part::Text;
        let mut name = Vec::new();
        let mut setter = Setter {
            line: text.glyphs.len(),
            text,
            x: 0.0,
            margin: 0.0,
            size: self.mode.size,
            centered: false,
            colors: COLORS.get(self.color).copied().unwrap_or(COLORS[0]),
            setting: self,
        };
        let styled = self.kind != Kind::Backlog;
        for token in tokens {
            match *token {
                Token::Break => {
                    setter.finish_line(setter.text.glyphs.len(), true);
                    setter.x = 0.0;
                }
                Token::NameStart if self.kind != Kind::Plain => {
                    name.clear();
                    part = Part::Name;
                }
                Token::LineStart if self.kind != Kind::Plain => {
                    if part == Part::Name {
                        setter.set_name(&name);
                    }
                    part = Part::Text;
                }
                Token::Color(index) if styled => setter.colors = self.color(index),
                Token::Size(size) if styled => {
                    setter.size = self.mode.size * f32::from(size) / 1000.0;
                }
                Token::Top(margin) if styled => setter.margin = margin.into(),
                Token::Left(margin) if styled => setter.indent(margin.into()),
                Token::Center => setter.centered = true,
                Token::RubyBase => {
                    let start = setter.text.glyphs.len();
                    setter.text.ruby.push(Ruby {
                        start,
                        ..Default::default()
                    });
                    part = Part::RubyBase;
                }
                Token::RubyText | Token::RubyEnd => {
                    let end = setter.text.glyphs.len();
                    if let (Part::RubyBase, Some(ruby)) = (part, setter.text.ruby.last_mut()) {
                        ruby.length = end - ruby.start;
                    }
                    part = if *token == Token::RubyText {
                        Part::Ruby
                    } else {
                        Part::Text
                    };
                }
                Token::RubyPerCharacter => {
                    if let Some(ruby) = setter.text.ruby.last_mut() {
                        ruby.per_character = true;
                    }
                }
                Token::End(advance) => notes.advance = advance,
                Token::Parallel => {
                    notes.parallel.insert(setter.text.glyphs.len());
                }
                Token::Tip(tip) => notes.tips.push(tip),
                Token::Glyph(code) => match part {
                    Part::Name => name.push(code),
                    Part::Ruby => {
                        let ruby = setter.text.ruby.last_mut().context("ruby has no base")?;
                        ruby.code.push(code);
                    }
                    Part::Text | Part::RubyBase => setter.put(code),
                },
                _ => {}
            }
        }
        setter.finish_line(setter.text.glyphs.len(), false);
        Ok(notes)
    }
}

impl Setter<'_> {
    fn class(&self, index: usize) -> u8 {
        let code = usize::from(self.text.glyphs[index].code);
        self.setting.classes.get(code).copied().unwrap_or(0)
    }

    fn put(&mut self, code: u16) {
        let Mode {
            window, line_width, ..
        } = self.setting.mode;
        let new = glyph(code, vec2(window.x + self.x, 0.0), self.size, self.colors);
        self.x += new.rect.w;
        self.text.glyphs.push(new);
        let end = self.text.glyphs.len();
        if new.rect.right() - window.x <= line_width || line_width <= 0.0 {
            return;
        }
        // Back to the last place that allows a break.
        let mut at = end - 1;
        while at > self.line
            && (self.class(at - 1) & class::OPENING != 0 || self.class(at) & class::CLOSING != 0)
        {
            at -= 1;
        }
        self.finish_line(at, false);
        // Spaces at the start of the new line take no room.
        self.x = 0.0;
        let mut leading = true;
        for index in at..end {
            leading &= self.class(index) & class::SPACE != 0;
            let rect = &mut self.text.glyphs[index].rect;
            rect.x = window.x + self.x;
            if leading {
                rect.w = 0.0;
            }
            self.x += rect.w;
        }
    }

    fn indent(&mut self, mut by: f32) {
        let width = self.setting.mode.line_width;
        if width > 0.0 {
            if self.x + by > width {
                self.finish_line(self.text.glyphs.len(), false);
                by -= width - self.x;
                self.x = 0.0;
            }
            by %= width;
        }
        self.x += by;
    }

    /// Ends the line before character `next`; `empty` keeps a line without text.
    fn finish_line(&mut self, next: usize, empty: bool) {
        if next == self.line && !empty {
            return;
        }
        let mode = &self.setting.mode;
        let ruby_size = mode.ruby_size * self.size / mo6tw::FONT_SIZE;
        let top = mode.window.y + self.text.top + self.margin + mode.ruby_size - ruby_size;
        let mut has_ruby = false;
        for ruby in &mut self.text.ruby {
            if ruby.start < self.line
                || ruby.start >= next
                || ruby.length == 0
                || ruby.code.is_empty()
            {
                continue;
            }
            has_ruby = true;
            let base = &self.text.glyphs[ruby.start..ruby.start + ruby.length];
            ruby.set(base, top, ruby_size, self.colors);
        }
        if mode.ruby_always || has_ruby {
            let by = mode.ruby_gap + if has_ruby { ruby_size } else { mode.ruby_size };
            self.text.top += by;
            // The name stays beside the first line.
            if self.setting.kind == Kind::Backlog
                && has_ruby
                && self.line == 0
                && mode.name_place == 0
            {
                shift(&mut self.text.name, vec2(0.0, by));
            }
        }
        let scale = if mode.size > 0.0 {
            self.size / mode.size
        } else {
            1.0
        };
        self.margin *= scale;
        let line = &mut self.text.glyphs[self.line..next];
        if let Some(first) = line.first() {
            let x = if self.centered {
                (mode.line_width - bounds(line).w) / 2.0
            } else if first.rect.x > mode.window.x {
                (first.rect.right() - mode.window.x) * (scale - 1.0)
            } else {
                0.0
            };
            let y = mode.window.y + self.text.top + self.margin;
            shift(line, vec2(x, y));
            if self.centered {
                for ruby in &mut self.text.ruby {
                    if (self.line..next).contains(&ruby.start) {
                        shift(&mut ruby.glyphs, vec2(x, 0.0));
                    }
                }
            }
        }
        self.text.top += self.margin + self.size + mode.line_gap;
        self.margin = 0.0;
        self.line = next;
    }

    fn set_name(&mut self, code: &[u16]) {
        let mode = &self.setting.mode;
        if mode.name_place == 1 || mode.name_width == 0.0 || code.is_empty() {
            return;
        }
        self.text.name = line(code, vec2(0.0, 0.0), mode.name_size, COLORS[0]);
        let width: f32 = self.text.name.iter().map(|glyph| glyph.rect.w).sum();
        let room = mode.name_width - width;
        let mut at = match mode.name_place {
            2 => mode.window + vec2(self.x, self.text.top + self.margin),
            3 => {
                mode.name
                    + match mode.name_align {
                        1 => vec2(mode.name_width - width / 2.0, 0.0),
                        2 => vec2(mode.name_width + width, 0.0),
                        _ => vec2(mode.name_width, 0.0),
                    }
            }
            _ => mode.window + mode.name,
        };
        if mode.name_place == 0 {
            at.x += match mode.name_align {
                1 => room / 2.0,
                2 => room,
                _ => 0.0,
            };
        }
        shift(&mut self.text.name, at);
        if mode.name_place == 2 {
            self.text.top += mode.name_size + mode.line_gap;
        }
    }
}

impl Ruby {
    fn set(&mut self, base: &[Glyph], top: f32, size: f32, colors: [u32; 2]) {
        let left = base[0].rect.x;
        self.glyphs = line(&self.code, vec2(left, top), size, colors);
        let count = self.glyphs.len();
        if count == base.len() || self.per_character && base.len() > count {
            for (glyph, base) in self.glyphs.iter_mut().zip(base) {
                glyph.rect.x = base.rect.center().x - glyph.rect.w / 2.0;
            }
            return;
        }
        let spare = bounds(base).w - bounds(&self.glyphs).w;
        if count == 1 || spare <= 0.0 {
            shift(&mut self.glyphs, vec2(spare / 2.0, 0.0));
        } else {
            let gap = spare / (count - 1) as f32;
            for (index, glyph) in self.glyphs.iter_mut().enumerate() {
                glyph.rect.x += gap * index as f32;
            }
        }
    }
}

/// Characters side by side.
pub fn line(code: &[u16], at: Vec2, size: f32, colors: [u32; 2]) -> Vec<Glyph> {
    let mut x = at.x;
    code.iter()
        .map(|code| {
            let glyph = glyph(*code, vec2(x, at.y), size, colors);
            x += glyph.rect.w;
            glyph
        })
        .collect()
}

/// One line of a script string, with its colors.
pub fn plain_line(tokens: &[Token], at: Vec2, size: f32, color: usize) -> Vec<Glyph> {
    let mut colors = COLORS[color];
    let mut x = at.x;
    let mut out = Vec::new();
    for token in tokens {
        match token {
            Token::Color(index) => {
                colors = COLORS
                    .get(usize::from(*index))
                    .copied()
                    .unwrap_or(COLORS[color]);
            }
            Token::Glyph(code) => {
                let glyph = glyph(*code, vec2(x, at.y), size, colors);
                x += glyph.rect.w;
                out.push(glyph);
            }
            _ => {}
        }
    }
    out
}

/// Characters of the engine's own strings; others become spaces.
pub fn encode(text: &str) -> Vec<u16> {
    text.chars().map(mo6tw::code).collect()
}

/// A line of the engine's own words.
pub fn own_line(text: &str, at: Vec2, size: f32, color: usize) -> Vec<Glyph> {
    line(&encode(text), at, size, COLORS[color])
}
