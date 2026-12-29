//! Pictures that appear, vanish or change step by step.

use crate::engine::{Engine, R};
use crate::gfx::{Rect, rect};

/// Which of 4 by 4 pixels each step of a soft edge covers, row by row from
/// the left bit. The edge starts dense and becomes thin.
const EDGE: [[u8; 4]; 12] = [
    [0b1110, 0b1111, 0b1011, 0b1111],
    [0b1110, 0b1111, 0b1010, 0b1111],
    [0b1010, 0b1111, 0b1010, 0b1111],
    [0b1010, 0b1111, 0b1010, 0b0111],
    [0b1010, 0b1111, 0b1010, 0b0101],
    [0b1010, 0b0101, 0b1010, 0b0101],
    [0b1010, 0b0101, 0b1010, 0b0001],
    [0b1010, 0b0100, 0b1010, 0b0000],
    [0b1010, 0b0000, 0b1010, 0b0000],
    [0b1000, 0b0000, 0b1010, 0b0000],
    [0b1000, 0b0000, 0b0010, 0b0000],
    [0b1000, 0b0000, 0b0000, 0b0000],
];
/// Steps in the order of the edge. Two of them are twice as long.
const ORDER: [usize; 14] = [0, 1, 2, 2, 3, 4, 5, 5, 6, 7, 8, 9, 10, 11];
/// Width of the edge in pixels.
const WIDE: i32 = 14 * 16;

/// Order in which the pixels of each 4 by 4 block change.
pub(crate) const BLOCK: [(i32, i32); 16] = [
    (0, 0),
    (1, 2),
    (2, 1),
    (3, 3),
    (0, 3),
    (1, 0),
    (2, 3),
    (3, 0),
    (0, 1),
    (1, 3),
    (2, 0),
    (3, 2),
    (0, 2),
    (1, 1),
    (2, 2),
    (3, 1),
];

/// Whether the edge covers a pixel. `along` counts from its dense end.
fn covered(along: i32, x: i32, y: i32) -> bool {
    if along < 0 {
        return true;
    }
    if along >= WIDE {
        return false;
    }
    let step = EDGE[ORDER[along as usize / 16]];
    step[y as usize % 4] >> (3 - x as usize % 4) & 1 != 0
}

impl Engine {
    /// A soft edge that runs over an area and leaves the same area of another
    /// surface, or colour 0.
    pub(crate) async fn wipe(&mut self, r: Rect, to: usize, from: Option<usize>, down: bool) -> R {
        let s = self.gfx.surface(to);
        let Some(r) = r.clip(s.w, s.h) else {
            return Ok(());
        };
        let length = if down { r.h } else { r.w };
        let mut at = self.now();
        for done in (0..WIDE + length + 8).step_by(8) {
            for y in 0..r.h {
                for x in 0..r.w {
                    let along = (if down { y } else { x }) + WIDE - done;
                    let hit = if down {
                        covered(along, x, along)
                    } else {
                        covered(along, along, y)
                    };
                    if hit {
                        let c = from.map_or(0, |f| {
                            self.gfx
                                .surfaces
                                .get(f)
                                .map_or(0, |s| s.at(r.x + x, r.y + y))
                        });
                        self.gfx.surface(to).set(r.x + x, r.y + y, c);
                    }
                }
            }
            self.pace(&mut at, 10).await?;
        }
        Ok(())
    }
    /// Bands of one colour each.
    pub(crate) fn coarse(&mut self, r: Rect, to: usize, size: u32) {
        let s = self.gfx.surface(to);
        let Some(r) = r.clip(s.w, s.h) else { return };
        let band = 2i32.checked_shl(size).unwrap_or(r.w).clamp(2, r.w.max(2));
        for y in r.y..r.y + r.h {
            for x in (0..r.w).step_by(band as usize) {
                let c = s.at(r.x + x + (band / 2).min(r.w - 1 - x), y);
                (x..(x + band).min(r.w)).for_each(|x| s.set(r.x + x, y, c));
            }
        }
    }
    /// All white for a moment, then black from above and below.
    pub(crate) async fn blink(&mut self, r: Rect, to: usize) -> R {
        let mut at = self.now();
        self.gfx.fill(to, r, 7);
        self.pace(&mut at, 4).await?;
        let h = (r.h + 3) & !3;
        for y in (0..h / 2).step_by(4) {
            for y in [y, h - y - 4] {
                self.gfx
                    .fill(to, rect(r.x, r.y + y, r.w, 4.min(r.h - y)), 0);
            }
            self.pace(&mut at, 4).await?;
        }
        Ok(())
    }
    /// Single rows from above and below at the same time. `from` is an area
    /// of another surface, or none for colour 0.
    pub(crate) async fn rows(
        &mut self,
        from: Option<(usize, i32, i32)>,
        to: (usize, i32, i32),
        w: i32,
        h: i32,
    ) -> R {
        let mut at = self.now();
        let high = (h + 3) & !3;
        for first in [0, 1] {
            for y in (0..=high).step_by(4) {
                for y in [y + first, high - y + 2 + first] {
                    if y >= h {
                        continue;
                    }
                    match from {
                        Some((i, x, top)) => {
                            self.gfx
                                .copy(i, rect(x, top + y, w, 1), to.0, (to.1, to.2 + y))
                        }
                        None => self.gfx.fill(to.0, rect(to.1, to.2 + y, w, 1), 0),
                    }
                }
                self.pace(&mut at, 4).await?;
            }
        }
        Ok(())
    }
    /// Copy some pixels of each block. `size` is 4 or 8.
    pub(crate) fn dots(
        &mut self,
        (from, r): (usize, Rect),
        (to, x, y): (usize, i32, i32),
        mask: Option<u32>,
        (dx, dy): (i32, i32),
        size: i32,
    ) {
        let mask = mask.map(|m| self.gfx.depth.color(m) & 0xff_ffff);
        let (w, h) = (self.gfx.surface(to).w, self.gfx.surface(to).h);
        for row in (dy..r.h.min(h - y)).step_by(size as usize) {
            for col in (dx..r.w.min(w - x)).step_by(size as usize) {
                let c = self
                    .gfx
                    .surfaces
                    .get(from)
                    .map_or(0, |s| s.at(r.x + col, r.y + row));
                if mask != Some(c & 0xff_ffff) {
                    self.gfx.surface(to).set(x + col, y + row, c);
                }
            }
        }
    }
    /// Change over pixel by pixel. A held Shift ends it at once when `skip`.
    pub(crate) async fn dissolve(
        &mut self,
        from: (usize, Rect),
        to: (usize, i32, i32),
        mask: Option<u32>,
        ms: u64,
        skip: bool,
    ) -> R {
        let mut at = self.now();
        for by in BLOCK {
            if skip && self.held(crate::engine::Key::Shift) {
                BLOCK
                    .iter()
                    .for_each(|&by| self.dots(from, to, mask, by, 4));
                break;
            }
            self.dots(from, to, mask, by, 4);
            self.pace(&mut at, ms).await?;
        }
        Ok(())
    }
    /// The same in blocks of eight.
    pub(crate) async fn dissolve_fine(
        &mut self,
        from: (usize, Rect),
        to: (usize, i32, i32),
        mask: u32,
        ms: u64,
    ) -> R {
        let mut at = self.now();
        for (x, y) in BLOCK {
            for (dx, dy) in [(0, 0), (4, 4), (4, 0), (0, 4)] {
                self.dots(from, to, Some(mask), (x + dx, y + dy), 8);
                self.pace(&mut at, ms).await?;
            }
        }
        Ok(())
    }
    /// Grow a whole picture out of an area.
    pub(crate) async fn zoom(&mut self, r: Rect, from: usize, to: usize, ms: u32) -> R {
        let steps = ((ms + 16) / 32) as i32;
        let mut at = self.now();
        let (w, h) = (640, 480);
        for i in 1..steps {
            let part = |a: i32, b: i32| a + (b - a) * i / steps;
            let t = rect(part(r.x, 0), part(r.y, 0), part(r.w, w), part(r.h, h));
            self.scale(from, rect(0, 0, w, h), to, t);
            self.pace(&mut at, 32).await?;
        }
        self.gfx
            .copy_with_alpha(from, rect(0, 0, i32::MAX / 2, i32::MAX / 2), to, (0, 0));
        Ok(())
    }
    /// A copy in another size, with the nearest pixels.
    pub(crate) fn scale(&mut self, from: usize, r: Rect, to: usize, t: Rect) {
        let Some(s) = self.gfx.surfaces.get(from).cloned() else {
            return;
        };
        let d = self.gfx.surface(to);
        let Some(shown) = t.clip(d.w, d.h) else {
            return;
        };
        for y in shown.y..shown.y + shown.h {
            for x in shown.x..shown.x + shown.w {
                let c = s.at(r.x + (x - t.x) * r.w / t.w, r.y + (y - t.y) * r.h / t.h);
                d.set(x, y, c);
            }
        }
    }

    // The screen as a whole.

    /// Cover the screen with a colour, step by step. `skip` lets Shift end it.
    pub(crate) async fn fade_out(&mut self, color: u32, ms: u32, skip: bool) -> R {
        if self.gfx.hidden() {
            return Ok(());
        }
        let c = self.gfx.solid(color);
        self.veil(c, ms, false, skip).await?;
        self.gfx.cover(Some((c, 255)));
        Ok(())
    }
    pub(crate) async fn fade_in(&mut self, ms: u32, skip: bool) -> R {
        if let Some((c, _)) = self.gfx.covered() {
            self.veil(c, ms, true, skip).await?;
        }
        self.gfx.cover(None);
        Ok(())
    }
    async fn veil(&mut self, c: u32, ms: u32, back: bool, skip: bool) -> R {
        let start = self.now();
        loop {
            let t = self.now() - start;
            if t >= u64::from(ms) || skip && self.held(crate::engine::Key::Shift) {
                return Ok(());
            }
            let a = (t * 255 / u64::from(ms)) as u8;
            self.gfx.cover(Some((c, if back { 255 - a } else { a })));
            self.peek().await?;
        }
    }
    /// Hide the screen behind a colour at once.
    pub(crate) fn hide(&mut self, color: u32) {
        let c = self.gfx.solid(color);
        self.gfx.cover(Some((c, 255)));
    }

    /// Move the colours that are shown to others.
    pub(crate) async fn change_colors(&mut self, to: &[(usize, [u8; 3])], ms: u32) -> R {
        let old = self.gfx.palette;
        let moves = |(i, c): &&(usize, [u8; 3])| old[*i] != *c;
        let list: Vec<_> = to.iter().filter(moves).copied().collect();
        if list.is_empty() {
            return Ok(());
        }
        let start = self.now();
        loop {
            let t = self.now() - start;
            if t >= u64::from(ms) {
                break;
            }
            for &(i, c) in &list {
                self.gfx.palette[i] = std::array::from_fn(|k| {
                    let (a, b) = (i64::from(old[i][k]), i64::from(c[k]));
                    (a + (b - a) * t as i64 / i64::from(ms)) as u8
                });
            }
            self.gfx.dirty = true;
            self.peek().await?;
        }
        for (i, c) in list {
            self.gfx.palette[i] = c;
        }
        self.gfx.dirty = true;
        Ok(())
    }
    /// Colours of a table in memory, as a list for a change.
    pub(crate) fn colors_at(
        &self,
        table: usize,
        range: std::ops::Range<usize>,
    ) -> Vec<(usize, [u8; 3])> {
        range.map(|i| (i, self.m.color(table, i))).collect()
    }
    pub(crate) fn show_colors(&mut self, table: usize, range: std::ops::Range<usize>) {
        for i in range {
            self.gfx.palette[i] = self.m.color(table, i);
        }
        self.gfx.dirty = true;
    }
    /// Take the colours that are shown into a table.
    pub(crate) fn keep_colors(&mut self, table: usize, range: std::ops::Range<usize>) {
        for i in range {
            let [r, g, b] = self.gfx.palette[i];
            self.m.put(table + i * 4, &[b, g, r, 255]);
        }
    }
}
