//! Numeric variables, array pages, wide numbers and string variables.

use crate::io::Encoding;

pub(crate) const SYSTEM_VARIABLES: usize = 65537;
const PAGES: usize = 256;
const STRINGS: usize = 5000;
pub(crate) const MAX_STRINGS: usize = 1 << 20;

/// A checked reference to one numeric variable. Page zero is the system page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Slot {
    pub page: u16,
    pub index: u32,
    /// The variable number the script named, used by array binding.
    pub var: u32,
}

impl Slot {
    pub const NONE: Slot = Slot {
        page: u16::MAX,
        index: 0,
        var: 0,
    };
    pub const fn system(index: u32) -> Self {
        Self {
            page: 0,
            index,
            var: index,
        }
    }
    pub fn at(self, offset: usize) -> Self {
        Self {
            index: self.index.saturating_add(offset as u32),
            ..self
        }
    }
}

#[derive(Clone, Copy)]
struct Binding {
    pointer: Slot,
    page: u16,
    offset: u32,
}

#[derive(Clone, Default)]
pub(crate) struct Page {
    pub value: Vec<u16>,
    pub save: bool,
}

pub struct Vars {
    pages: Vec<Page>,
    bound: Vec<Option<Binding>>,
    pub wide: [f64; 128],
    strings: Vec<Vec<u8>>,
    pub encoding: Encoding,
}

pub(crate) fn is_lead(c: u8) -> bool {
    (0x81..=0x9f).contains(&c) || (0xe0..=0xfc).contains(&c)
}

/// Bytes of the first character of a non-empty string.
pub(crate) fn char_len(s: &[u8], encoding: Encoding) -> usize {
    match encoding {
        Encoding::Sjis => 1 + usize::from(s.len() > 1 && is_lead(s[0])),
        Encoding::Gbk => 1 + usize::from(s.len() > 1 && s[0] >= 0x81 && s[0] != 0xff),
        Encoding::Utf8 => 1 + s[1..].iter().take_while(|&&c| c & 0xc0 == 0x80).count(),
    }
}

pub(crate) fn advance(s: &[u8], mut chars: usize, encoding: Encoding) -> usize {
    let mut at = 0;
    while at < s.len() && chars > 0 {
        at += char_len(&s[at..], encoding);
        chars -= 1;
    }
    at
}

pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

impl Default for Vars {
    fn default() -> Self {
        let mut pages = vec![Page::default(); PAGES];
        pages[0] = Page {
            value: vec![0; SYSTEM_VARIABLES],
            save: true,
        };
        Self {
            pages,
            bound: vec![None; SYSTEM_VARIABLES],
            wide: [0.; 128],
            strings: vec![Vec::new(); STRINGS],
            encoding: Encoding::Sjis,
        }
    }
}

impl Vars {
    pub fn get(&self, slot: Slot) -> u16 {
        self.pages
            .get(slot.page as usize)
            .and_then(|p| p.value.get(slot.index as usize))
            .copied()
            .unwrap_or(0)
    }
    pub fn set(&mut self, slot: Slot, value: u16) {
        if let Some(v) = self
            .pages
            .get_mut(slot.page as usize)
            .and_then(|p| p.value.get_mut(slot.index as usize))
        {
            *v = value;
        }
    }
    pub fn valid(&self, slot: Slot) -> bool {
        self.pages
            .get(slot.page as usize)
            .is_some_and(|p| (slot.index as usize) < p.value.len())
    }
    /// Values from `slot` to the end of its page.
    pub fn tail(&self, slot: Slot) -> &[u16] {
        self.pages
            .get(slot.page as usize)
            .and_then(|p| p.value.get(slot.index as usize..))
            .unwrap_or(&[])
    }
    pub fn tail_mut(&mut self, slot: Slot) -> &mut [u16] {
        self.pages
            .get_mut(slot.page as usize)
            .and_then(|p| p.value.get_mut(slot.index as usize..))
            .unwrap_or(&mut [])
    }
    /// `count` values, clipped to the page and padded with zeroes.
    pub fn copy_out(&self, slot: Slot, count: usize) -> Vec<u16> {
        let tail = self.tail(slot);
        let mut out = tail[..count.min(tail.len())].to_vec();
        out.resize(count.min(1 << 20), 0);
        out
    }
    pub fn copy_in(&mut self, slot: Slot, values: &[u16]) {
        let tail = self.tail_mut(slot);
        let n = values.len().min(tail.len());
        tail[..n].copy_from_slice(&values[..n]);
    }
    pub(crate) fn page(&self, page: usize) -> Option<&Page> {
        self.pages.get(page)
    }

    /// Resolve a variable, with an explicit index or the implicit one.
    pub fn resolve(&self, var: u32, index: Option<u32>) -> Slot {
        match self.bound.get(var as usize).copied().flatten() {
            None => Slot {
                page: 0,
                index: var + index.unwrap_or(0),
                var,
            },
            Some(b) => {
                let index = index.unwrap_or_else(|| self.get(b.pointer).into()) + b.offset;
                Slot {
                    page: b.page,
                    index,
                    var,
                }
            }
        }
    }
    pub fn bind(&mut self, var: u32, pointer: Slot, offset: u32, page: u32) -> bool {
        if page == 0
            || page as usize >= PAGES
            || offset as usize >= self.pages[page as usize].value.len()
        {
            return false;
        }
        match self.bound.get_mut(var as usize) {
            Some(b) => {
                *b = Some(Binding {
                    pointer,
                    page: page as u16,
                    offset,
                });
                true
            }
            None => false,
        }
    }
    pub fn unbind(&mut self, var: u32) {
        if let Some(b) = self.bound.get_mut(var as usize) {
            *b = None;
        }
    }
    pub fn allocate(&mut self, page: usize, size: usize, save: bool) -> bool {
        if page >= PAGES || size == 0 || size > 65536 {
            return false;
        }
        if page != 0 {
            self.pages[page].value.resize(size, 0);
        }
        self.pages[page].save = save;
        true
    }
    pub fn page_status(&self, page: usize) -> (bool, u16) {
        match page {
            0 => (false, 1),
            _ => match self.pages.get(page) {
                Some(p) => (!p.value.is_empty(), p.value.len() as u16),
                None => (false, 0),
            },
        }
    }

    pub fn string_count(&self) -> usize {
        self.strings.len()
    }
    pub fn resize_strings(&mut self, max_index: usize) {
        self.strings
            .resize((max_index + 1).min(MAX_STRINGS), Vec::new());
    }
    pub fn text(&self, no: usize) -> &[u8] {
        self.strings.get(no).map_or(&[], Vec::as_slice)
    }
    pub fn set_text(&mut self, no: usize, text: impl Into<Vec<u8>>) {
        if let Some(s) = self.strings.get_mut(no) {
            *s = text.into();
        }
    }
    pub fn append_text(&mut self, no: usize, text: &[u8]) {
        if let Some(s) = self.strings.get_mut(no) {
            s.extend_from_slice(text);
        }
    }
    pub fn text_len(&self, no: usize) -> usize {
        self.count_chars(self.text(no))
    }
    pub fn count_chars(&self, mut s: &[u8]) -> usize {
        let mut n = 0;
        while !s.is_empty() {
            s = &s[char_len(s, self.encoding)..];
            n += 1;
        }
        n
    }
    /// Copy `len` characters. The target ends after them, as the original does.
    pub fn copy_text(
        &mut self,
        dst: usize,
        dst_pos: usize,
        src: usize,
        src_pos: usize,
        len: usize,
    ) {
        let e = self.encoding;
        let from = &self.text(src)[advance(self.text(src), src_pos, e)..];
        let part = from[..advance(from, len, e)].to_vec();
        if let Some(s) = self.strings.get_mut(dst) {
            let at = advance(s, dst_pos, e);
            s.truncate(at);
            s.extend(part);
        }
    }
    pub fn find_text(&self, no: usize, start: usize, needle: &[u8]) -> Option<usize> {
        if needle.is_empty() {
            return Some(0);
        }
        let s = self.text(no);
        let s = &s[advance(s, start, self.encoding)..];
        let at = find_bytes(s, needle)?;
        Some(self.count_chars(&s[..at]))
    }
    pub fn text_from_vars(&mut self, no: usize, from: Slot) {
        let mut out = Vec::new();
        for &v in self.tail(from) {
            match v {
                0 => break,
                1..=255 => out.push(v as u8),
                _ => out.extend(v.to_le_bytes()),
            }
        }
        self.set_text(no, out);
    }
    /// Number of values written, including the terminator.
    pub fn text_to_vars(&mut self, no: usize, to: Slot) -> usize {
        let s = self.text(no);
        let (mut out, mut i) = (Vec::with_capacity(s.len() + 1), 0);
        while i < s.len() {
            let mut v = u16::from(s[i]);
            if is_lead(s[i]) && i + 1 < s.len() {
                i += 1;
                v |= u16::from(s[i]) << 8;
            }
            out.push(v);
            i += 1;
        }
        out.push(0);
        self.copy_in(to, &out);
        out.len()
    }
    /// 0 past the end, 1 for a one-byte character, 2 for a two-byte one.
    pub fn char_type(&self, no: usize, pos: usize) -> u16 {
        let s = self.text(no);
        let mut at = 0;
        for _ in 0..pos {
            match s.get(at) {
                Some(&c) => at += 1 + usize::from(is_lead(c)),
                None => return 0,
            }
        }
        s.get(at).map_or(0, |&c| 1 + u16::from(is_lead(c)))
    }
    pub fn replace_text(&mut self, no: usize, pattern: usize, with: usize) {
        let pattern = self.text(pattern).to_vec();
        if pattern.is_empty() {
            return;
        }
        let with = self.text(with).to_vec();
        let (mut out, mut s) = (Vec::new(), self.text(no));
        while let Some(at) = find_bytes(s, &pattern) {
            out.extend_from_slice(&s[..at]);
            out.extend_from_slice(&with);
            s = &s[at + pattern.len()..];
        }
        out.extend_from_slice(s);
        self.set_text(no, out);
    }
}
