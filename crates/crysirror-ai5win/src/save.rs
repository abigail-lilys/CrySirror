//! Saves. A file holds the 16 bit area as it is.

use crate::engine::{Engine, Params, R};
use crate::memory::LOW;

/// Name of the file of a save.
pub(crate) fn file(no: u32) -> String {
    format!("FLAG{no:02}")
}

impl Engine {
    /// A file as it is now. The installation may bring one of its own.
    pub(crate) fn read_save(&self, name: &str) -> Option<Vec<u8>> {
        if let Some(d) = self.store.load(name) {
            return Some(d);
        }
        let own = self.files.loose(name);
        let own = own.or_else(|| self.files.loose(&format!("save/{name}")));
        own.map(|d| d.to_vec())
    }
    pub(crate) fn save_or_empty(&self, name: &str) -> Vec<u8> {
        let empty = || vec![0; self.p.layout.size];
        self.read_save(name).unwrap_or_else(empty)
    }
    pub(crate) fn write_save(&self, name: &str, data: &[u8]) {
        if !self.store.save(name, data) {
            self.note(format!("{name} could not be written"));
        }
    }
    /// Put a part into a save. The rest stays.
    pub(crate) fn write_part(&self, name: &str, at: usize, part: &[u8]) {
        let mut data = self.save_or_empty(name);
        if data.len() < at + part.len() {
            data.resize(at + part.len(), 0);
        }
        data[at..at + part.len()].copy_from_slice(part);
        self.write_save(name, &data);
    }
    /// A part of a save. None when the file is too short for it.
    pub(crate) fn read_part(&self, name: &str, at: usize, size: usize) -> Option<Vec<u8>> {
        let part = self
            .save_or_empty(name)
            .get(at..at + size)
            .map(<[u8]>::to_vec);
        if part.is_none() {
            self.note(format!("{name} is too short"));
        }
        part
    }
    fn low(&self, at: usize) -> Vec<u8> {
        self.m.raw[at..self.p.layout.size.min(LOW)].to_vec()
    }

    /// Go on from a save: its variables, and its script from the start. False
    /// when that is not possible.
    pub(crate) fn resume(&mut self, name: &str) -> R<bool> {
        let size = self.p.layout.size;
        let Some(mut data) = self.read_save(name) else {
            self.note(format!("{name} is not there"));
            return Ok(false);
        };
        data.resize(size, 0);
        let script: Vec<u8> = data
            .iter()
            .copied()
            .take(self.p.layout.name - 1)
            .take_while(|&b| b != 0)
            .collect();
        if !self.files.has_script(&script) {
            self.note(format!("{name} has no script to go on with"));
            return Ok(false);
        }
        self.m.put(0, &data);
        crate::games::restore(self);
        self.load_script(&script)?;
        self.leave();
        Ok(true)
    }
    pub(crate) fn save_all(&self, name: &str) {
        self.write_part(name, 0, &self.low(0));
    }
    /// Everything but the name of the script.
    pub(crate) fn load_rest(&mut self, name: &str) {
        let at = self.p.layout.flags;
        if let Some(d) = self.read_part(name, at, self.p.layout.size - at) {
            self.m.put(at, &d);
            crate::games::restore(self);
        }
    }
    pub(crate) fn save_rest(&self, name: &str) {
        let at = self.p.layout.flags;
        self.write_part(name, at, &self.low(at));
    }
    pub(crate) fn load_flags(&mut self, name: &str) {
        self.load_flag_range(name, 0, self.p.layout.flag_count.wrapping_sub(1));
    }
    pub(crate) fn save_flags(&self, name: &str) {
        self.save_flag_range(name, 0, self.p.layout.flag_count.wrapping_sub(1));
    }
    /// Flags from one to another one, both included.
    fn range(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let l = &self.p.layout;
        if from > to || from >= l.flag_count {
            self.note("a save has a wrong range of flags");
            return None;
        }
        Some((l.flags + from, to.min(l.flag_count - 1) + 1 - from))
    }
    pub(crate) fn load_flag_range(&mut self, name: &str, from: usize, to: usize) {
        if let Some((at, size)) = self.range(from, to)
            && let Some(d) = self.read_part(name, at, size)
        {
            self.m.put(at, &d);
        }
    }
    pub(crate) fn save_flag_range(&self, name: &str, from: usize, to: usize) {
        if let Some((at, size)) = self.range(from, to) {
            self.write_part(name, at, &self.m.raw[at..at + size]);
        }
    }
    /// Add the flags that are set to those of the save.
    pub(crate) fn join_flags(&self, name: &str) {
        let l = self.p.layout;
        let mut old = self.save_or_empty(name);
        old.resize(old.len().max(l.flags + l.flag_count), 0);
        let own = &self.m.raw[l.flags..][..l.flag_count];
        let both: Vec<u8> = old[l.flags..].iter().zip(own).map(|(a, b)| a | b).collect();
        self.write_part(name, l.flags, &both);
    }
    /// A free part of the variables, by its first byte and its size.
    pub(crate) fn load_heap(&mut self, name: &str, p: &Params) {
        if let Some((at, size)) = self.heap_part(p)
            && let Some(d) = self.read_part(name, at, size)
        {
            self.m.put(at, &d);
        }
    }
    pub(crate) fn save_heap(&self, name: &str, p: &Params) {
        if let Some((at, size)) = self.heap_part(p) {
            self.write_part(name, at, &self.m.raw[at..at + size]);
        }
    }
    fn heap_part(&self, p: &Params) -> Option<(usize, usize)> {
        let (l, from, size) = (&self.p.layout, p.u(2), p.u(3));
        let fits = size > 0
            && from
                .checked_add(size)
                .is_some_and(|end| l.heap + end <= l.size);
        if !fits {
            self.note("a save names a part that is not there");
        }
        fits.then_some((l.heap + from, size))
    }
    pub(crate) fn copy_save(&self, from: &str, to: &str) {
        if let Some(d) = self.read_part(from, 0, self.p.layout.size) {
            self.write_part(to, 0, &d);
        }
    }
    pub(crate) fn set_save_script(&self, name: &str, script: &[u8]) {
        self.write_part(name, 0, &[script, &[0]].concat());
    }
    /// Words that are named by letters.
    pub(crate) fn load_words(&mut self, name: &str, letters: &[u8]) {
        let at = self.p.layout.words;
        let Some(d) = self.read_part(name, at, 52) else {
            return;
        };
        for i in letters.iter().map(|l| usize::from(l.wrapping_sub(b'A'))) {
            if i >= 26 {
                return self.note("a save names an unknown variable");
            }
            self.m
                .set_word(i, u16::from_le_bytes([d[i * 2], d[i * 2 + 1]]).into());
        }
    }

    /// The save calls that all AI5WIN titles share. False when the number is
    /// another one.
    pub(crate) fn common_save(&mut self, p: &Params) -> R<bool> {
        let name = file(p.n(1));
        match p.n(0) {
            0 => {
                self.resume(&name)?;
            }
            1 => self.save_all(&name),
            2 => self.load_rest(&name),
            3 => self.save_rest(&name),
            4 => self.load_flags(&name),
            5 => self.save_flags(&name),
            6 => self.join_flags(&name),
            7 => self.load_flag_range(&name, p.u(2), p.u(3)),
            8 => self.save_flag_range(&name, p.u(2), p.u(3)),
            9 => self.copy_save(&name, &file(p.n(2))),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
