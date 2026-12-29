// SPDX-License-Identifier: MPL-2.0
//! Breaks text into lines and gives each character its place.

use crate::{font, text::Item};

/// Lines are this much higher than their characters, which leaves room for readings.
pub const PITCH: f32 = 1.5;
/// Sizes of whispered text and of readings.
const SMALL: f32 = 0.8;
const READING: f32 = 0.45;
/// Characters that may stand past the end of a line, but not at the start of one.
const HANGING: &[u16] = &[
    0x8141, 0x8142, 0x8143, 0x8144, 0x8145, 0x8148, 0x8149, 0x815b, 0x8160, 0x8163, 0x8166, 0x8168,
    0x816a, 0x8176, 0x8178, 0x817a,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub code: u16,
    /// Left and top of its square, from the start of the text.
    pub at: [f32; 2],
    pub size: f32,
    /// Shown together with this character, counted from 0.
    pub order: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub placed: Vec<Placed>,
    /// Characters, without readings.
    pub count: usize,
    pub lines: usize,
    /// The reader has to go on after these many characters.
    pub stops: Vec<usize>,
}

/// Width of a character: single bytes are half as wide.
pub fn width(code: u16, size: f32) -> f32 {
    if code < 0x100 { size / 2.0 } else { size }
}

/// Sets text of a size in lines of a width.
pub fn block(items: &[Item], size: f32, limit: f32) -> Block {
    let mut out = Block::default();
    let (mut x, mut line) = (0.0, 0);
    let top = |line: usize, small: f32| line as f32 * size * PITCH + size * (PITCH - small);
    let mut end = 0;
    for (index, item) in items.iter().enumerate() {
        let (base, reading) = match item {
            Item::Line => {
                (x, line) = (0.0, line + 1);
                continue;
            }
            Item::Page => {
                out.stops.push(out.count);
                continue;
            }
            Item::Pace(..) => continue,
            Item::Glyph(glyph) => (std::slice::from_ref(glyph), &[][..]),
            Item::Ruby { base, reading } => (&base[..], &reading[..]),
        };
        let scale = |small: bool| if small { size * SMALL } else { size };
        let wide = |glyphs: &[crate::text::Glyph]| -> f32 {
            glyphs
                .iter()
                .map(|glyph| width(glyph.code, scale(glyph.small)))
                .sum()
        };
        let hangs = base.len() == 1 && HANGING.contains(&base[0].code);
        // A Latin word stays together if a line has room for it.
        let latin = |item: &Item| match item {
            Item::Glyph(glyph) => (0x21..0x7f).contains(&glyph.code),
            _ => false,
        };
        let starts = latin(item) && !(index > 0 && latin(&items[index - 1]));
        let word: f32 = match starts {
            true => {
                items[index..].iter().take_while(|item| latin(item)).count() as f32 * size / 2.0
            }
            false => 0.0,
        };
        let need = if word > 0.0 && word <= limit {
            word
        } else {
            wide(base)
        };
        // Half a pixel, so that adding up widths cannot break a line that just fits.
        if x > 0.0 && x + need > limit + 0.5 && !hangs {
            (x, line) = (0.0, line + 1);
        }
        let (start, order) = (x, out.count);
        for glyph in base {
            let size = scale(glyph.small);
            out.placed.push(Placed {
                code: glyph.code,
                at: [x, top(line, size / scale(false))],
                size,
                order: out.count,
            });
            x += width(glyph.code, size);
            out.count += 1;
        }
        // The reading is centred above.
        let small = size * READING;
        let length: f32 = reading.iter().map(|code| width(*code, small)).sum();
        let mut at = start + (x - start - length) / 2.0;
        for code in reading {
            out.placed.push(Placed {
                code: *code,
                at: [at, line as f32 * size * PITCH],
                size: small,
                order,
            });
            at += width(*code, small);
        }
        end = line + 1;
    }
    out.lines = end;
    // Going on at the end of a text is what the reader does anyway.
    out.stops.retain(|stop| *stop > 0 && *stop < out.count);
    out
}

/// The cell of a character, by the edition of the text.
pub fn cell(code: u16, chinese: bool) -> Option<u16> {
    if chinese {
        font::chinese_cell(code)
    } else {
        font::cell(code)
    }
}
