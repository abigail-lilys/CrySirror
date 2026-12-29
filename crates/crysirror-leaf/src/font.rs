// SPDX-License-Identifier: MPL-2.0
//! Character codes, and the sheets that hold a picture of each.
//!
//! A character has a cell on a sheet of 80 cells per row; 59 ranges of codes follow one
//! another there. The Chinese edition draws other characters into the cells of the
//! Japanese ones, so its text can only be shown with its own sheets.

use crate::image::Image;
use anyhow::{Result, ensure};

/// Cells per row.
const COLUMNS: u32 = 80;
/// Pixels of a cell on the large sheets. The character itself takes 30 of them, four
/// from the left and the top.
pub const CELL: u32 = 40;
pub const BODY: u32 = 30;
pub const MARGIN: u32 = 4;

/// First and last code of each range; single bytes from `0x80` on count as `0xff00` and
/// up. After the punctuation, every lead byte has the trail bytes `0x40` to `0xfc`,
/// `0x7f` too.
const RANGES: [[u16; 2]; 19] = [
    [0x0020, 0x007d],
    [0xffb1, 0xffdd],
    [0x8140, 0x81ac],
    [0x81b8, 0x81bf],
    [0x81c8, 0x81ce],
    [0x81da, 0x81fc],
    [0x824f, 0x8258],
    [0x8260, 0x8279],
    [0x8281, 0x829a],
    [0x829f, 0x82f1],
    [0x8340, 0x8396],
    [0x839f, 0x83b6],
    [0x83bf, 0x83d6],
    [0x8440, 0x8460],
    [0x8470, 0x8491],
    [0x849f, 0x84be],
    [0x8740, 0x875d],
    [0x875f, 0x8775],
    [0x877e, 0x878f],
];

fn ranges() -> impl Iterator<Item = [u16; 2]> {
    let full = |lead: u16| [lead << 8 | 0x40, lead << 8 | 0xfc];
    RANGES
        .into_iter()
        .chain([[0x889f, 0x88fc]])
        .chain((0x89..=0x97).map(full))
        .chain([[0x9840, 0x9872], [0x989f, 0x98fc]])
        .chain((0x99..=0x9f).map(full))
        .chain((0xe0..=0xe9).map(full))
        .chain([[0xea40, 0xeaa4], [0xf040, 0xf0c0]])
        .chain((0xfa..=0xfb).map(full))
        .chain([[0xfc40, 0xfc4b]])
}

pub fn is_lead(byte: u8) -> bool {
    matches!(byte, 0x81..=0x9f | 0xe0..=0xfc)
}

/// The cell of a code: a single byte, or lead byte and trail byte.
pub fn cell(code: u16) -> Option<u16> {
    let code = match code {
        0x80..=0xff => code | 0xff00,
        _ => code,
    };
    let mut first = 0;
    for [low, high] in ranges() {
        if (low..=high).contains(&code) {
            return Some(first + (code - low));
        }
        first += high - low + 1;
    }
    None
}

/// The cell for text of the Chinese edition, whose converter was off by one for its
/// last 31 characters.
pub fn chinese_cell(code: u16) -> Option<u16> {
    cell(code).map(|cell| match cell {
        4320 => 4308,
        4321..=4350 => cell - 1,
        _ => cell,
    })
}

/// The character of a code in plain Shift-JIS, for a host font.
pub fn character(code: u16) -> Option<char> {
    let raw = code.to_be_bytes();
    let raw = if code < 0x100 { &raw[1..] } else { &raw[..] };
    let (text, _, broken) = encoding_rs::SHIFT_JIS.decode(raw);
    let mut text = text.chars();
    match (text.next(), text.next(), broken) {
        (Some(character), None, false) if !character.is_control() => Some(character),
        _ => None,
    }
}

/// How much each pixel of a sheet covers.
struct Sheet {
    width: usize,
    alpha: Vec<u8>,
}

impl Sheet {
    fn new(image: &Image) -> Result<Self> {
        let Image { width, height, .. } = *image;
        ensure!(
            width == COLUMNS * CELL && height >= CELL,
            "Leaf font sheet of {width}x{height}"
        );
        Ok(Self {
            width: width as usize,
            alpha: image.rgba.iter().skip(3).step_by(4).copied().collect(),
        })
    }

    fn coverage(&self, cell: u16, x: u32, y: u32) -> u32 {
        let cell = u32::from(cell);
        let (x, y) = (cell % COLUMNS * CELL + x, cell / COLUMNS * CELL + y);
        let at = y as usize * self.width + x as usize;
        self.alpha.get(at).copied().unwrap_or(0).into()
    }
}

/// The two sheets of a font: the characters and their edges.
pub struct Sheets {
    body: Sheet,
    edge: Option<Sheet>,
}

impl Sheets {
    pub fn new(body: &Image, edge: Option<&Image>) -> Result<Self> {
        Ok(Self {
            body: Sheet::new(body)?,
            edge: edge.map(Sheet::new).transpose()?,
        })
    }

    /// The cells side by side, `columns` to a row: white characters with black edges.
    pub fn collect(&self, cells: &[u16], columns: u32) -> Image {
        let rows = (cells.len() as u32).div_ceil(columns).max(1);
        let (width, height) = (columns * CELL, rows * CELL);
        let mut rgba = vec![0; (width * height * 4) as usize];
        for (index, cell) in (0..).zip(cells) {
            let (left, top) = (index % columns * CELL, index / columns * CELL);
            for y in 0..CELL {
                for x in 0..CELL {
                    let body = self.body.coverage(*cell, x, y);
                    let edge = self.edge.as_ref();
                    let edge = edge.map_or(0, |edge| edge.coverage(*cell, x, y));
                    let alpha = body + edge * (255 - body) / 255;
                    if let Some(light) = (body * 255).checked_div(alpha) {
                        let at = ((top + y) * width + left + x) as usize * 4;
                        let light = light as u8;
                        rgba[at..at + 4].copy_from_slice(&[light, light, light, alpha as u8]);
                    }
                }
            }
        }
        Image {
            width,
            height,
            rgba,
        }
    }
}
