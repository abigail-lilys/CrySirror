//! The memory that scripts see.
//!
//! The original hands out addresses of its own process. Here an address is a
//! place in one flat block, which begins with the 16 bit area. That area is
//! also what a save file holds.

/// Room for the 16 bit area.
pub const LOW: usize = 0x12000;
/// Scripts and data files.
pub const DATA: usize = LOW;
pub const DATA_SIZE: usize = 0x81_0000;
/// Colours for the next change, four bytes each with blue first.
pub const PALETTE: usize = DATA + DATA_SIZE;
pub const KEPT_PALETTE: usize = PALETTE + 0x400;
pub const MENU_PLACES: usize = KEPT_PALETTE + 0x400;
pub const MENU_NUMBERS: usize = MENU_PLACES + MENU_MOST * 4;
pub const MENU_MOST: usize = 200;
/// Lines that the player can read again.
pub const BACKLOG: usize = MENU_NUMBERS + MENU_MOST * 4;
pub const BACKLOG_LINE: usize = 2048;
pub const BACKLOG_LINES: usize = 64;
pub const MAP: usize = BACKLOG + BACKLOG_LINE * BACKLOG_LINES;
/// An animation file that the scripts do not see.
pub const STAGE: usize = MAP + 52;
pub const STAGE_SIZE: usize = 0x10_0000;
const SIZE: usize = STAGE + STAGE_SIZE;

/// Where the variables are in the 16 bit area. The name of the script comes
/// first in all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Bytes for the name of the script.
    pub name: usize,
    /// Flags, one byte each.
    pub flags: usize,
    pub flag_count: usize,
    /// A pointer to the system words. None in AIWIN.
    pub pointer: Option<usize>,
    pub words: usize,
    pub system_words: usize,
    pub longs: usize,
    pub system_longs: usize,
    /// The rest is free for scripts.
    pub heap: usize,
    /// Size of the whole area, and of a save.
    pub size: usize,
}

impl Layout {
    /// The usual order: name, flags, pointer, words, system words, longs and
    /// system longs.
    pub const fn new(flag_count: usize, sys16: usize, sys32: usize, size: usize) -> Self {
        Self::with_name(128, flag_count, sys16, sys32, size)
    }
    pub const fn with_name(
        name: usize,
        flag_count: usize,
        sys16: usize,
        sys32: usize,
        size: usize,
    ) -> Self {
        let flags = name;
        let pointer = flags + flag_count;
        let words = pointer + 4;
        let system_words = words + 26 * 2;
        let longs = system_words + sys16 * 2;
        let system_longs = longs + 26 * 4;
        Self {
            name,
            flags,
            flag_count,
            pointer: Some(pointer),
            words,
            system_words,
            longs,
            system_longs,
            heap: system_longs + sys32 * 4,
            size,
        }
    }
}

pub struct Memory {
    pub at: Layout,
    pub raw: Vec<u8>,
}

impl Memory {
    pub fn new(at: Layout) -> Self {
        Self {
            at,
            raw: vec![0; SIZE],
        }
    }
    pub fn clear_low(&mut self) {
        self.raw[..LOW].fill(0);
    }
    /// A place that is counted from `base`, when it has `size` bytes.
    pub fn place(&self, base: usize, by: i64, size: usize) -> Option<usize> {
        let at = usize::try_from(base as i64 + by).ok()?;
        (at + size <= self.raw.len()).then_some(at)
    }
    pub fn get(&self, at: usize, size: usize) -> Option<&[u8]> {
        self.raw.get(at..at.checked_add(size)?)
    }
    pub fn u8(&self, at: usize) -> u8 {
        self.raw.get(at).copied().unwrap_or(0)
    }
    pub fn u16(&self, at: usize) -> u16 {
        self.get(at, 2)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn u32(&self, at: usize) -> u32 {
        self.get(at, 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// Write bytes. What does not fit is lost.
    pub fn put(&mut self, at: usize, data: &[u8]) {
        if let Some(t) = at
            .checked_add(data.len())
            .and_then(|end| self.raw.get_mut(at..end))
        {
            t.copy_from_slice(data);
        }
    }
    /// Load a file. False when it does not fit in the data area.
    pub fn load(&mut self, at: usize, data: &[u8]) -> bool {
        let fits = at
            .checked_add(data.len())
            .is_some_and(|end| end <= DATA_SIZE);
        if fits {
            self.put(DATA + at, data);
        }
        fits
    }
    /// Bytes up to a zero.
    pub fn text(&self, at: usize) -> &[u8] {
        let rest = self.raw.get(at..).unwrap_or(&[]);
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        &rest[..end]
    }
    pub fn put_text(&mut self, at: usize, text: &[u8]) {
        self.put(at, text);
        self.put(at + text.len(), &[0]);
    }
    pub fn script(&self) -> Vec<u8> {
        let name = self.text(0);
        name[..name.len().min(self.at.name - 1)].to_vec()
    }

    pub fn flag(&self, i: usize) -> u8 {
        if i < self.at.flag_count {
            self.u8(self.at.flags + i)
        } else {
            0
        }
    }
    pub fn set_flag(&mut self, i: usize, v: u8) -> bool {
        let known = i < self.at.flag_count;
        if known {
            self.raw[self.at.flags + i] = v;
        }
        known
    }
    /// Two flags in one byte, the even one in the high half.
    pub fn half(&self, i: usize) -> u8 {
        let b = self.flag(i / 2);
        if i.is_multiple_of(2) { b >> 4 } else { b & 15 }
    }
    pub fn set_half(&mut self, i: usize, v: u8) -> bool {
        let b = self.flag(i / 2);
        let v = v.min(15);
        self.set_flag(
            i / 2,
            if i.is_multiple_of(2) {
                b & 15 | v << 4
            } else {
                b & 0xf0 | v
            },
        )
    }
    pub fn word(&self, i: usize) -> u16 {
        self.u16(self.at.words + i * 2)
    }
    pub fn set_word(&mut self, i: usize, v: u32) {
        self.put(self.at.words + i * 2, &(v as u16).to_le_bytes());
    }
    pub fn long(&self, i: usize) -> u32 {
        self.u32(self.at.longs + i * 4)
    }
    pub fn set_long(&mut self, i: usize, v: u32) {
        self.put(self.at.longs + i * 4, &v.to_le_bytes());
    }
    pub fn system_word(&self, i: usize) -> u16 {
        self.u16(self.at.system_words + i * 2)
    }
    pub fn set_system_word(&mut self, i: usize, v: u32) {
        self.put(self.at.system_words + i * 2, &(v as u16).to_le_bytes());
    }
    pub fn system_long(&self, i: usize) -> u32 {
        self.u32(self.at.system_longs + i * 4)
    }
    pub fn set_system_long(&mut self, i: usize, v: u32) {
        self.put(self.at.system_longs + i * 4, &v.to_le_bytes());
    }
    /// Colour `i` of a table with blue first.
    pub fn color(&self, table: usize, i: usize) -> [u8; 3] {
        let at = table + i * 4;
        [self.u8(at + 2), self.u8(at + 1), self.u8(at)]
    }
    pub fn copy(&mut self, from: usize, to: usize, size: usize) {
        if from + size <= self.raw.len() && to + size <= self.raw.len() {
            self.raw.copy_within(from..from + size, to);
        }
    }
    pub fn fill(&mut self, at: usize, size: usize, v: u8) {
        if let Some(t) = self.raw.get_mut(at..at + size) {
            t.fill(v);
        }
    }
}
