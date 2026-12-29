//! Save files, in the layouts of System 3.6, System 3.8 and xsystem35.

use crate::engine::{Engine, R};
use crate::raster::Rect;
use crate::script::{Script, le16, le32};
use crate::vars::Slot;

const SLOTS: usize = 26;
const VERSION: u32 = 0x35_0200;
const WINDOWS: usize = 128;

const SAVED: i32 = 1;
const SAVE_FAILED: i32 = 255;
const LOADED: i32 = 0;
const LOAD_SHORT: i32 = 254;
const LOAD_FAILED: i32 = 255;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SaveFormat {
    XSystem35,
    System36,
    #[default]
    System38,
}

impl SaveFormat {
    const ALL: [Self; 3] = [Self::XSystem35, Self::System36, Self::System38];
    fn tag(self) -> &'static [u8] {
        match self {
            // The misspelling is part of the format.
            Self::XSystem35 => b"System3.5 SavaData(c)ALICE-SOFT",
            Self::System36 => b"System3.5 SaveData(c)ALICE-SOFT",
            Self::System38 => b"System3.8 SaveData(c)ALICE-SOFT",
        }
    }
    fn is_native(self) -> bool {
        self != Self::XSystem35
    }
}

// Field offsets of the fixed header.
const AT_VERSION: usize = 32;
const AT_LOOKS: usize = 64;
const AT_PAGE: usize = 80;
const AT_CHOICES: usize = 96;
const AT_MESSAGES: usize = AT_CHOICES + WINDOWS * 8;
const AT_STACK: usize = AT_MESSAGES + WINDOWS * 8;
const AT_STRINGS: usize = AT_STACK + 4;
const AT_PAGES: usize = AT_STACK + 16;
const SIZE: usize = AT_PAGES + 256 * 4 + 228 * 4;

const _: () = assert!(SIZE == 4096);

fn put32(d: &mut [u8], at: usize, v: u32) {
    d[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// Offsets in the header are absolute. Zero means the page was not saved.
fn page_at(d: &[u8], page: usize) -> Option<usize> {
    match le32(d, AT_PAGES + page * 4) as usize {
        0 => None,
        n => Some(n),
    }
}

fn format_of(d: &[u8]) -> Option<SaveFormat> {
    if d.len() <= SIZE || le32(d, AT_VERSION) != VERSION {
        return None;
    }
    SaveFormat::ALL
        .into_iter()
        .find(|f| d.starts_with(f.tag()) && d[f.tag().len()] == 0)
}

// Every variable, string and stack section has a 16-byte header. Validate
// against the declared body, even when another section follows it.
fn section(d: &[u8], offset: usize) -> Option<(usize, &[u8])> {
    if offset < SIZE {
        return None;
    }
    let section = d.get(offset..)?;
    let body = section.get(16..)?.get(..le32(section, 0) as usize)?;
    Some((le32(section, 4) as usize, body))
}

fn variable_range(d: &[u8], page: usize) -> Option<std::ops::Range<usize>> {
    if page >= 256 {
        return None;
    }
    let offset = page_at(d, page)?;
    let (number, body) = section(d, offset)?;
    let limit = if page == 0 {
        crate::vars::SYSTEM_VARIABLES
    } else {
        65536
    };
    if number != page || body.len() % 2 != 0 || body.len() / 2 > limit {
        return None;
    }
    Some(offset + 16..offset + 16 + body.len())
}

fn part(d: &[u8], slot: Slot, count: usize) -> Option<std::ops::Range<usize>> {
    let range = variable_range(d, slot.page.into())?;
    let at = range
        .start
        .checked_add((slot.index as usize).checked_mul(2)?)?;
    let end = at.checked_add(count.checked_mul(2)?)?;
    (end <= range.end).then_some(at..end)
}

impl Engine {
    pub(crate) fn save_name(&self, no: i32) -> Option<String> {
        let no = usize::try_from(no).ok().filter(|&n| n < SLOTS)?;
        self.options.save_names.get(no).cloned()
    }
    fn read_save(&self, no: i32) -> Option<Vec<u8>> {
        self.open_loose(&self.save_name(no)?)
            .filter(|d| format_of(d).is_some())
    }

    pub(crate) fn save_all(&mut self, no: i32) -> i32 {
        let Some(name) = self.save_name(no) else {
            return SAVE_FAILED;
        };
        let data = self.write_save(self.options.save_format);
        if self.store.save(&name, &data) {
            SAVED
        } else {
            SAVE_FAILED
        }
    }

    pub(crate) fn write_save(&self, format: SaveFormat) -> Vec<u8> {
        let native = usize::from(format.is_native());
        let mut d = vec![0; SIZE];
        d[..format.tag().len()].copy_from_slice(format.tag());
        put32(&mut d, AT_VERSION, VERSION);
        let looks = [
            self.sel.size,
            self.sel.color,
            self.sel.back_color,
            self.sel.frame_color,
            self.msg.size,
            self.msg.color,
            self.msg.back_color,
            self.msg.frame_color,
        ];
        for (i, v) in looks.into_iter().enumerate() {
            d[AT_LOOKS + i] = v as u8;
        }
        put32(&mut d, AT_PAGE, (self.sc.page + native) as u32);
        put32(&mut d, AT_PAGE + 4, self.sc.index as u32);
        for i in 0..WINDOWS {
            let j = if format.is_native() {
                i
            } else {
                (i + 1) % WINDOWS
            };
            for (base, r) in [
                (AT_CHOICES, self.sel.windows[j].area),
                (AT_MESSAGES, self.msg.windows[j].area),
            ] {
                for (k, v) in [r.x, r.y, r.w, r.h].into_iter().enumerate() {
                    d[base + i * 8 + k * 2..][..2].copy_from_slice(&(v as u16).to_le_bytes());
                }
            }
        }

        let at = d.len() as u32;
        put32(&mut d, AT_STACK, at);
        let stack = if format.is_native() {
            self.sc.stack.clone()
        } else {
            self.sc
                .stack_words()
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect()
        };
        d.extend((stack.len() as u32).to_le_bytes());
        d.extend([0; 12]);
        d.extend(stack);

        let at = d.len();
        put32(&mut d, AT_STRINGS, at as u32);
        let first = 1 - native;
        d.extend([0; 16]);
        for i in first..self.v.string_count() {
            d.extend_from_slice(self.v.text(i));
            d.push(0);
        }
        let bytes = (d.len() - at - 16) as u32;
        put32(&mut d, at, bytes);
        put32(&mut d, at + 4, (self.v.string_count() - first) as u32);
        put32(&mut d, at + 8, if format.is_native() { 0 } else { 101 });

        for i in 0..256 {
            let Some(page) = self.v.page(i).filter(|p| p.save && !p.value.is_empty()) else {
                continue;
            };
            let at = d.len() as u32;
            put32(&mut d, AT_PAGES + i * 4, at);
            d.extend((page.value.len() as u32 * 2).to_le_bytes());
            d.extend((i as u32).to_le_bytes());
            d.extend([0; 8]);
            d.extend(page.value.iter().flat_map(|v| v.to_le_bytes()));
        }

        if format.is_native() {
            d.extend([0xff; 256]);
            d.extend(b"XS35");
        }
        if format == SaveFormat::System38 {
            let counts = self.sc.call_counts();
            let bytes = counts.len() as u32;
            // xsystem35 uses the number of words as the number of bytes here.
            let words: Vec<u8> = counts
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .take(counts.len())
                .collect();
            d.extend(words);
            d.extend(bytes.to_le_bytes());
            d.extend(b"INFS");
        }
        d
    }

    pub(crate) fn load_all(&mut self, no: i32) -> R<i32> {
        match self.read_save(no) {
            Some(d) => self.apply_save(&d),
            None => Ok(LOAD_FAILED),
        }
    }

    pub(crate) fn apply_save(&mut self, d: &[u8]) -> R<i32> {
        let Some(format) = format_of(d) else {
            self.warn("save file has an unknown layout");
            return Ok(LOAD_FAILED);
        };
        let native = usize::from(format.is_native());
        let first = 1 - native;
        let Some((_, stack)) = section(d, le32(d, AT_STACK) as usize) else {
            return Ok(LOAD_FAILED);
        };
        let Some((count, strings)) = section(d, le32(d, AT_STRINGS) as usize) else {
            return Ok(LOAD_FAILED);
        };
        if count > crate::vars::MAX_STRINGS - first
            || strings.iter().filter(|&&b| b == 0).count() < count
        {
            return Ok(LOAD_FAILED);
        }
        let mut pages = Vec::new();
        for i in 0..256 {
            if page_at(d, i).is_some() {
                let Some(range) = variable_range(d, i) else {
                    return Ok(LOAD_FAILED);
                };
                pages.push((i, &d[range]));
            }
        }
        let Some(page) = (le32(d, AT_PAGE) as usize).checked_sub(native) else {
            return Ok(LOAD_FAILED);
        };
        let index = le32(d, AT_PAGE + 4) as usize;
        let code = if page == self.sc.page {
            self.sc.code.clone()
        } else if let Some(code) = self.files.read(crate::io::Kind::Scenario, page) {
            code
        } else {
            return Ok(LOAD_FAILED);
        };
        if code.len() < 8 || !(le32(&code, 4) as usize..code.len()).contains(&index) {
            return Ok(LOAD_FAILED);
        }
        let mut candidate = Script::default();
        if format.is_native() {
            candidate.stack = stack.to_vec();
            if !candidate.stack_is_complete() {
                return Ok(LOAD_FAILED);
            }
        } else {
            if stack.len() % 4 != 0 {
                return Ok(LOAD_FAILED);
            }
            let words: Vec<i32> = stack.chunks_exact(4).map(|b| le32(b, 0) as i32).collect();
            if candidate.set_stack_words(&words).is_err() {
                return Ok(LOAD_FAILED);
            }
        }

        // All reads and stack conversions completed before replacing live state.
        self.sc.code = code;
        self.sc.page = page;
        self.sc.index = index;
        self.sc.stack = candidate.stack;
        let look = |i: usize| i32::from(d[AT_LOOKS + i]);
        self.sel.size = look(0);
        self.sel.color = look(1);
        self.sel.back_color = look(2);
        self.sel.frame_color = look(3);
        self.msg.size = look(4);
        self.msg.color = look(5);
        self.msg.back_color = look(6);
        self.msg.frame_color = look(7);
        for i in 0..WINDOWS {
            let j = if format.is_native() {
                i
            } else {
                (i + 1) % WINDOWS
            };
            let area = |base: usize| {
                let v = |k: usize| i32::from(le16(d, base + i * 8 + k * 2));
                Rect::new(v(0), v(1), v(2), v(3))
            };
            self.sel.windows[j].area = area(AT_CHOICES);
            self.msg.windows[j].area = area(AT_MESSAGES);
        }
        if self.v.string_count() != count + first {
            self.v.resize_strings((count + first).max(1) - 1);
        }
        for (i, s) in strings.split(|&c| c == 0).take(count).enumerate() {
            self.v.set_text(i + first, s);
        }
        for (page, body) in pages {
            let count = body.len() / 2;
            if page != 0 && self.v.page(page).is_none_or(|p| p.value.len() < count) && count != 0 {
                // variable_range already checked page and size limits.
                let allocated = self.v.allocate(page, count, true);
                debug_assert!(allocated);
            }
            let values: Vec<u16> = body.chunks_exact(2).map(|b| le16(b, 0)).collect();
            self.v.copy_in(
                Slot {
                    page: page as u16,
                    index: 0,
                    var: 0,
                },
                &values,
            );
        }
        Ok(LOADED)
    }

    pub(crate) fn load_part(&mut self, no: i32, to: Slot, count: usize) -> i32 {
        let Some(d) = self.read_save(no) else {
            return LOAD_FAILED;
        };
        let count = count.min(self.v.tail(to).len());
        let Some(range) = part(&d, to, count) else {
            return LOAD_FAILED;
        };
        let body = &d[range];
        let values: Vec<u16> = body.chunks_exact(2).map(|b| le16(b, 0)).collect();
        self.v.copy_in(to, &values);
        LOADED
    }

    pub(crate) fn save_part(&mut self, no: i32, from: Slot, count: usize) -> i32 {
        if !self.v.page(from.page.into()).is_some_and(|p| p.save) {
            return SAVE_FAILED;
        }
        let Some(name) = self.save_name(no) else {
            return SAVE_FAILED;
        };
        let Ok(Some(mut d)) = self.data_for_update(&name) else {
            return SAVE_FAILED;
        };
        if format_of(&d).is_none() {
            return SAVE_FAILED;
        }
        let count = count.min(self.v.tail(from).len());
        let Some(range) = part(&d, from, count) else {
            return SAVE_FAILED;
        };
        let body = &mut d[range];
        for (b, v) in body.chunks_exact_mut(2).zip(self.v.tail(from)) {
            b.copy_from_slice(&v.to_le_bytes());
        }
        if self.store.save(&name, &d) {
            SAVED
        } else {
            SAVE_FAILED
        }
    }

    pub(crate) fn copy_save(&mut self, to: i32, from: i32) -> i32 {
        match (self.save_name(to), self.read_save(from)) {
            (Some(name), Some(d)) if self.store.save(&name, &d) => SAVED,
            _ => SAVE_FAILED,
        }
    }

    // Loose data files of the LE and QE commands.

    /// Written files come first, then the ones installed with the game.
    pub(crate) fn open_loose(&self, name: &str) -> Option<Vec<u8>> {
        self.store
            .load(name)
            .or_else(|| self.files.loose(name).map(|d| d.to_vec()))
    }
    /// A name from the script, with the folder signs of this system.
    pub(crate) fn file_name(&self, raw: &[u8]) -> String {
        self.utf8(raw).replace('\\', "/")
    }
    fn data_for_update(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        match self.store.load_for_update(name)? {
            Some(data) => Ok(Some(data)),
            None => self.files.loose_for_update(name),
        }
    }

    pub(crate) fn save_values(&mut self, name: &str, from: Slot, count: usize) -> i32 {
        // xsystem35 src/savedata.c notes that System39.exe writes words
        // in place. Only numeric QE (also 2F 2A) has this file policy.
        let mut data = if self.ain.present {
            match self.data_for_update(name) {
                Ok(previous) => previous.unwrap_or_default(),
                Err(error) => {
                    self.warn(format!("QE could not read {name}: {error}"));
                    return SAVE_FAILED;
                }
            }
        } else {
            Vec::new()
        };
        let tail = self.v.tail(from);
        let words = &tail[..count.min(tail.len())];
        let bytes = words.len() * 2;
        if data.len() < bytes {
            data.resize(bytes, 0);
        }
        for (dst, value) in data[..bytes].chunks_exact_mut(2).zip(words) {
            dst.copy_from_slice(&value.to_le_bytes());
        }
        if self.store.save(name, &data) {
            0
        } else {
            SAVE_FAILED
        }
    }
    pub(crate) fn load_values(&mut self, name: &str, to: Slot, count: usize) -> i32 {
        let Some(d) = self.open_loose(name) else {
            return LOAD_FAILED;
        };
        let values: Vec<u16> = d.chunks_exact(2).take(count).map(|b| le16(b, 0)).collect();
        if values.len() < count {
            self.warn("data file is shorter than asked");
        }
        self.v.copy_in(to, &values);
        LOADED
    }
    pub(crate) fn save_texts(&mut self, name: &str, first: usize, count: usize) -> i32 {
        let mut d = Vec::new();
        for i in first..first + count {
            d.extend_from_slice(self.v.text(i));
            d.push(0);
        }
        if self.store.save(name, &d) {
            0
        } else {
            SAVE_FAILED
        }
    }
    pub(crate) fn load_texts(&mut self, name: &str, first: usize, count: usize) -> i32 {
        let Some(d) = self.open_loose(name).filter(|d| !d.is_empty()) else {
            return LOAD_FAILED;
        };
        let body = d.strip_suffix(&[0]).unwrap_or(&d);
        let mut n = 0;
        for (i, s) in body.split(|&c| c == 0).take(count).enumerate() {
            self.v.set_text(first + i, s);
            n = i + 1;
        }
        if n < count { LOAD_SHORT } else { 0 }
    }
}
