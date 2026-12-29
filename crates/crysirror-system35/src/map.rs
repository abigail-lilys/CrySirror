//! Tile maps, walking distances and small moving sprites (the V commands).

use crate::engine::{Engine, R};
use crate::raster::Rect;
use crate::vars::Slot;

const PLANES: usize = 4;
const BLOCKED: u16 = 255;
const SPRITES: usize = 20;

#[derive(Clone, Copy, Default)]
struct Source {
    x: i32,
    y: i32,
    columns: i32,
    key: i32,
    on: bool,
    /// Tile number that draws nothing.
    clear: Option<i32>,
}

#[derive(Clone, Copy, Default)]
struct Mover {
    w: i32,
    h: i32,
    patterns: i32,
    interval: i32,
    src: (i32, i32),
    from: (i32, i32),
    to: (i32, i32),
    keep: (i32, i32),
    kind: i32,
    key: i32,
    running: bool,
    cut: i32,
    started: u64,
    cuts: i32,
    before: (i32, i32),
    at: (i32, i32),
    draw: bool,
    still: bool,
    stale: bool,
}

#[derive(Default)]
pub(crate) struct UnitMaps {
    pages: usize,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    tile_w: i32,
    tile_h: i32,
    cells: Vec<u16>,
    sources: Vec<Source>,
    movers: [Mover; SPRITES],
    pub animating: bool,
}

impl UnitMaps {
    fn cell(&self, page: i32, plane: i32, x: i32, y: i32) -> Option<usize> {
        let inside = (0..self.pages as i32).contains(&page)
            && (1..=PLANES as i32).contains(&plane)
            && (0..self.w as i32).contains(&x)
            && (0..self.h as i32).contains(&y);
        let size = self.w * self.h;
        inside.then(|| {
            (page as usize * PLANES + plane as usize - 1) * size + y as usize * self.w + x as usize
        })
    }
    fn get(&self, page: i32, plane: i32, x: i32, y: i32) -> u16 {
        self.cell(page, plane, x, y).map_or(0, |i| self.cells[i])
    }
    fn set(&mut self, page: i32, plane: i32, x: i32, y: i32, v: u16) {
        if let Some(i) = self.cell(page, plane, x, y) {
            self.cells[i] = v;
        }
    }

    /// Steps needed to reach every cell from (x, y), into the fourth plane.
    fn walk(&mut self, page: i32, x: i32, y: i32, w: i32, h: i32, max: i32) {
        let (mw, mh) = (self.w as i32, self.h as i32);
        let max = max.min(BLOCKED.into());
        for cy in 0..mh {
            for cx in 0..mw {
                let far = max < (cy - y).abs() + (cx - x).abs();
                let blocked = max == 0 || far || self.get(page, 3, cx, cy) >= BLOCKED;
                self.set(page, 4, cx, cy, if blocked { BLOCKED } else { 0 });
            }
        }
        if max == 0 {
            self.set(page, 4, x, y, 0);
            return;
        }
        let (left, top) = ((x - max).max(0), (y - max).max(0));
        let (right, bottom) = ((x + max + 1).min(mw), (y + max + 1).min(mh));
        if w > 1 || h > 1 {
            // A wide walker fits only where its whole body does.
            for cy in top..bottom {
                for cx in left..right {
                    let fits = cx + w <= mw
                        && cy + h <= mh
                        && (cy..cy + h)
                            .all(|by| (cx..cx + w).all(|bx| self.get(page, 4, bx, by) != BLOCKED));
                    if !fits {
                        self.set(page, 4, cx, cy, BLOCKED);
                    }
                }
            }
        }
        let mut edge = vec![(x, y)];
        for n in 1..=max {
            let mut next = Vec::new();
            for &(cx, cy) in &edge {
                for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                    if self
                        .cell(page, 4, nx, ny)
                        .is_some_and(|i| self.cells[i] == 0)
                    {
                        self.set(page, 4, nx, ny, n as u16);
                        next.push((nx, ny));
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            edge = next;
        }
        for cy in top..bottom {
            for cx in left..right {
                if self.get(page, 4, cx, cy) == 0 {
                    self.set(page, 4, cx, cy, BLOCKED);
                }
            }
        }
        self.set(page, 4, x, y, 0);
    }
}

impl Engine {
    fn map_page(&self, page: i32) -> bool {
        let ok = (0..self.maps.pages as i32).contains(&page);
        if !ok {
            self.warn("map page is out of range");
        }
        ok
    }

    /// Draw a part of every enabled layer, bottom first.
    fn draw_tiles(&mut self, cells: Rect, at: (i32, i32), outside: Option<i32>, opaque: bool) {
        let (tw, th) = (self.maps.tile_w, self.maps.tile_h);
        for page in 0..self.maps.pages {
            let s = self.maps.sources[page];
            if !s.on || s.columns <= 0 {
                continue;
            }
            for y in 0..cells.h {
                for x in 0..cells.w {
                    let (cx, cy) = (cells.x + x, cells.y + y);
                    let tile = match outside {
                        Some(t) if self.maps.cell(page as i32, 1, cx, cy).is_none() => t,
                        _ => self.maps.get(page as i32, 1, cx, cy).into(),
                    };
                    if s.clear == Some(tile) {
                        continue;
                    }
                    let from = Rect::new(
                        s.x + tw * (tile % s.columns),
                        s.y + th * (tile / s.columns),
                        tw,
                        th,
                    );
                    let (dx, dy) = (at.0 + x * tw, at.1 + y * th);
                    if opaque && s.key == 256 {
                        self.gfx.copy(from, dx, dy);
                    } else {
                        self.gfx.copy_key(from, dx, dy, s.key);
                    }
                }
            }
        }
    }

    pub(crate) async fn cmd_v(&mut self) -> R {
        match self.byte()? {
            b'C' => {
                let [pages, x, y, w, h, tw, th] = self.values()?;
                if pages > 16 || w as i64 * i64::from(h) > 1 << 20 {
                    self.warn("VC asks for too large a map");
                    self.set_rnd(0);
                    return Ok(());
                }
                let m = &mut self.maps;
                (m.pages, m.x, m.y, m.w, m.h, m.tile_w, m.tile_h) =
                    (pages as usize, x, y, w as usize, h as usize, tw, th);
                m.cells = vec![0; m.pages * PLANES * m.w * m.h];
                m.sources = vec![Source::default(); m.pages];
                self.set_rnd(1);
            }
            b'P' => {
                let [page, x, y, columns, _, key] = self.values()?;
                if self.map_page(page) {
                    self.maps.sources[page as usize] = Source {
                        x,
                        y,
                        columns,
                        key,
                        on: true,
                        clear: None,
                    };
                }
            }
            b'S' => {
                let [page, plane, x, y, v] = self.values()?;
                if self.map_page(page) {
                    self.maps.set(page, plane, x, y, v as u16);
                }
            }
            b'G' => {
                let [page, plane, x, y] = self.values()?;
                if self.map_page(page) {
                    let inside = (0..self.maps.w as i32).contains(&x)
                        && (0..self.maps.h as i32).contains(&y);
                    let v = if inside {
                        self.maps.get(page, plane, x, y)
                    } else {
                        u16::MAX
                    };
                    self.set_rnd(v.into());
                }
            }
            b'H' => {
                let [page, x, y, w, h, max] = self.values()?;
                if self.map_page(page) && self.maps.cell(page, 1, x, y).is_some() {
                    self.maps.walk(page, x, y, w, h, max);
                }
            }
            b'F' => {
                let m = &self.maps;
                let (cells, at) = (Rect::new(0, 0, m.w as i32, m.h as i32), (m.x, m.y));
                let area = Rect::new(m.x, m.y, cells.w * m.tile_w, cells.h * m.tile_h);
                self.draw_tiles(cells, at, None, true);
                self.gfx.update(area);
            }
            b'V' => {
                let [page, on] = self.values()?;
                if self.map_page(page) {
                    self.maps.sources[page as usize].on = on == 1;
                }
            }
            c @ (b'R' | b'W') => {
                let [page, plane] = self.values()?;
                let slot = self.var()?;
                if self.map_page(page) {
                    if let Some(at) = self.maps.cell(page, plane, 0, 0) {
                        let size = self.maps.w * self.maps.h;
                        if c == b'R' {
                            let values = self.v.copy_out(slot, size);
                            self.maps.cells[at..at + size].copy_from_slice(&values);
                        } else {
                            self.v.copy_in(slot, &self.maps.cells[at..at + size]);
                        }
                    }
                }
            }
            b'E' => {
                let [x, y, w, h, outside, flag] = self.values()?;
                if flag == 1 {
                    self.missing("VE flag 1");
                }
                let m = &self.maps;
                let at = (m.x, m.y);
                let area = Rect::new(m.x, m.y, m.w as i32 * m.tile_w, m.h as i32 * m.tile_h);
                self.draw_tiles(Rect::new(x, y, w, h), at, Some(outside), false);
                self.gfx.update(area);
            }
            b'Z' => {
                let what = self.byte()?;
                let [p, q] = self.values()?;
                match what {
                    0 | 1 => {
                        if self.map_page(p) {
                            self.maps.sources[p as usize].clear = (what == 1).then_some(q);
                        }
                    }
                    2 => (self.maps.x, self.maps.y) = (p, q),
                    3 => (self.maps.tile_w, self.maps.tile_h) = (p, q),
                    _ => self.warn(format!("VZ {what} is unknown")),
                }
            }
            b'X' => {
                let [what, page, p, q] = self.values()?;
                if what < 3 && self.map_page(page) {
                    let s = &mut self.maps.sources[page as usize];
                    match what {
                        0 => (s.x, s.y) = (p, q),
                        1 => s.columns = p,
                        _ => s.key = p,
                    }
                }
            }
            b'T' => {
                let [sp, sa, sx, sy, w, h, dp, da, dx, dy] = self.values()?;
                for y in 0..h.min(1024) {
                    for x in 0..w.min(1024) {
                        let v = self.maps.get(sp, sa, sx + x, sy + y);
                        self.maps.set(dp, da, dx + x, dy + y, v);
                    }
                }
            }
            b'B' => {
                let [page, plane, x, y, w, h, v] = self.values()?;
                // Inferred: the published sources read the arguments only.
                self.missing("VB");
                for cy in y..y + h.min(1024) {
                    for cx in x..x + w.min(1024) {
                        self.maps.set(page, plane, cx, cy, v as u16);
                    }
                }
            }
            b'I' => {
                let what = self.byte()?;
                let [x, y, w, h] = self.values()?;
                match what {
                    b'C' => {
                        let m = &self.maps;
                        let at = (m.x + x * m.tile_w, m.y + y * m.tile_h);
                        let area = Rect::new(at.0, at.1, w * m.tile_w, h * m.tile_h);
                        self.draw_tiles(Rect::new(x, y, w, h), at, None, false);
                        self.gfx.update(area);
                    }
                    b'P' => self.missing("VIP"),
                    c => return self.fault(format!("unknown command VI{c:02x}")),
                }
            }
            b'J' => {
                let [_, _, _, _] = self.values()?;
                self.missing("VJ");
            }
            b'A' => self.cmd_va().await?,
            c => return self.fault(format!("unknown command V{c:02x}")),
        }
        Ok(())
    }

    // Moving sprites.

    async fn cmd_va(&mut self) -> R {
        let what = self.byte()?;
        let no = self.value()?;
        let mut out = [Slot::NONE; 2];
        let (mut p, mut q) = (0, 0);
        if what >= 10 {
            out = self.vars()?;
        } else {
            [p, q] = self.values()?;
        }
        let Some(n) = usize::try_from(no - 1).ok().filter(|&n| n < SPRITES) else {
            self.warn("VA sprite number is out of range");
            return Ok(());
        };
        let now = self.now();
        let m = &mut self.maps.movers[n];
        match what {
            0 if p == 0 => {
                m.running = false;
                if q == 0 {
                    let (keep, before) = (m.keep, m.before);
                    let (w, h) = (m.w, m.h);
                    self.gfx
                        .copy(Rect::new(keep.0, keep.1, w, h), before.0, before.1);
                    self.gfx.update(Rect::new(before.0, before.1, w, h));
                } else {
                    self.draw_mover(n);
                    self.update_mover(n);
                }
                self.maps.movers[n].draw = false;
            }
            0 => {
                m.cut = 0;
                m.started = now;
                m.cuts = q;
                m.still = q == 0 || m.from == m.to;
                m.running = true;
                m.draw = true;
                self.maps.animating = true;
                self.draw_mover(n);
                self.update_mover(n);
                if p == 2 || p == 3 {
                    self.maps.movers[n].stale = true;
                    while self.maps.movers[n].running {
                        self.advance_movers();
                        self.repaint_mover(n);
                        self.sleep(10).await?;
                        if p == 3 {
                            let key = self.held_keys();
                            if key != 0 {
                                self.set_rnd(key);
                                break;
                            }
                        }
                    }
                    self.draw_mover(n);
                    self.update_mover(n);
                }
            }
            1 => (m.at, m.before, m.from) = ((p, q), (p, q), (p, q)),
            2 => m.to = (p, q),
            3 => (m.w, m.h) = (p, q),
            4 => (m.patterns, m.interval) = (p, q * 10),
            5 => m.src = (p, q),
            6 => m.keep = (p, q),
            7 => (m.kind, m.key) = (p, q),
            10 | 11 => {
                let (a, b) = if what == 10 {
                    (m.running.into(), m.cut)
                } else {
                    m.at
                };
                self.put(out[0], a);
                self.put(out[1], b);
                self.clock_checked();
            }
            _ => self.warn(format!("VA {what} is unknown")),
        }
        Ok(())
    }

    fn draw_mover(&mut self, n: usize) {
        let m = self.maps.movers[n];
        let cell = m.cut % m.patterns.max(1);
        self.gfx
            .copy(Rect::new(m.at.0, m.at.1, m.w, m.h), m.keep.0, m.keep.1);
        // Ten patterns to a row.
        let from = Rect::new(
            m.src.0 + m.w * (cell % 10),
            m.src.1 + m.h * (cell / 10),
            m.w,
            m.h,
        );
        match m.kind {
            0 => self.gfx.copy(from, m.at.0, m.at.1),
            1 => self.gfx.copy_key(from, m.at.0, m.at.1, m.key),
            2 => self.gfx.copy_shadow(from, m.at.0, m.at.1, 255),
            _ => {}
        }
    }
    fn update_mover(&mut self, n: usize) {
        let m = self.maps.movers[n];
        self.gfx.update(Rect::new(m.at.0, m.at.1, m.w, m.h));
    }
    fn repaint_mover(&mut self, n: usize) {
        let m = self.maps.movers[n];
        if !m.stale {
            return;
        }
        if m.draw {
            self.gfx.copy(
                Rect::new(m.keep.0, m.keep.1, m.w, m.h),
                m.before.0,
                m.before.1,
            );
            self.draw_mover(n);
        }
        let old = Rect::new(m.before.0, m.before.1, m.w, m.h);
        self.gfx
            .update(old.union(Rect::new(m.at.0, m.at.1, m.w, m.h)));
        self.maps.movers[n].stale = false;
    }
    fn advance_movers(&mut self) {
        let now = self.now();
        let mut moving = false;
        for m in self.maps.movers.iter_mut().filter(|m| m.running) {
            moving = true;
            let cut = (now - m.started) as i32 / m.interval.max(1);
            if cut <= m.cut || m.stale {
                continue;
            }
            m.stale = true;
            m.cut += 1;
            m.before = m.at;
            if m.cut >= m.cuts {
                m.running = false;
            } else if !m.still {
                m.at.0 = m.from.0 + m.cut * (m.to.0 - m.from.0) / m.cuts;
                m.at.1 = m.from.1 + m.cut * (m.to.1 - m.from.1) / m.cuts;
            }
        }
        self.maps.animating = moving;
    }
    pub(crate) fn animate_units(&mut self) {
        self.advance_movers();
        for n in 0..SPRITES {
            if self.maps.movers[n].running {
                self.repaint_mover(n);
            }
        }
    }
}
