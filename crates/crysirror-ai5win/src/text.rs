//! Letters on a surface, and where the next one goes.

use crysirror_system35::io::{Encoding, FontKey};
use crysirror_system35::text::{Line, Style, compose, request};

use crate::engine::{Engine, Params, R};
use crate::gfx::{Rect, Surface};
use crate::profile::Shadow;

pub(crate) struct Text {
    pub size: i32,
    pub bold: bool,
    /// Colours as the scripts write them.
    pub back: u32,
    pub front: u32,
    pub shadow: Shadow,
}

impl Text {
    pub fn new(shadow: Shadow) -> Self {
        Self {
            size: 16,
            bold: false,
            back: 0,
            front: 0,
            shadow,
        }
    }
}

pub(crate) const OPENERS: &str = "（〔［｛〈《「『【‘“";
pub(crate) const CLOSERS: &str = "、。・，：；？！）〕］｝〉》」』】’”";

impl Engine {
    /// Whether a byte begins a character of full width.
    pub(crate) fn is_wide(&self, b: u8) -> bool {
        match self.options.encoding {
            Encoding::Sjis => matches!(b, 0x81..=0x9f | 0xe0..=0xef | 0xf0..=0xfc),
            _ => b >= 0x80,
        }
    }
    pub(crate) fn char_size(&self, b: u8) -> usize {
        match (self.options.encoding, b) {
            _ if !self.is_wide(b) => 1,
            (Encoding::Utf8, 0xf0..) => 4,
            (Encoding::Utf8, 0xe0..) => 3,
            _ => 2,
        }
    }
    /// The characters of a text, and whether each has full width.
    pub(crate) fn letters(&self, text: &[u8]) -> Vec<(char, bool)> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let size = self.char_size(text[at]).min(text.len() - at);
            let c = self.files.decode(&text[at..at + size]);
            out.extend(c.chars().next().map(|c| (c, self.is_wide(text[at]))));
            at += size;
        }
        out
    }
    pub(crate) fn text_style(&self, size: i32) -> Style {
        Style {
            font: FontKey {
                mincho: false,
                size: size.clamp(1, 256) as u16,
            },
            bold: self.text.bold,
            antialias: false,
        }
    }
    /// Wait until the host has the shapes of a text.
    pub(crate) async fn shapes(&mut self, text: &str, size: i32) -> R {
        let font = self.text_style(size).font;
        while !request(&mut self.io.borrow_mut(), font, text) {
            self.peek().await?;
        }
        Ok(())
    }
    pub(crate) fn shape(&self, text: &str, size: i32) -> Line {
        compose(&self.io.borrow(), text, self.text_style(size))
    }

    /// Draw one letter. Its shape must be there already.
    pub(crate) fn draw_letter(&mut self, c: char, x: i32, y: i32, surface: usize) {
        let line = self.shape(c.encode_utf8(&mut [0; 4]), self.text.size);
        let (front, back) = (
            self.gfx.depth.color(self.text.front),
            self.gfx.depth.color(self.text.back),
        );
        self.stamp(&line, x, y, surface, front, back);
    }
    pub(crate) fn stamp(
        &mut self,
        line: &Line,
        x: i32,
        y: i32,
        surface: usize,
        front: u32,
        back: u32,
    ) {
        let shadow = self.text.shadow;
        stamp_on(self.gfx.surface(surface), line, x, y, front, back, shadow);
    }

    /// Draw a text of the script at its pen, with breaks at the right end.
    pub(crate) async fn draw_text(&mut self, text: &[u8]) -> R {
        let surface = self.target();
        for (c, x, y) in self.place_text(text).await? {
            self.draw_letter(c, x, y, surface);
        }
        Ok(())
    }
    /// Where the letters of a text go. Moves the pen behind them.
    pub(crate) async fn place_text(&mut self, text: &[u8]) -> R<Vec<(char, i32, i32)>> {
        let letters = self.letters(text);
        let all: String = letters.iter().map(|l| l.0).collect();
        self.shapes(&all, self.text.size).await?;
        let w = self.p.words;
        let column = self.p.column;
        let mut out = Vec::new();
        let word = |i: usize| i32::from(self.sw(i));
        let (left, right) = (word(w.text), word(w.text + 2));
        let (space, line) = (word(w.char_space), word(w.line_space));
        let (mut x, mut y) = (word(w.pen), word(w.pen + 1));
        let mut hung = false;
        for (c, wide) in letters {
            let step = if wide {
                space / column
            } else {
                space / (column * 2)
            };
            let before = x;
            // Titles that count in columns break a line by the real width.
            if x + if column > 1 { step } else { space } > right {
                (x, y) = (left, y + line);
            }
            // An opening mark does not end a line.
            if x + step * 2 > right && OPENERS.contains(c) {
                (x, y) = (left, y + line);
            }
            // A closing mark does not begin one. It may stand out a little.
            hung = x == left && !hung && CLOSERS.contains(c) && y >= line;
            if hung {
                (x, y) = (before, y - line);
            }
            out.push((c, x * column, y));
            x += step;
        }
        self.set_sw(w.pen, x as u32);
        self.set_sw(w.pen + 1, y as u32);
        Ok(out)
    }
    /// Move the pen to the next line.
    pub(crate) fn next_line(&mut self) {
        let w = self.p.words;
        let y = self.sw(w.pen + 1).wrapping_add(self.sw(w.line_space));
        self.set_sw(w.pen, self.sw(w.text).into());
        self.set_sw(w.pen + 1, y.into());
    }

    /// Digits as the game writes them.
    pub(crate) fn digits(&self, n: u32, count: usize, half: bool) -> Vec<u8> {
        let text = n.to_string();
        let text = match count.min(10) {
            0 => text,
            c => {
                let long = format!("{n:010}");
                long[10 - c..].to_owned()
            }
        };
        let mut out = Vec::new();
        for d in text.bytes() {
            match self.options.encoding {
                _ if half => out.push(d),
                Encoding::Sjis => out.extend([0x82, 0x1f + d]),
                Encoding::Gbk => out.extend([0xa3, 0x80 + d]),
                Encoding::Utf8 => out.extend([0xef, 0xbc, 0x60 + d]),
            }
        }
        out
    }
    /// System call: show a number, or measure it.
    pub(crate) async fn show_number(&mut self, p: &Params) -> R {
        let flags = self.sw(self.p.words.number);
        let half = flags & 0x100 != 0;
        let text = self.digits(p.n(0), usize::from(flags & 0xff), half);
        if flags & 0x400 != 0 {
            let count = self.letters(&text).len() as u32;
            self.answer(if half { count } else { count * 2 });
            return Ok(());
        }
        Box::pin(crate::games::draw(self, &text, true)).await
    }
    pub(crate) fn use_font(&mut self) {
        let w = self.p.words;
        let height = i32::from(self.sw(w.font + 1));
        self.text.size = if height > 0 { height } else { 16 };
        self.text.bold = self.sw(w.weight) != 0;
    }
    /// Text colours from the two halves of a byte.
    pub(crate) fn color_pair(&mut self, c: u32, keep: bool) {
        (self.text.back, self.text.front) = (c >> 4 & 15, c & 15);
        if keep {
            self.set_sw(self.p.words.back, self.text.back << 8 | self.text.front);
        }
    }
    pub(crate) fn fill_text(&mut self, r: Rect) {
        let (i, c) = (self.target(), self.text.back);
        self.gfx.fill(i, r, c);
    }
    pub(crate) fn swap_text(&mut self, r: Rect) {
        let i = self.target();
        self.gfx.swap_colors(i, r, self.text.back, self.text.front);
    }
}

/// Letters with what lies under them.
pub(crate) fn stamp_on(
    s: &mut Surface,
    line: &Line,
    x: i32,
    y: i32,
    front: u32,
    back: u32,
    shadow: Shadow,
) {
    let on = |x: i32, y: i32| {
        (0..line.w).contains(&x)
            && (0..line.h).contains(&y)
            && line.coverage[(y * line.w + x) as usize] >= 128
    };
    let below = |x: i32, y: i32| match shadow {
        Shadow::None => false,
        Shadow::Close => on(x - 1, y) || on(x - 1, y - 1) || on(x - 2, y),
        Shadow::Far => on(x - 2, y - 2),
        Shadow::Outline => (-1..2).any(|dy| (-1..2).any(|dx| on(x + dx, y + dy))),
    };
    let edge = match shadow {
        Shadow::None => 0,
        Shadow::Outline => 1,
        _ => 2,
    };
    for dy in -edge..line.h + edge {
        for dx in -edge..line.w + edge {
            if on(dx, dy) {
                s.set(x + dx, y + dy, front);
            } else if below(dx, dy) {
                s.set(x + dx, y + dy, back);
            }
        }
    }
}
