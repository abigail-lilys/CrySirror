// SPDX-License-Identifier: MPL-2.0
//! The engine's single text queue and its typewriter (`sub_429910`).
//!
//! WORD appends CP932 characters (kind 1 single byte, 2 double byte) with
//! the active layer's color, cell size and the current per-glyph wait; a
//! RETURN record (kind 9) breaks the line. The typewriter draws queued
//! glyphs into the active text layer as their waits elapse, or all at once
//! while skipping. A single-byte glyph advances `w/2 - 1`, a double-byte
//! glyph `w - 2`, and a line `h + 3`. Before drawing at pen x:
//!
//! * `x + w + 2 >= width`: break the line first;
//! * else `x + 2w + 2 >= width` (final cell): break unless the glyph is
//!   closing punctuation or a small kana, which hangs;
//! * else `x + 3w + 2 >= width`: `！？` is drawn as a pair and an opening
//!   bracket breaks the line.
//!
//! A break whose next line would not fit the layer height discards the
//! rest of the queue.
use super::gfx::{Glyph, Layer};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Queued {
    pub kind: u8,
    pub ch: char,
    pub color: u32,
    pub w: u8,
    pub h: u8,
    pub wait: u16,
}

/// `byte_8B4300..byte_8B4354`.
pub(super) const HANG: &[char] = &[
    '）', '」', '、', '。', 'ッ', 'ョ', 'ュ', 'ャ', 'ォ', 'ェ', 'ゥ', 'ィ', 'ァ', 'っ', 'ょ', 'ゅ', 'ゃ', 'ぉ',
    'ぇ', 'ぅ', 'ぃ', 'ぁ',
];
/// `byte_8B4360..byte_8B4368`.
pub(super) const OPEN: &[char] = &['（', '『', '「'];

#[derive(Default)]
pub(super) struct Text {
    pub queue: Vec<Queued>,
    pub read: usize,
    /// `dword_487370`: time the last glyph became due; 0 restarts the clock.
    pub last_ms: u64,
    /// Lines broken since the page began (`byte_571980`).
    pub lines: usize,
}
impl Text {
    pub fn pending(&self) -> bool {
        self.read < self.queue.len()
    }
    pub fn clear(&mut self, layer: &mut Layer, margin: (i32, i32)) {
        self.queue.clear();
        self.read = 0;
        self.lines = 0;
        layer.glyphs.clear();
        layer.pen = margin;
    }
    /// Break the line at `h`; false when the queue was discarded.
    fn newline(&mut self, layer: &mut Layer, h: u8, margin: i32) -> bool {
        layer.pen.0 = margin;
        layer.pen.1 += i32::from(h) + 3;
        let next = self.queue.get(self.read + 1).map_or(h, |q| q.h);
        if layer.pen.1 + i32::from(next) + 2 >= layer.h {
            self.read = self.queue.len();
            return false;
        }
        self.lines += 1;
        true
    }
    fn draw(&mut self, layer: &mut Layer, q: Queued) {
        layer.glyphs.push(Glyph { ch: q.ch, x: layer.pen.0, y: layer.pen.1, size: q.h, color: q.color });
        layer.pen.0 += if q.kind == 2 { i32::from(q.w) - 2 } else { (i32::from(q.w) >> 1) - 1 };
        self.read += 1;
    }
    /// One engine tick. Returns whether the layer changed.
    pub fn tick(&mut self, layer: &mut Layer, now: u64, instant: bool, margin: i32) -> bool {
        let mut drew = false;
        if self.read == 0 {
            self.lines = 0;
        }
        while let Some(&q) = self.queue.get(self.read) {
            if !instant {
                if self.read == 0 {
                    self.last_ms = now;
                } else if self.last_ms != 0 {
                    let wait = u64::from(q.wait);
                    if wait > now.saturating_sub(self.last_ms) {
                        return drew;
                    }
                    self.last_ms += wait;
                } else if q.kind != 9 {
                    self.last_ms = now;
                }
            }
            drew = true;
            let (x, w) = (layer.pen.0, i32::from(q.w));
            if q.kind == 9 {
                if !self.newline(layer, q.h, margin) {
                    return true;
                }
                self.read += 1;
                continue;
            }
            if x + w + 2 >= layer.w {
                if !self.newline(layer, q.h, margin) {
                    return true;
                }
            } else if x + 2 * w + 2 >= layer.w {
                if !(q.kind == 2 && HANG.contains(&q.ch)) && !self.newline(layer, q.h, margin) {
                    return true;
                }
            } else if x + 3 * w + 2 >= layer.w && q.kind == 2 {
                let next = self.queue.get(self.read + 1).copied();
                if q.ch == '！' && next.is_some_and(|n| n.kind == 2 && n.ch == '？') {
                    self.draw(layer, q);
                    self.draw(layer, next.unwrap());
                    continue;
                }
                if OPEN.contains(&q.ch) && !self.newline(layer, q.h, margin) {
                    return true;
                }
            }
            self.draw(layer, q);
        }
        drew
    }
}

#[cfg(test)]
mod tests {
    use super::super::gfx::{Layer, Picture};
    use super::*;

    fn q(ch: char) -> Queued {
        Queued { kind: if ch.is_ascii() { 1 } else { 2 }, ch, color: 0xFFFFFF, w: 22, h: 22, wait: 0 }
    }
    #[test]
    fn glyphs_advance_wrap_and_hang_like_the_engine() {
        let mut l = Layer::new(Picture::Black, [100, 100]);
        l.pen = (0, 2);
        let mut t = Text::default();
        t.queue.extend("あいうえ。".chars().map(q));
        assert!(t.tick(&mut l, 1, true, 0));
        // 20 px per double-byte cell: あ0 い20 う40; え wraps (60+44+2 >= 100),
        // and the final-cell 。 hangs after it on the second line.
        let xy: Vec<_> = l.glyphs.iter().map(|g| (g.ch, g.x, g.y)).collect();
        assert_eq!(xy, [('あ', 0, 2), ('い', 20, 2), ('う', 40, 2), ('え', 0, 27), ('。', 20, 27)]);
        // A queue that no longer fits is discarded.
        t.queue.extend("かきくけこさしすせそ".chars().map(q));
        t.tick(&mut l, 2, true, 0);
        assert!(!t.pending());
        assert!(l.glyphs.len() < 15);
    }
    #[test]
    fn waits_pace_glyphs_from_the_first() {
        let mut l = Layer::new(Picture::Black, [640, 480]);
        let mut t = Text::default();
        t.queue.extend("ab".chars().map(|c| Queued { wait: 30, ..q(c) }));
        assert!(t.tick(&mut l, 100, false, 0));
        assert_eq!(l.glyphs.len(), 1);
        assert!(!t.tick(&mut l, 120, false, 0));
        assert!(t.tick(&mut l, 130, false, 0));
        assert_eq!(l.glyphs[1].x, 10);
    }
}
