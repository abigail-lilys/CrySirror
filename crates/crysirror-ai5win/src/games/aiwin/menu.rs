//! The menus of 臭作, which its program draws with frames of the game.
//!
//! Everything is made on one surface: the frames in its first rows, the ground
//! under the menu, and each entry twice, as it is and as it looks under the
//! pointer.

use super::{Engine, MASK, R, Rect, rect};
use crate::engine::Key;

const SHEET: usize = 5;
/// Heights of an arrow, an entry, and of a menu with four entries.
const ARROW: i32 = 34;
const ENTRY: i32 = 52;
const HIGH: i32 = ARROW * 2 + ENTRY * 4;
const SHOWN: usize = 4;

// Rows of the sheet.
const GROUND: i32 = 204;
const ENTRIES: i32 = 520;
const ARROWS: i32 = ENTRIES + ENTRY * 8;

/// First flag of the entries. It tells the colour of a frame.
const KINDS: usize = 2010;

// Words that a script sets for a menu.
const PLACE: usize = 110;
const WIDE: usize = 112;
const TOP: usize = 113;
const PAGE: usize = 115;

/// What the text area was before the menu.
struct Kept([u16; 6]);

fn keep_text(e: &Engine) -> Kept {
    let w = e.p.words;
    Kept([w.pen, w.pen + 1, w.text, w.text + 1, w.text + 2, w.text + 3].map(|i| e.sw(i)))
}
fn bring_text_back(e: &mut Engine, kept: &Kept) {
    let w = e.p.words;
    for (i, v) in [w.pen, w.pen + 1, w.text, w.text + 1, w.text + 2, w.text + 3]
        .into_iter()
        .zip(kept.0)
    {
        e.set_sw(i, v.into());
    }
    e.set_sw(w.surface, 0);
}

/// The frame of an entry, by its row in the sheet, and the colour inside.
fn frame(e: &Engine, no: u32) -> (i32, u32) {
    let (row, color) = match e.m.half(KINDS + no as usize - 1) {
        0 => (1, 24),
        1 => (2, 15),
        2 | 3 => (3, 16),
        4..=7 => (4, 17),
        _ => (5, 18),
    };
    (row * ARROW, color)
}
/// Stretch the five frames to a width.
fn stretch_frames(e: &mut Engine, chunks: i32) {
    for i in 0..5 {
        let (x, row) = (i * 32, (i + 1) * ARROW);
        e.gfx.copy(SHEET, rect(x, 0, 8, ARROW), SHEET, (0, row));
        for c in 0..chunks {
            e.gfx
                .copy(SHEET, rect(x + 8, 0, 16, ARROW), SHEET, (8 + c * 16, row));
        }
        e.gfx.copy(
            SHEET,
            rect(x + 24, 0, 8, ARROW),
            SHEET,
            (8 + chunks * 16, row),
        );
    }
}
/// Both halves of a frame, around the taller entry.
fn put_frame(e: &mut Engine, row: i32, to: i32, w: i32, masked: bool) {
    let half = ENTRY / 2;
    for (from, at) in [(row, to), (row + ARROW - half, to + half)] {
        let r = rect(0, from, w, half);
        if masked {
            e.gfx.copy_masked(SHEET, r, SHEET, (0, at), MASK);
        } else {
            e.gfx.copy(SHEET, r, SHEET, (0, at));
        }
    }
}
async fn text(e: &mut Engine, at: usize, chunks: i32, row: i32) -> R {
    let w = e.p.words;
    e.set_sw(w.surface, SHEET as u32);
    for (i, v) in [
        (w.text, 1),
        (w.text + 1, row + 8),
        (w.text + 2, chunks * 2 + 1),
        (w.text + 3, row + 40),
        (w.pen, 1),
        (w.pen + 1, row + 8),
    ] {
        e.set_sw(i, v as u32);
    }
    e.run_entry(at).await
}

struct Menu<'a> {
    entries: &'a [(u32, usize)],
    x: i32,
    y: i32,
    chunks: i32,
    page: usize,
}
/// What lies under the pointer: 0 and 5 are the arrows.
type Spot = Option<usize>;

impl Menu<'_> {
    fn w(&self) -> i32 {
        (self.chunks + 1) * 16
    }
    fn has(&self, spot: usize) -> bool {
        match spot {
            0 => self.page > 0,
            5 => (self.page + 1) * SHOWN < self.entries.len(),
            i => self.page * SHOWN + i <= self.entries.len(),
        }
    }
    /// First row and height of a part, counted from the top of the menu.
    fn part(spot: usize) -> (i32, i32) {
        match spot {
            0 => (0, ARROW),
            5 => (HIGH - ARROW, ARROW),
            i => (ARROW + ENTRY * (i as i32 - 1), ENTRY),
        }
    }
    /// Where a part is on the sheet.
    fn made(spot: usize, on: bool) -> i32 {
        let on = i32::from(on);
        match spot {
            0 => ARROWS + on * ARROW * 2,
            5 => ARROWS + ARROW + on * ARROW * 2,
            i => ENTRIES + ENTRY * (i as i32 - 1 + on * 4),
        }
    }
    fn put(&self, e: &mut Engine, spot: usize, on: bool) {
        let (y, h) = Self::part(spot);
        e.gfx.copy(
            SHEET,
            rect(0, Self::made(spot, on), self.w(), h),
            0,
            (self.x, self.y + y),
        );
    }
    async fn draw(&self, e: &mut Engine) -> R {
        for spot in 0..6 {
            let (y, h) = Self::part(spot);
            let (row, on) = (Self::made(spot, false), Self::made(spot, true));
            e.gfx
                .copy(SHEET, rect(0, GROUND + y, self.w(), h), SHEET, (0, row));
            if !self.has(spot) {
                self.put(e, spot, false);
                continue;
            }
            let inside = |row: i32| rect(8, row + 8, self.w() - 16, h - 16);
            if matches!(spot, 0 | 5) {
                e.gfx
                    .copy_masked(SHEET, rect(0, ARROW, self.w(), h), SHEET, (0, row), MASK);
                e.gfx.copy(SHEET, rect(0, row, self.w(), h), SHEET, (0, on));
                e.gfx.fill(SHEET, inside(on), 24);
                let c = if spot == 0 { "▲" } else { "▼" };
                e.shapes(c, e.text.size).await?;
                for row in [row, on] {
                    e.draw_letter(
                        c.chars().next().unwrap_or(' '),
                        self.chunks * 8,
                        row + 8,
                        SHEET,
                    );
                }
            } else {
                let (no, at) = self.entries[self.page * SHOWN + spot - 1];
                let (from, color) = frame(e, no);
                put_frame(e, from, row, self.w(), true);
                e.gfx.copy(SHEET, rect(0, row, self.w(), h), SHEET, (0, on));
                e.gfx.fill(SHEET, inside(on), color);
                text(e, at, self.chunks, row).await?;
                text(e, at, self.chunks, on).await?;
            }
            self.put(e, spot, false);
        }
        Ok(())
    }
    fn under(&self, (x, y): (i32, i32)) -> Spot {
        (0..6).filter(|&i| self.has(i)).find(|&i| {
            let (top, h) = Self::part(i);
            rect(self.x + 8, self.y + top + 8, self.chunks * 16, h - 16).has(x, y)
        })
    }
    /// The next part for the keys.
    fn step(&self, now: Spot, on: bool) -> Spot {
        let there: Vec<usize> = (0..6).filter(|&i| self.has(i)).collect();
        let at = now.and_then(|n| there.iter().position(|&i| i == n));
        let count = there.len();
        there
            .get(match (at, on) {
                (None, true) => usize::from(self.has(0)),
                (None, false) => count - 1,
                (Some(i), true) => (i + 1) % count,
                (Some(i), false) => (i + count - 1) % count,
            })
            .copied()
    }
}

pub(super) async fn choose(e: &mut Engine, entries: &[(u32, usize)], leave: bool) -> R<u32> {
    let kept = keep_text(e);
    let word = |i: usize| i32::from(e.m.word(i));
    let chunks = match word(WIDE) {
        0 => 15,
        c => c.min(38),
    };
    let shown = entries.len().min(SHOWN) as i32;
    let mut menu = Menu {
        entries,
        // The place is the middle of the shown entries.
        x: (word(PLACE) * 8).min(640 - (chunks + 1) * 16),
        y: (word(PLACE + 1) - ARROW - shown * ENTRY / 2).max(0),
        chunks,
        page: usize::from(e.m.word(PAGE)).min((entries.len() - 1) / SHOWN),
    };
    e.m.set_word(TOP, menu.y as u32);
    let ground = rect(menu.x, menu.y, menu.w(), HIGH);
    e.gfx.copy(0, ground, SHEET, (0, GROUND));
    stretch_frames(e, chunks);
    menu.draw(e).await?;
    let mut on: Spot = None;
    let mut pointer = None;
    let taken = loop {
        e.peek().await?;
        let now = e.pointer();
        let mut new = on;
        if pointer.replace(now) != Some(now) {
            new = menu.under(now);
        }
        for (key, forth) in [(Key::Up, false), (Key::Down, true)] {
            if e.held(key) {
                e.wait_up(key).await?;
                new = menu.step(on, forth);
            }
        }
        if new != on {
            on.into_iter().for_each(|i| menu.put(e, i, false));
            new.into_iter().for_each(|i| menu.put(e, i, true));
            on = new;
        }
        if e.held(Key::Enter) {
            e.wait_up(Key::Enter).await?;
            match on {
                None => continue,
                Some(0) => menu.page -= 1,
                Some(5) => menu.page += 1,
                Some(i) => break entries[menu.page * SHOWN + i - 1].0,
            }
            menu.draw(e).await?;
            (on, pointer) = (None, None);
        } else if leave && e.held(Key::Cancel) {
            e.wait_up(Key::Cancel).await?;
            break 0;
        }
    };
    e.gfx
        .copy(SHEET, rect(0, GROUND, menu.w(), HIGH), 0, (menu.x, menu.y));
    e.m.set_word(PAGE, menu.page as u32);
    bring_text_back(e, &kept);
    Ok(taken)
}

/// The entries turn like a wheel and stop at one of them.
pub(super) async fn draw_lots(e: &mut Engine, entries: &[(u32, usize)]) -> R<u32> {
    const CHUNKS: i32 = 30;
    const WHEEL: Rect = rect(72, 135, 496, 208);
    const AROUND: Rect = rect(56, 119, 528, 240);
    const MOST: usize = 13;
    let entries = &entries[..entries.len().min(MOST)];
    let kept = keep_text(e);
    e.play_effect(b"me55a.wav", 0);
    e.gfx.copy(0, AROUND, SHEET, (0, GROUND));
    stretch_frames(e, CHUNKS);
    for (i, &(no, at)) in entries.iter().enumerate() {
        let row = ENTRIES + ENTRY * i as i32;
        let (from, _) = frame(e, no);
        put_frame(e, from, row, WHEEL.w, false);
        text(e, at, CHUNKS, row).await?;
    }
    border(e);
    let ticks = e.random(16) + 7;
    let high = entries.len() as i32 * ENTRY;
    let mut middle = ENTRY / 2;
    let mut at = e.now();
    for step in 0..=ticks * 4 {
        e.gfx.copy(
            SHEET,
            rect(16, GROUND + 16, WHEEL.w, WHEEL.h),
            0,
            (WHEEL.x, WHEEL.y),
        );
        let mut row = (middle - WHEEL.h / 2).rem_euclid(high);
        let mut y = 0;
        while y < WHEEL.h {
            let h = (WHEEL.h - y).min(high - row);
            let part = rect(0, ENTRIES + row, WHEEL.w, h);
            e.gfx
                .copy_masked(SHEET, part, 0, (WHEEL.x, WHEEL.y + y), MASK);
            (y, row) = (y + h, 0);
        }
        if step < ticks * 4 {
            e.pace(&mut at, 16).await?;
            middle = (middle + ENTRY / 4) % high;
        }
    }
    e.play_effect(b"me55b.wav", 0);
    while !e.held(Key::Enter) {
        e.peek().await?;
    }
    e.wait_up(Key::Enter).await?;
    e.gfx.copy(
        SHEET,
        rect(0, GROUND, AROUND.w, AROUND.h),
        0,
        (AROUND.x, AROUND.y),
    );
    bring_text_back(e, &kept);
    e.m.set_word(200, u32::from(e.m.word(200)) + 3);
    Ok(entries[ticks as usize % entries.len()].0)
}
/// Tiles of 16 pixels around the wheel, with an arrow on each side.
fn border(e: &mut Engine) {
    const LEFT: i32 = 56;
    const RIGHT: i32 = 568;
    const TOP: i32 = 119;
    const BOTTOM: i32 = 343;
    let mut tile = |x: i32, y: i32, to: (i32, i32)| {
        e.gfx.copy_masked(SHEET, rect(x, y, 16, 16), 0, to, MASK);
    };
    for i in 1..32 {
        tile(352, 0, (LEFT + i * 16, TOP));
        tile(352, 0, (LEFT + i * 16, BOTTOM));
    }
    for i in 1..14 {
        let (left, right) = if i == 7 {
            ((384, 0), (384, 16))
        } else {
            ((368, 0), (368, 0))
        };
        tile(left.0, left.1, (LEFT, TOP + i * 16));
        tile(right.0, right.1, (RIGHT, TOP + i * 16));
    }
    for (x, y, to) in [
        (320, 0, (LEFT, TOP)),
        (336, 0, (RIGHT, TOP)),
        (320, 16, (LEFT, BOTTOM)),
        (336, 16, (RIGHT, BOTTOM)),
    ] {
        tile(x, y, to);
    }
}
