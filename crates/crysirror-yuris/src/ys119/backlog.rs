// SPDX-License-Identifier: MPL-2.0
//! The backlog: the engine's 128-entry ring of finished text lines and
//! native mode 10 (row 226 frame and arrows, text layer 227,1).
//!
//! RETURNCODE copies the queue bytes and kinds (at most 510 bytes) into
//! slot `write` and advances it (`sub_439D54`). The typewriter counts its
//! line breaks into `wraps[write]`, resetting it whenever it starts a new
//! queue; since the line is appended before it is typed, `wraps[i]` holds
//! the height of entry `i - 1`. The screen (`sub_42BCCC`) walks back from
//! `write - scroll` summing those heights from y 320 until it passes y 80,
//! then draws forward to `write` in 20 px glyphs (18/9 px advance, 21 px
//! lines, 36 px between entries) on a 520×480 layer clipped to rows
//! 40..430.
use super::{
    gfx::{Glyph, Layer, Picture},
    text::{HANG, OPEN},
    vm::Machine,
};
use anyhow::{Result, bail};
use crysirror_core::service::HostServices;

const SLOTS: usize = 128;
const ENTRY: usize = 512;
/// The text layer's size and the rows its mask leaves visible.
const PAGE: (i32, i32) = (520, 480);
const VISIBLE: (i32, i32) = (40, 430);
/// `dword_481D10..1C`: prev and next arrow origins.
const PREV: (i32, i32) = (584, 9);
const NEXT: (i32, i32) = (584, 436);

pub(super) struct Ring {
    bytes: Vec<u8>,
    kinds: Vec<u8>,
    /// `byte_571980`.
    pub wraps: [u8; SLOTS],
    /// `dword_6FC540` and `dword_73C560`.
    pub write: usize,
    pub count: usize,
    /// `dword_574510`: entries scrolled back.
    pub scroll: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Self { bytes: vec![0; SLOTS * ENTRY], kinds: vec![0; SLOTS * ENTRY], wraps: [0; SLOTS], write: 0, count: 0, scroll: 0 }
    }
}

impl Ring {
    /// Append a finished line from the queue's byte and kind arrays.
    pub fn append(&mut self, bytes: &[u8], kinds: &[u8]) {
        // A double-byte glyph's second byte has kind 0, so walk the glyphs.
        let mut n = 0;
        while n < kinds.len() && kinds[n] != 0 {
            n += if kinds[n] == 2 { 2 } else { 1 };
        }
        let n = n.min(510).min(bytes.len());
        let at = self.write * ENTRY;
        self.bytes[at..at + ENTRY].fill(0);
        self.kinds[at..at + ENTRY].fill(0);
        self.bytes[at..at + n].copy_from_slice(&bytes[..n]);
        self.kinds[at..at + n].copy_from_slice(&kinds[..n]);
        if self.count < SLOTS {
            self.count += 1;
        }
        self.write = (self.write + 1) % SLOTS;
    }
    /// Drop the text; a load keeps the count and line heights.
    pub fn clear(&mut self, keep_count: bool) {
        self.bytes.fill(0);
        self.kinds.fill(0);
        self.write = 0;
        if !keep_count {
            self.count = 0;
        }
    }
    /// `sub_42BCCC`: the glyphs for the current scroll position.
    pub fn layout(&self) -> Vec<Glyph> {
        let mut y = 320;
        let mut left = self.count as i32;
        let mut i = (self.write + SLOTS - self.scroll % SLOTS) % SLOTS;
        loop {
            y -= match self.wraps[i] {
                0 => 37,
                1 => 58,
                2 => 79,
                3 => 100,
                _ => 0,
            };
            i = (i + SLOTS - 1) % SLOTS;
            left -= 1;
            if left <= 0 || y < 80 {
                break;
            }
        }
        let mut out = Vec::new();
        loop {
            if !self.entry(i, &mut y, &mut out) {
                return out;
            }
            i = (i + 1) % SLOTS;
            if i == self.write {
                return out;
            }
            y += 36;
            if y + 22 >= PAGE.1 {
                return out;
            }
        }
    }

    /// Lay out one entry from pen y; false stops the whole page.
    fn entry(&self, i: usize, y: &mut i32, out: &mut Vec<Glyph>) -> bool {
        let at = i * ENTRY;
        let (bytes, kinds) = (&self.bytes[at..at + ENTRY], &self.kinds[at..at + ENTRY]);
        let ch = |k: usize| -> char {
            let n = if kinds[k] == 2 { 2 } else { 1 };
            let (s, _, _) = encoding_rs::SHIFT_JIS.decode(&bytes[k..(k + n).min(ENTRY)]);
            s.chars().next().unwrap_or(' ')
        };
        let mut x = 0;
        let mut k = 0;
        let put = |x: &mut i32, y: i32, k: &mut usize, out: &mut Vec<Glyph>| {
            let wide = kinds[*k] == 2;
            out.push(Glyph { ch: ch(*k), x: *x, y, size: 20, color: 0xFF_FFFF });
            *x += if wide { 18 } else { 9 };
            *k += if wide { 2 } else { 1 };
        };
        // A line break; false when the page is full (the entry ends).
        let newline = |x: &mut i32, y: &mut i32| {
            *x = 0;
            *y += 21;
            *y + 22 < PAGE.1
        };
        while k < ENTRY && kinds[k] != 0 {
            let kind = kinds[k];
            if x + 22 < PAGE.0 {
                if x + 42 < PAGE.0 {
                    if x + 62 >= PAGE.0 && kind == 2 {
                        let c = ch(k);
                        if c == '！' && kinds.get(k + 2) == Some(&2) && ch(k + 2) == '？' {
                            put(&mut x, *y, &mut k, out);
                            put(&mut x, *y, &mut k, out);
                            continue;
                        }
                        if OPEN.contains(&c) && !newline(&mut x, y) {
                            return true;
                        }
                    }
                } else {
                    if kind == 2 && HANG.contains(&ch(k)) {
                        put(&mut x, *y, &mut k, out);
                        continue;
                    }
                    if !newline(&mut x, y) {
                        return true;
                    }
                }
            } else if !newline(&mut x, y) {
                return true;
            }
            match kind {
                9 => {
                    x = 0;
                    *y += 21;
                    if *y + 20 >= PAGE.1 {
                        return false;
                    }
                    k += 1;
                }
                1 | 2 => put(&mut x, *y, &mut k, out),
                _ => return false,
            }
        }
        true
    }
}

impl Machine {
    fn backlog_draw(&mut self) {
        let glyphs = self.backlog.layout();
        if let Some(l) = self.grid.layers.get_mut(&(227, 1)) {
            l.glyphs = glyphs;
        }
        self.redraw = true;
    }

    /// Mode 10.
    pub(super) fn backlog_screen(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let row = 226;
        let speed = self.speed();
        let (step, frames) = match speed {
            1 => (64, 4),
            2 => (128, 2),
            _ => (256, 1),
        };
        match self.native_state {
            0 => {
                self.ui.hover = [false; 16];
                let f = |n: &str| format!("cg\\tip\\backlog\\{n}.bmp");
                self.ui_load(host, &f("dialog"), row, 10)?;
                self.ui_load(host, &f("dialog_m"), row, 11)?;
                self.ui_button(row, 10, 11, (1, 0));
                self.ui_alpha(row, 11, 0);
                for (base, at, name) in [(20u16, PREV, "prev"), (30, NEXT, "next")] {
                    self.ui_load(host, &f(&format!("{name}_off")), row, base)?;
                    self.ui_load(host, &f(&format!("{name}_on")), row, base + 1)?;
                    self.ui_load(host, &f(&format!("{name}_off_m")), row, base + 2)?;
                    self.ui_load(host, &f(&format!("{name}_on_m")), row, base + 3)?;
                    self.ui_button(row, base, base + 2, at);
                    self.ui_button(row, base + 1, base + 3, at);
                    // The hit maps: only the off map is placed (`S226_22`).
                    if let Some(l) = self.layer(row, base + 2) {
                        (l.x, l.y, l.alpha) = (at.0, at.1, 0);
                    }
                    self.ui_alpha(row, base + 3, 0);
                }
                let mut t = Layer::new(Picture::Black, [PAGE.0, PAGE.1]);
                t.kind = 2;
                t.shadow = 1;
                t.cell = (20, 20);
                (t.x, t.y) = (50, 0);
                t.clip = Some([0, VISIBLE.0, PAGE.0, VISIBLE.1 - VISIBLE.0]);
                self.grid.insert((227, 1), t)?;
                self.backlog.scroll = 0;
                self.backlog_draw();
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 | 2 => {
                if self.native_state == 1 {
                    self.ui.frames = 0;
                    self.native_state = 2;
                }
                self.ui.frames += 1;
                for c in [10, 20, 30] {
                    self.ui_fade(row, c, step);
                }
                if self.ui.frames == frames {
                    self.ui.frames = 0;
                    self.native_state = 3;
                }
            }
            3 => {
                self.ui.frames = 0;
                self.native_state = 4;
            }
            4 => self.backlog_input(host)?,
            5 => {
                self.ui.frames += 1;
                for c in [10, 20, 30] {
                    self.ui_fade(row, c, -step);
                }
                if self.ui.frames == frames {
                    self.ui_del_row(row);
                    self.grid.layers.remove(&(227, 1));
                    self.ui.frames = 0;
                    self.ui.from = 10;
                    if self.var(1040, 0) == 1 {
                        (self.native, self.native_state) = (5, 3);
                    } else {
                        (self.native, self.native_state) = (0, 0);
                    }
                }
            }
            s => bail!("YSTB 119 backlog state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    fn backlog_input(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let row = 226;
        let (left, right) = self.clicked();
        let (mut prev, mut next) = (false, false);
        match self.wheel() {
            1 => prev = true,
            -1 => next = true,
            _ => {
                for (i, base) in [(0usize, 20u16), (1, 30)] {
                    let on = self.ui_hit(host, row, base + 2)? == Some(0);
                    if on != self.ui.hover[i] {
                        self.ui.hover[i] = on;
                        self.ui_alpha(row, base, if on { 0 } else { 256 });
                        self.ui_alpha(row, base + 1, if on { 256 } else { 0 });
                    }
                    if on && left {
                        if i == 0 {
                            prev = true;
                        } else {
                            next = true;
                        }
                    }
                }
            }
        }
        let mut close = false;
        if !prev && !next {
            // A click elsewhere or the decide key closes the log.
            let decide = self.pad_edge(4);
            close = left || decide;
        }
        if right || self.pad_edge(5) {
            close = true;
        }
        let ring = &mut self.backlog;
        if prev && ring.scroll < 127 {
            if ring.count >= 128 || ring.scroll + 1 < ring.count {
                ring.scroll += 1;
                self.backlog_draw();
            } else {
                return Ok(());
            }
        }
        if next {
            if self.backlog.scroll == 0 {
                self.ui.frames = 0;
                self.native_state = 5;
            } else {
                self.backlog.scroll -= 1;
                self.backlog_draw();
            }
        }
        if close {
            self.ui.frames = 0;
            self.native_state = 5;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str) -> (Vec<u8>, Vec<u8>) {
        let (mut bytes, mut kinds) = (vec![], vec![]);
        for ch in s.chars() {
            let text = ch.to_string();
            let (b, _, _) = encoding_rs::SHIFT_JIS.encode(&text);
            kinds.push(if b.len() == 2 { 2 } else { 1 });
            if b.len() == 2 {
                kinds.push(0);
            }
            bytes.extend(b.iter());
        }
        (bytes, kinds)
    }

    #[test]
    fn pages_end_above_the_current_line() {
        let mut r = Ring::default();
        let (b, k) = line("abc");
        r.append(&b, &k);
        r.append(&b, &k);
        // Two single-line entries: the walk counts wraps[2], wraps[1]
        // (37 each) from y 320 and then stops on the count.
        let g = r.layout();
        let ys: Vec<i32> = g.iter().map(|g| g.y).collect();
        assert_eq!(g.len(), 6);
        assert_eq!(ys[0], 320 - 74);
        assert_eq!(ys[3], 320 - 74 + 36);
        assert_eq!((g[1].x, g[2].x), (9, 18));
    }
}
