//! Saves of the two map titles, laid out as their own programs did.
//!
//! Unlike the common save these hold the calls the script is in. Gakuen King
//! adds what the player saw of each map, and Nise Naguri the whole map and its
//! third tile bank.

use super::*;
use crate::script::Call;

struct Layout {
    head: &'static [u8; 112],
    /// Size of the first block. Maps follow it.
    block: usize,
    page: usize,
    music: usize,
    at: usize,
    vars: usize,
    var_count: usize,
    style: usize,
    strings: usize,
    string: usize,
    /// Calls in a page: how many, the first one, and the size of one.
    labels: [usize; 3],
    /// Calls of pages, and where in one its address stands.
    pages: [usize; 4],
    outside: usize,
    view: usize,
    ticks: usize,
    area: usize,
}

const KING: Layout = Layout {
    head: b"This is save data for GAKUEN.  [PC-9801:FM-TOWNS:DOS/V:WINDOWS] on NACT/ADV system (C)1995 ALICE-SOFT         \r\n",
    block: 0x138d,
    page: 0x70,
    music: 0x78,
    at: 0x7c,
    vars: 0x94,
    var_count: 768,
    style: 0x694,
    strings: 0x12b1,
    string: 22,
    labels: [0x6a6, 0x6ac, 4],
    pages: [0x72c, 0x732, 16, 4],
    outside: 0x12b0,
    view: 0xb32,
    ticks: 0xb36,
    area: 0x80,
};
const NISE: Layout = Layout {
    head: b"This is save data for Toushin2 Pasonal For Pc9801 Onry Set   For ExNact Sysytems          (C)1995 ALICE-SOFT    ",
    block: 0x13ce,
    page: 0x70,
    music: 0x78,
    at: 0x7c,
    vars: 0x80,
    var_count: 750,
    style: 0x680,
    strings: 0x692,
    string: 42,
    labels: [0xc1b, 0xbdb, 2],
    pages: [0xbda, 0x9da, 8, 2],
    outside: 0x1394,
    view: 0x1395,
    ticks: 0x139a,
    area: 0x13b6,
};
const LABELS: usize = 32;
const PAGES: usize = 64;
/// Pictures of the figure and the tiles, in a save of Gakuen King.
const SHEETS: [usize; 4] = [0x84, 0x88, 0x8c, 0x90];
const SEEN_NOW: usize = 0xb38;
/// Bytes of a tile bank in four planes.
const BANK: usize = 64 * 512;

fn put(out: &mut [u8], at: usize, v: impl TryInto<u16>) {
    let v = v.try_into().unwrap_or(0);
    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn word(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}
/// Place of a pixel in a bank of planes: the first byte, and the bit.
fn plane_bit(i: i32) -> (usize, u32) {
    let (x, y) = (i % 256, i / 256);
    let tile = y / 32 * 8 + x / 32;
    let byte = tile * 512 + y % 32 * 4 + x % 32 / 8;
    (byte as usize, 7 - x as u32 % 8)
}

impl Field {
    fn layout(&self) -> &'static Layout {
        if self.king { &KING } else { &NISE }
    }
    fn file(&self, slot: i32) -> String {
        if self.king {
            Engine::save_name(slot)
        } else {
            "PSLEEP.DAT".into()
        }
    }
    /// False when it could not be written.
    pub(super) fn save(&mut self, e: &mut Engine, slot: i32) -> bool {
        let l = self.layout();
        let mut out = vec![0; l.block];
        out[..112].copy_from_slice(l.head);
        put(&mut out, l.page, e.sc.page + 1);
        put(&mut out, l.music, e.audio.page);
        put(&mut out, l.at, e.sc.at);
        for i in 0..l.var_count {
            put(&mut out, l.vars + i * 2, e.var[i]);
        }
        let (m, t) = (e.menu_style, e.text_style);
        put(&mut out, l.style, m.size);
        put(&mut out, l.style + 2, t.size);
        let bank = e.scr.bank.unwrap_or(0);
        for (i, c) in [bank, t.color, m.color, m.frame, m.back, t.frame, t.back]
            .into_iter()
            .enumerate()
        {
            put(&mut out, l.style + 4 + i * 2, c);
        }
        for (i, s) in e.strings.iter().enumerate() {
            let at = l.strings + i * l.string;
            let n = s.len().min(l.string - 1);
            out[at..at + n].copy_from_slice(&s[..n]);
        }
        let labels = e.sc.calls.iter().filter(|c| !c.page_call).take(LABELS);
        let mut count = 0;
        for (i, c) in labels.enumerate() {
            put(&mut out, l.labels[1] + i * l.labels[2], c.at);
            count = i + 1;
        }
        out[l.labels[0]] = count as u8;
        let pages = e.sc.calls.iter().filter(|c| c.page_call).take(PAGES);
        let mut count = 0;
        for (i, c) in pages.enumerate() {
            let at = l.pages[1] + i * l.pages[2];
            put(&mut out, at, c.page + 1);
            put(&mut out, at + l.pages[3], c.at);
            if self.king {
                put(&mut out, at + 8, crate::script::START);
            }
            count = i + 1;
        }
        out[l.pages[0]] = count as u8;
        out[l.outside] = self.map.outside;
        put(&mut out, l.view, self.view.0);
        put(&mut out, l.view + 2, self.view.1);
        put(&mut out, l.ticks, self.move_ticks);
        put(&mut out, l.area, self.map.area);
        if self.king {
            // The places where the original kept its stacks in memory.
            let [labels, pages] = [l.labels[0], l.pages[0]].map(|at| usize::from(out[at]));
            put(&mut out, 0x6a8, 0x6096 + labels * 4);
            put(&mut out, 0x72e, 0x611c + pages * 16);
            put(&mut out, SHEETS[0], self.figures.0);
            for (at, tiles) in SHEETS[1..].iter().zip(&self.tiles) {
                put(&mut out, *at, tiles.0);
            }
            out[SEEN_NOW..SEEN_NOW + SEEN].copy_from_slice(self.map.seen());
            for s in &self.map.seen[..AREAS] {
                out.extend_from_slice(s);
            }
        } else {
            // The time the original waited for a new picture.
            put(&mut out, 0x139c, 7);
            out.extend(self.map.base.iter().flat_map(|v| v.to_le_bytes()));
            self.map
                .things
                .iter()
                .for_each(|t| out.extend_from_slice(t));
            let mut planes = vec![0; BANK];
            if let Some(sheet) = &self.tiles[2].1 {
                for (i, &v) in (0..).zip(&sheet.px) {
                    let (at, bit) = plane_bit(i);
                    for plane in 0..4 {
                        planes[at + plane * 128] |= (v >> plane & 1) << bit;
                    }
                }
            }
            out.extend(planes);
        }
        let done = e.store.save(&self.file(slot), &out);
        if !done {
            e.note("a save could not be written".into());
        }
        done
    }
    /// False when there is no such save.
    pub(super) fn load(&mut self, e: &mut Engine, slot: i32) -> R<bool> {
        let l = self.layout();
        let maps = if self.king {
            AREAS * SEEN
        } else {
            CELLS * 4 + BANK
        };
        let data = e.read_save(&self.file(slot));
        let Some(data) = data.filter(|d| d.len() >= l.block + maps) else {
            return Ok(false);
        };
        let (block, maps) = data.split_at(l.block);
        let int = |at: usize| i32::from(word(block, at));
        for i in 0..l.var_count {
            e.var[i] = word(block, l.vars + i * 2);
        }
        e.menu_style.size = int(l.style).clamp(8, 64);
        e.text_style.size = int(l.style + 2).clamp(8, 64);
        let [bank, color, mc, mf, mb, tf, tb] =
            std::array::from_fn(|i| word(block, l.style + 4 + i * 2) as u8);
        e.scr.bank = (bank != 0).then_some(bank);
        let (m, t) = (&mut e.menu_style, &mut e.text_style);
        (t.color, t.frame, t.back) = (color, tf, tb);
        (m.color, m.frame, m.back) = (mc, mf, mb);
        for (i, s) in e.strings.iter_mut().enumerate() {
            let b = &block[l.strings + i * l.string..][..l.string];
            *s = b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())].to_vec();
        }
        self.map.area = int(l.area);
        self.view = (int(l.view), int(l.view + 2));
        self.move_ticks = int(l.ticks);
        self.way.clear();
        if self.king {
            for (s, d) in self.map.seen.iter_mut().zip(maps.chunks_exact(SEEN)) {
                s.copy_from_slice(d);
            }
            let now = &block[SEEN_NOW..SEEN_NOW + SEEN];
            self.map.seen().copy_from_slice(now);
        } else {
            self.map.outside = block[l.outside];
            let (base, rest) = maps.split_at(CELLS * 2);
            for (v, b) in self.map.base.iter_mut().zip(base.chunks_exact(2)) {
                *v = u16::from_le_bytes([b[0], b[1]]);
            }
            for (t, d) in self.map.things.iter_mut().zip(rest.chunks_exact(CELLS)) {
                t.copy_from_slice(d);
            }
            let planes = &rest[CELLS * 2..];
            let mut sheet = Sheet::new(0, 0, 256, 256);
            for (i, v) in (0..).zip(&mut sheet.px) {
                let (at, bit) = plane_bit(i);
                *v = (0..4).fold(0, |v, p| v | (planes[at + p * 128] >> bit & 1) << p);
            }
            self.tiles[2].1 = Some(sheet);
            (self.drawn_view, self.drawn_figure) = (None, None);
        }
        let page = usize::from(word(block, l.page)).saturating_sub(1);
        e.go(page, word(block, l.at).into())?;
        let mut calls = Vec::new();
        for i in 0..usize::from(block[l.pages[0]]).min(PAGES) {
            let at = l.pages[1] + i * l.pages[2];
            calls.push(Call {
                page_call: true,
                page: usize::from(word(block, at)).saturating_sub(1),
                at: word(block, at + l.pages[3]).into(),
            });
        }
        for i in 0..usize::from(block[l.labels[0]]).min(LABELS) {
            calls.push(Call {
                page_call: false,
                page,
                at: word(block, l.labels[1] + i * l.labels[2]).into(),
            });
        }
        e.sc.calls = calls;
        if self.king {
            let sheets = SHEETS.map(int);
            self.figures = (sheets[0], self.sheet(e, sheets[0])?);
            for (i, &page) in sheets[1..].iter().enumerate() {
                self.tiles[i] = (page, self.sheet(e, page)?);
            }
            if self.map.area >= 1 && self.map.area != self.map.loaded {
                self.read_map(e, self.map.area)?;
            }
            self.map.clear_things();
            self.map.outside = EMPTY;
            self.empty_small(e);
        }
        e.play_music(int(l.music));
        e.set_rnd(0);
        Ok(true)
    }
    /// `Y 82`: one variable of the save whose number is in the first one.
    pub(super) fn saved_variable(&mut self, e: &mut Engine, var: usize) {
        if var >= KING.var_count {
            return e.note(format!("variable {var} is in no save"));
        }
        let slot = i32::from(e.rnd());
        let data = (1..=26)
            .contains(&slot)
            .then(|| e.read_save(&self.file(slot)))
            .flatten();
        let at = KING.vars + var * 2;
        e.var[var] = data
            .filter(|d| d.len() >= at + 2)
            .map_or(0, |d| word(&d, at));
    }
}
