// SPDX-License-Identifier: MPL-2.0
//! The texts of a script: a `.txt` file of parts between commas, which the bytecode
//! names by number.
//!
//! Markup starts with a backslash or `<` where a character may start, so the second
//! byte of a character is never taken for it.

use crate::font;

/// A character and how it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub code: u16,
    /// Whispered: smaller than the rest.
    pub small: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Glyph(Glyph),
    /// Characters with their reading above.
    Ruby {
        base: Vec<Glyph>,
        reading: Vec<u16>,
    },
    Line,
    /// The reader has to go on before the rest.
    Page,
    /// A change of pace: its letter and number.
    Pace(u8, i32),
}

impl Item {
    /// The codes of all its characters.
    pub fn codes(&self) -> Vec<u16> {
        match self {
            Self::Glyph(glyph) => vec![glyph.code],
            Self::Ruby { base, reading } => {
                let base = base.iter().map(|glyph| glyph.code);
                base.chain(reading.iter().copied()).collect()
            }
            _ => Vec::new(),
        }
    }
}

/// Splits a `.txt` file. A comma is never part of a character.
pub fn split(data: &[u8]) -> Vec<&[u8]> {
    data.split(|byte| *byte == b',').collect()
}

struct Parser<'a> {
    data: &'a [u8],
    at: usize,
    out: Vec<Item>,
}

/// Reads one text.
pub fn parse(data: &[u8]) -> Vec<Item> {
    let mut parser = Parser {
        data,
        at: 0,
        out: Vec::new(),
    };
    parser.run(false, 0);
    parser.out
}

impl Parser<'_> {
    fn peek(&self, ahead: usize) -> u8 {
        self.data.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn code(&mut self) -> u16 {
        let lead = self.peek(0);
        self.at += 1;
        if font::is_lead(lead) && self.at < self.data.len() {
            self.at += 1;
            return u16::from_be_bytes([lead, self.data[self.at - 1]]);
        }
        lead.into()
    }

    fn number(&mut self) -> i32 {
        let negative = self.peek(0) == b'-';
        self.at += usize::from(negative);
        let mut value = 0i32;
        while let digit @ b'0'..=b'9' = self.peek(0) {
            value = value
                .saturating_mul(10)
                .saturating_add((digit - b'0').into());
            self.at += 1;
        }
        if negative { -value } else { value }
    }

    /// Codes up to one of `ends`, which stays.
    fn codes(&mut self, ends: &[u8]) -> Vec<u16> {
        let mut out = Vec::new();
        while self.at < self.data.len() && !ends.contains(&self.peek(0)) {
            out.push(self.code());
        }
        out
    }

    /// Reads up to the end, or to the `>` that closes the markup this is inside of.
    fn run(&mut self, small: bool, depth: usize) {
        while self.at < self.data.len() {
            match self.peek(0) {
                b'>' if depth > 0 => {
                    self.at += 1;
                    return;
                }
                b'\\' => {
                    // Some texts of the Chinese edition have the backslash twice.
                    let rest = &self.data[self.at..];
                    let count = rest.iter().take_while(|byte| **byte == b'\\').count();
                    let item = match self.peek(count) {
                        b'n' => Item::Line,
                        b'k' => Item::Page,
                        _ => {
                            self.glyph(small);
                            continue;
                        }
                    };
                    self.at += count + 1;
                    self.out.push(item);
                }
                b'<' => self.markup(small, depth),
                _ => self.glyph(small),
            }
        }
    }

    fn glyph(&mut self, small: bool) {
        let code = self.code();
        self.out.push(Item::Glyph(Glyph { code, small }));
    }

    fn markup(&mut self, small: bool, depth: usize) {
        match self.peek(1) {
            b'R' => {
                self.at += 2;
                let base = self.codes(b"|>");
                let base = base.into_iter().map(|code| Glyph { code, small });
                let base = base.collect();
                let mut reading = Vec::new();
                if self.peek(0) == b'|' {
                    self.at += 1;
                    reading = self.codes(b">");
                }
                self.at += 1;
                self.out.push(Item::Ruby { base, reading });
            }
            letter @ (b'W' | b'w') => {
                self.at += 2;
                let number = self.number();
                self.out.push(Item::Pace(letter, number));
                self.codes(b">");
                self.at += 1;
            }
            // The size only ever makes text smaller; text of another speed looks the same.
            letter @ (b'F' | b'S') if depth < 8 => {
                self.at += 2;
                self.number();
                self.run(small || letter == b'F', depth + 1);
            }
            _ => self.glyph(small),
        }
    }
}

/// The characters without markup, as far as plain Shift-JIS has them.
pub fn plain(data: &[u8]) -> String {
    let mut out = String::new();
    for item in parse(data) {
        match item {
            Item::Glyph(glyph) => out.extend(font::character(glyph.code)),
            Item::Ruby { base, .. } => {
                out.extend(base.iter().filter_map(|glyph| font::character(glyph.code)));
            }
            Item::Line | Item::Page | Item::Pace(..) => {}
        }
    }
    out
}
