// SPDX-License-Identifier: MPL-2.0
//! What is particular to *Memories Off 6 ~T-Wave~*: numbers, tables and sprites. They
//! come from impacto's profile of the game.

use crate::{archive::Archives, files::Mount};
use anyhow::Result;

pub mod sprites;
mod tables;

pub use tables::*;

/// Files of `SYSTEM` that pictures of the interface are on.
pub mod sheet {
    pub const VOICES: u32 = 0;
    pub const VOICES_BACK: u32 = 1;
    pub const ALBUM: u32 = 2;
    pub const PORTRAITS: u32 = 3;
    pub const ALBUM_PICTURES: [u32; 2] = [4, 5];
    pub const BACKLOG: u32 = 6;
    pub const RECORDS: u32 = 7;
    pub const DATA: u32 = 8;
    pub const TIPS: u32 = 10;
    pub const TIP_PICTURES: u32 = 11;
    pub const FONT: u32 = 12;
    pub const MOVIES: u32 = 14;
    pub const MUSIC: u32 = 15;
    pub const MUSIC_PICTURES: [u32; 4] = [16, 17, 18, 19];
    pub const OPTIONS: u32 = 20;
    pub const SAVE: u32 = 22;
    pub const TITLE_BACK: u32 = 24;
    pub const MENU_BACK: u32 = 29;
    pub const TITLE: u32 = 33;
}

/// Message modes that the interface sets its own text in.
pub const MODES: usize = 10;
pub const MODE_TIPS: usize = 7;
pub const MODE_SYSTEM: usize = 8;
pub const MODE_BACKLOG: usize = 9;
pub const BACKLOG_NAME_COLOR: usize = 24;

pub const FONT_SIZE: f32 = 32.0;
pub const CHARACTERS: usize = 64 * 39;

/// Scripts that belong to the story.
pub const STORY: std::ops::RangeInclusive<usize> = 0x09..=0xBF;

/// Require the story's SC3 table layout, even for a list of exactly 193 names.
/// A translated edition may change the string counts of some chapters.
pub fn has_scripts(archives: &Archives) -> bool {
    let same = |id: usize| -> Result<bool> {
        let reader = archives.reader(Mount::Script, id as u32)?;
        let mut header = [0u8; 16];
        crysirror_resource::read_exact_at(&*reader, 0, &mut header)?;
        let len = reader.len()?;
        crate::script::label_table_count(&header, len)?;
        let count = crate::script::string_table_count(&header, len)?;
        Ok(count == usize::from(LINES[id]))
    };
    let checked = STORY.step_by(16);
    let required = checked.clone().count() / 2 + 1;
    checked
        .filter(|id| same(*id).unwrap_or(false))
        .take(required)
        .count()
        == required
}

pub fn advance(code: u16) -> u8 {
    ADVANCES.get(usize::from(code)).copied().unwrap_or(WIDE)
}

/// The font's number of a character that the engine writes itself.
pub fn code(character: char) -> u16 {
    match character {
        '0'..='9' => character as u16 - 0x30 + 1,
        'A'..='Z' => character as u16 - 0x41 + 11,
        'a'..='z' => character as u16 - 0x61 + 37,
        '/' => 0x40,
        ':' => 0x41,
        '-' => 0x42,
        ';' => 0x43,
        '!' => 0x44,
        '?' => 0xC4,
        '\'' => 0x46,
        '.' => 0xC1,
        '@' => 0x48,
        '#' => 0x49,
        '%' => 0x112,
        '~' => 0x5B,
        '*' => 0x5C,
        '【' => 0xE0,
        '】' => 0xE1,
        _ => 0x3F,
    }
}

/// Line-break classes by character, before a script adds its own (`010F`).
pub fn classes() -> Vec<u8> {
    use crate::text::class::{CLOSING, OPENING, SPACE};
    let mut classes = vec![0; CHARACTERS];
    let closing = [
        0xBE, 0xBF, 0xC1, 0xC0, 0xC4, 0xC5, 0xE4, 0xCB, 0xE5, 0xCD, 0xCF, 0xD1, 0xD3, 0xD5, 0xD7,
        0xD9, 0xDB, 0xDD, 0x1A5, 0x1A6, 0xE6, 0x187, 0xE8, 0xE9, 0xEA, 0xEB, 0xEC, 0xED, 0xEE,
        0xEF, 0xF0, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0x113,
    ];
    let opening = [
        63, 0, 0xCA, 0xCC, 0xCE, 0xD0, 0xD2, 0xD4, 0xD6, 0xD8, 0xDA, 0xDC,
    ];
    for (codes, class) in [
        (&closing[..], CLOSING),
        (&opening, OPENING),
        (&[0, 63], SPACE),
    ] {
        for code in codes {
            classes[*code] |= class;
        }
    }
    classes
}
