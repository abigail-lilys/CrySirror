//! Scenario pages, the call stack, and the expression machine.

use std::sync::Arc;

use crate::engine::{Engine, R, Stop};
use crate::io::Kind;
use crate::vars::Slot;

const NEAR: u8 = 0xee;
const FAR: u8 = 0xff;
const VARIABLE: u8 = 0xdd;
pub(crate) const COLOR: u8 = 0xcc;
pub(crate) const SIZE: u8 = 0xbb;
pub(crate) const PLACE: u8 = 0xaa;

/// The current page, the read position and the tagged byte stack.
#[derive(Default)]
pub struct Script {
    pub code: Arc<[u8]>,
    pub page: usize,
    pub index: usize,
    /// Pages of System 3.8 and later start with this tag.
    pub is_s380: bool,
    pub stack: Vec<u8>,
    table: Arc<[u8]>,
    table_at: usize,
}

/// One undone stack entry.
enum Entry {
    Near(usize),
    Far(usize, usize),
    Other,
}

#[derive(Default)]
pub(crate) struct StackInfo {
    pub page_calls: u16,
    pub label_calls: u16,
    pub var_pushes: u16,
    pub label_calls_after_page_call: u16,
    pub var_pushes_after_call: u16,
}

pub(crate) fn le16(d: &[u8], at: usize) -> u16 {
    d.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
pub(crate) fn le32(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl Script {
    fn frame_len(tag: u8) -> Option<usize> {
        Some(match tag {
            NEAR => 5,
            FAR | VARIABLE => 7,
            COLOR => 3,
            SIZE => 6,
            PLACE => 9,
            _ => return None,
        })
    }
    /// Entries from the top of the stack: tag and payload.
    fn entries(&self) -> impl Iterator<Item = (u8, &[u8])> {
        let mut end = self.stack.len();
        std::iter::from_fn(move || {
            let tag = *self.stack.get(end.checked_sub(1)?)?;
            let len = Self::frame_len(tag)?;
            let start = end.checked_sub(len)?;
            let body = &self.stack[start..end - 1];
            end = start;
            Some((tag, body))
        })
    }
    pub(crate) fn stack_is_complete(&self) -> bool {
        self.entries().map(|(_, body)| body.len() + 1).sum::<usize>() == self.stack.len()
    }
    pub(crate) fn info(&self) -> StackInfo {
        let mut i = StackInfo::default();
        for (tag, _) in self.entries() {
            match tag {
                NEAR => {
                    i.label_calls += 1;
                    if i.page_calls == 0 {
                        i.label_calls_after_page_call += 1;
                    }
                }
                FAR => i.page_calls += 1,
                VARIABLE => {
                    i.var_pushes += 1;
                    if i.page_calls + i.label_calls == 0 {
                        i.var_pushes_after_call += 1;
                    }
                }
                _ => {}
            }
        }
        i
    }
    /// Calls and pushed variables per frame, for the System 3.8 save footer.
    pub(crate) fn call_counts(&self) -> Vec<u32> {
        let (mut out, mut vars, mut labels) = (Vec::new(), None, None);
        for (tag, _) in self.entries() {
            match tag {
                NEAR => {
                    if let Some(i) = labels {
                        out[i] += 1;
                    }
                    vars = Some(out.len());
                    out.push(0u32);
                }
                FAR => {
                    vars = Some(out.len());
                    labels = Some(out.len() + 1);
                    out.extend([0, 0]);
                }
                VARIABLE => {
                    if let Some(i) = vars {
                        out[i] += 1;
                    }
                }
                _ => {}
            }
        }
        out.reverse();
        out
    }
    fn push(&mut self, parts: &[&[u8]], tag: u8) {
        for p in parts {
            self.stack.extend_from_slice(p);
        }
        self.stack.push(tag);
    }
    pub(crate) fn push_near(&mut self, index: usize) {
        self.push(&[&(index as u32).to_le_bytes()], NEAR);
    }
    pub(crate) fn push_far(&mut self, page: usize, index: usize) {
        self.push(
            &[
                &(page as u16 + 1).to_le_bytes(),
                &(index as u32).to_le_bytes(),
            ],
            FAR,
        );
    }
    pub(crate) fn push_color(&mut self, kind: u8, color: u8) {
        self.push(&[&[kind, color]], COLOR);
    }
    pub(crate) fn push_size(&mut self, kind: u8, size: i32) {
        self.push(&[&[kind], &size.to_le_bytes()], SIZE);
    }
    pub(crate) fn push_place(&mut self, x: i32, y: i32) {
        self.push(&[&x.to_le_bytes(), &y.to_le_bytes()], PLACE);
    }
    fn push_variable(&mut self, index: u32, page: u16, value: u16) {
        self.push(
            &[
                &(index as u16).to_le_bytes(),
                &page.to_le_bytes(),
                &value.to_le_bytes(),
            ],
            VARIABLE,
        );
    }

    /// The structured stack layout used by the "XSYS35" save format.
    pub(crate) fn stack_words(&self) -> Vec<i32> {
        let mut frames: Vec<Vec<i32>> = Vec::new();
        for (tag, b) in self.entries() {
            let w = |at| i32::from(le16(b, at));
            let d = |at| le32(b, at) as i32;
            match tag {
                FAR => frames.push(vec![d(2), w(0) - 1, 2, 2]),
                NEAR => frames.push(vec![d(0), 1, 1]),
                VARIABLE => {
                    let (index, page, value) = (w(0), w(2), w(4));
                    if let Some(f) = frames.last_mut() {
                        let n = f.len();
                        if f[n - 1] == 3 && f[n - 3] == page && f[n - 4] == index + 1 {
                            // Values come first, then base, page, length, tag.
                            f[n - 4] = index;
                            f[n - 2] += 1;
                            f.insert(n - 4, value);
                            continue;
                        }
                    }
                    frames.push(vec![value, index, page, 3, 3]);
                }
                COLOR => frames.push(vec![b[1].into(), b[0].into(), 1, 3, 4]),
                SIZE => frames.push(vec![d(1), b[0].into(), 2, 3, 4]),
                _ => frames.push(vec![d(4), d(0), 3, 3, 4]),
            }
        }
        frames.into_iter().rev().flatten().collect()
    }

    pub(crate) fn set_stack_words(&mut self, words: &[i32]) -> R {
        let bad = || Stop::Fault("broken stack in save data".into());
        let mut frames = Vec::new();
        let mut end = words.len();
        while end > 0 {
            let len = usize::try_from(*words.get(end.wrapping_sub(2)).ok_or_else(bad)?)
                .map_err(|_| bad())?
                + 2;
            let start = end.checked_sub(len).ok_or_else(bad)?;
            frames.push(&words[start..end]);
            end = start;
        }
        self.stack.clear();
        for f in frames.into_iter().rev() {
            let n = f.len();
            match (f[n - 1], n) {
                (1, 3) => self.push_near(f[0] as usize),
                (2, 4) => self.push_far(f[1] as usize, f[0] as usize),
                (3, 5..) => {
                    let count = n - 4;
                    for i in 0..count {
                        self.push_variable(
                            (f[n - 4] + i as i32) as u32,
                            f[n - 3] as u16,
                            f[count - 1 - i] as u16,
                        );
                    }
                }
                (4, 5) => match f[2] {
                    1 => self.push_color(f[1] as u8, f[0] as u8),
                    2 => self.push_size(f[1] as u8, f[0]),
                    3 => self.push_place(f[1], f[0]),
                    _ => return Err(bad()),
                },
                _ => return Err(bad()),
            }
        }
        Ok(())
    }

    // Data table cursor used by '#', F and several 2F commands.

    pub(crate) fn table_rest(&self) -> &[u8] {
        self.table.get(self.table_at..).unwrap_or(&[])
    }
    pub(crate) fn table_move(&mut self, by: usize) {
        self.table_at = self.table_at.saturating_add(by);
    }
}

impl Engine {
    pub(crate) fn place(&self) -> String {
        format!("{:03}:{:05x}", self.sc.page, self.sc.index)
    }
    pub(crate) fn fault<T>(&self, what: impl std::fmt::Display) -> R<T> {
        Err(Stop::Fault(format!("{what} at {}", self.place())))
    }

    pub(crate) fn byte(&mut self) -> R<u8> {
        match self.sc.code.get(self.sc.index) {
            Some(&c) => {
                self.sc.index += 1;
                Ok(c)
            }
            None => self.fault("scenario page ended"),
        }
    }
    pub(crate) fn peek(&self) -> u8 {
        self.sc.code.get(self.sc.index).copied().unwrap_or(0)
    }
    pub(crate) fn word(&mut self) -> R<u16> {
        Ok(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }
    pub(crate) fn addr(&mut self) -> R<usize> {
        Ok(usize::from(self.word()?) | usize::from(self.word()?) << 16)
    }
    /// A string that ends with `end`, in the game's own encoding.
    pub(crate) fn string(&mut self, end: u8) -> R<Vec<u8>> {
        let rest = self.sc.code.get(self.sc.index..).unwrap_or(&[]);
        match rest.iter().position(|&c| c == end) {
            Some(n) => {
                let s = rest[..n].to_vec();
                self.sc.index += n + 1;
                Ok(s)
            }
            None => self.fault("unterminated string"),
        }
    }
    /// A string constant with swapped nibbles.
    pub(crate) fn const_string(&mut self) -> R<Vec<u8>> {
        self.byte()?;
        let mut s = self.string(0)?;
        s.iter_mut().for_each(|c| *c = c.rotate_left(4));
        Ok(s)
    }

    /// Load scenario page `page`. False when the archive has no such page.
    fn load_page(&mut self, page: usize) -> bool {
        match self.files.read(Kind::Scenario, page) {
            Some(code) if code.len() >= 8 => {
                self.sc.code = code;
                self.sc.page = page;
                true
            }
            _ => {
                self.warn(format!("scenario page {} is missing", page + 1));
                false
            }
        }
    }
    pub(crate) fn jump_page(&mut self, page: usize) -> bool {
        let found = self.load_page(page);
        if found {
            self.sc.index = le32(&self.sc.code, 4) as usize;
        }
        found
    }
    fn jump_page_at(&mut self, page: usize, index: usize) -> bool {
        let found = page == self.sc.page && !self.sc.code.is_empty() || self.load_page(page);
        if found {
            self.sc.index = index;
        }
        found
    }
    pub(crate) fn start_script(&mut self) -> R {
        self.sc.stack.clear();
        if !self.jump_page(0) {
            return self.fault("the scenario archive has no first page");
        }
        self.sc.is_s380 = self.sc.code.starts_with(b"S380");
        Ok(())
    }
    pub(crate) fn restore_place(&mut self, page: usize, index: usize) -> R {
        if self.jump_page_at(page, index) {
            Ok(())
        } else {
            self.fault("saved scenario page is missing")
        }
    }
    pub(crate) fn call_near(&mut self, index: usize) {
        self.sc.push_near(self.sc.index);
        self.sc.index = index;
    }
    pub(crate) fn call_page(&mut self, page: usize) -> R {
        self.sc.push_far(self.sc.page, self.sc.index);
        if self.jump_page(page) {
            Ok(())
        } else {
            self.return_far()
        }
    }
    pub(crate) fn call_page_at(&mut self, page: usize, index: usize) -> R {
        self.sc.push_far(self.sc.page, self.sc.index);
        if self.jump_page_at(page, index) {
            Ok(())
        } else {
            self.return_far()
        }
    }
    pub(crate) fn return_near(&mut self) -> R {
        loop {
            match self.pop_entry(true)? {
                Entry::Near(at) => {
                    self.sc.index = at;
                    return Ok(());
                }
                Entry::Far(..) => return self.fault("label return out of a page call"),
                Entry::Other => {}
            }
        }
    }
    pub(crate) fn return_far(&mut self) -> R {
        loop {
            if let Entry::Far(page, at) = self.pop_entry(true)? {
                return self.restore_place(page, at);
            }
        }
    }
    /// Return from the innermost call, but go on at `index`.
    pub(crate) fn return_goto(&mut self, index: usize) -> R {
        loop {
            match self.pop_entry(true)? {
                Entry::Far(page, _) => return self.restore_place(page, index),
                Entry::Near(_) => {
                    self.sc.index = index;
                    return Ok(());
                }
                Entry::Other => {}
            }
        }
    }
    pub(crate) fn clear_stack(&mut self, restore: bool) -> R {
        while restore && !self.sc.stack.is_empty() {
            self.pop_entry(true)?;
        }
        self.sc.stack.clear();
        Ok(())
    }
    pub(crate) fn drop_page_calls(&mut self, mut count: u16) -> R {
        while count > 0 {
            if let Entry::Far(..) = self.pop_entry(true)? {
                count -= 1;
            }
        }
        Ok(())
    }
    pub(crate) fn drop_label_calls(&mut self, mut count: u16) -> R {
        while count > 0 && self.sc.stack.last() != Some(&FAR) {
            if let Entry::Near(_) = self.pop_entry(true)? {
                count -= 1;
            }
        }
        Ok(())
    }
    /// Take the top entry off and undo what it saved.
    fn pop_entry(&mut self, undo: bool) -> R<Entry> {
        let Some(&tag) = self.sc.stack.last() else {
            return self.fault("call stack underflow");
        };
        let Some(start) = Script::frame_len(tag).and_then(|n| self.sc.stack.len().checked_sub(n))
        else {
            return self.fault("broken call stack");
        };
        let b = self.sc.stack.split_off(start);
        Ok(match tag {
            NEAR => Entry::Near(le32(&b, 0) as usize),
            FAR => Entry::Far(
                usize::from(le16(&b, 0)).wrapping_sub(1),
                le32(&b, 2) as usize,
            ),
            _ if !undo => Entry::Other,
            VARIABLE => {
                let slot = Slot {
                    page: le16(&b, 2),
                    index: le16(&b, 0).into(),
                    var: 0,
                };
                self.v.set(slot, le16(&b, 4));
                Entry::Other
            }
            COLOR => {
                self.restore_text_color(b[0], b[1]);
                Entry::Other
            }
            SIZE => {
                self.restore_text_size(b[0], le32(&b, 1) as i32);
                Entry::Other
            }
            _ => {
                let (x, y) = (le32(&b, 0) as i32, le32(&b, 4) as i32);
                self.msg.set_location(x, y);
                Entry::Other
            }
        })
    }
    pub(crate) fn pop_state(&mut self, tag: u8) -> R {
        if self.sc.stack.last() != Some(&tag) {
            self.warn("stack top holds another kind of state");
            return Ok(());
        }
        self.pop_entry(true).map(drop)
    }
    pub(crate) fn push_vars(&mut self, slot: Slot, count: usize) {
        for i in 0..count {
            let s = slot.at(i);
            let value = self.v.get(s);
            self.sc.push_variable(s.index, s.page, value);
        }
    }
    pub(crate) fn pop_vars(&mut self, slot: Slot, count: usize) -> R {
        for i in (0..count).rev() {
            if self.sc.stack.last() != Some(&VARIABLE) {
                return self.fault("stack top is not a pushed variable");
            }
            let at = self.sc.stack.len() - 3;
            let value = le16(&self.sc.stack, at);
            self.pop_entry(false)?;
            self.v.set(slot.at(i), value);
        }
        Ok(())
    }

    pub(crate) fn set_table(&mut self, page: usize, index: usize) -> R {
        let table = if page == self.sc.page {
            Some(self.sc.code.clone())
        } else {
            self.files.read(Kind::Scenario, page)
        };
        match table {
            Some(t) => {
                self.sc.table = t;
                self.sc.table_at = index;
                Ok(())
            }
            None => self.fault("data table page is missing"),
        }
    }

    // Expressions.

    fn variable_from(&mut self, c0: u8) -> R<Slot> {
        let (var, index) = if c0 & 0x40 == 0 {
            (u32::from(c0 & 0x3f), None)
        } else {
            let c1 = self.byte()?;
            if c0 != 0xc0 {
                (u32::from(c0 & 0x3f) << 8 | u32::from(c1), None)
            } else if c1 == 1 {
                let var = u32::from(u16::from_be_bytes([self.byte()?, self.byte()?]));
                (var, Some(u32::from(self.value()? as u16)))
            } else if c1 >= 0x40 {
                (c1.into(), None)
            } else {
                return self.fault(format!("invalid variable reference {c1:02x}"));
            }
        };
        let slot = self.v.resolve(var, index);
        if !self.v.valid(slot) {
            self.warn(format!("variable {var} is out of its array"));
            return Ok(Slot { var, ..Slot::NONE });
        }
        Ok(slot)
    }
    /// A variable without the end mark, as assignments store it.
    pub(crate) fn variable(&mut self) -> R<Slot> {
        let c = self.byte()?;
        self.variable_from(c)
    }
    /// A variable argument.
    pub(crate) fn var(&mut self) -> R<Slot> {
        let slot = self.variable()?;
        if self.byte()? != 0x7f {
            return self.fault("invalid variable expression");
        }
        Ok(slot)
    }
    /// A numeric argument.
    pub(crate) fn value(&mut self) -> R<i32> {
        let mut stack: Vec<u16> = Vec::with_capacity(8);
        loop {
            let c = self.byte()?;
            let op = match c {
                0x7f => break,
                0x74..=0x7e => c,
                0xc0 if matches!(self.peek(), 2..=4) => self.byte()?,
                0x80.. => {
                    let slot = self.variable_from(c)?;
                    stack.push(self.v.get(slot));
                    continue;
                }
                0x40.. => {
                    stack.push(u16::from(c & 0x3f));
                    continue;
                }
                _ => {
                    let low = self.byte()?;
                    if c == 0 && low <= 0x33 {
                        return self.fault("invalid expression");
                    }
                    stack.push(u16::from(c & 0x3f) << 8 | u16::from(low));
                    continue;
                }
            };
            let (Some(r), Some(l)) = (stack.pop(), stack.pop()) else {
                return self.fault("expression operator without operands");
            };
            stack.push(match op {
                0x74 => l & r,
                0x75 => l | r,
                0x76 => l ^ r,
                0x77 => l.saturating_mul(r),
                0x78 => l.checked_div(r).unwrap_or(0),
                0x79 => l.saturating_add(r),
                0x7a => l.saturating_sub(r),
                0x7b => (l == r).into(),
                0x7c => (l < r).into(),
                0x7d => (l > r).into(),
                0x7e => (l != r).into(),
                2 => l.checked_rem(r).unwrap_or(0),
                3 => (l <= r).into(),
                _ => (l >= r).into(),
            });
        }
        if stack.len() != 1 {
            self.warn("expression left an uneven stack");
            return Ok(0);
        }
        Ok(stack[0].into())
    }
    /// Several numeric arguments in a row.
    pub(crate) fn values<const N: usize>(&mut self) -> R<[i32; N]> {
        let mut out = [0; N];
        for v in &mut out {
            *v = self.value()?;
        }
        Ok(out)
    }
    pub(crate) fn vars<const N: usize>(&mut self) -> R<[Slot; N]> {
        let mut out = [Slot::NONE; N];
        for v in &mut out {
            *v = self.var()?;
        }
        Ok(out)
    }
}
