//! CPU-side indexed image operations. Each job borrows immutable inputs and
//! owns its result or exclusively borrows its destination. No VM or device state.
#![forbid(unsafe_code)]

pub mod alice;
pub mod raster;
pub type Palette = [[u8; 3]; 256];

/// The palette entry closest to a colour.
pub fn nearest(palette: &[[u8; 3]; 256], c: [i32; 3]) -> u32 {
    let far = |p: &[u8; 3]| {
        let d = |i: usize| (c[i].clamp(0, 255) - i32::from(p[i])).pow(2);
        d(0) * 30 + d(1) * 59 + d(2) * 11
    };
    let mut best = (i32::MAX, 0);
    for (i, p) in palette.iter().enumerate() {
        let d = far(p);
        if d < best.0 {
            best = (d, i as u32);
        }
    }
    best.1
}

/// Edges that belong to the area: left, top, right, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub sx: i32,
    pub sy: i32,
    pub ex: i32,
    pub ey: i32,
}

impl Area {
    pub const fn new(sx: i32, sy: i32, ex: i32, ey: i32) -> Self {
        Self { sx, sy, ex, ey }
    }
    pub const fn sized(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self::new(x, y, x + w - 1, y + h - 1)
    }
    pub fn grow(self, by: i32) -> Self {
        Self::new(self.sx - by, self.sy - by, self.ex + by, self.ey + by)
    }
    pub fn has(self, x: i32, y: i32) -> bool {
        (self.sx..=self.ex).contains(&x) && (self.sy..=self.ey).contains(&y)
    }
}

/// A rectangle of indices with optional RGB overrides. Use set, fill or
/// draw to replace direct colours. The index plane alone is suitable for
/// serializing indexed-only resources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sheet {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub px: Vec<u8>,
    /// Index that is not drawn.
    pub clear: Option<u8>,
    // Allocated only when a direct-colour pixel is written. Alpha 0 selects
    // the index plane, including when the palette changes after drawing.
    direct: Vec<[u8; 4]>,
}

impl Sheet {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        let (w, h) = (w.clamp(0, 4096), h.clamp(0, 4096));
        Self {
            x,
            y,
            w,
            h,
            px: vec![0; (w * h) as usize],
            ..Self::default()
        }
    }
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize]
        } else {
            0
        }
    }
    pub fn set(&mut self, x: i32, y: i32, v: u8) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            let at = (y * self.w + x) as usize;
            self.px[at] = v;
            if let Some(p) = self.direct.get_mut(at) {
                p[3] = 0;
            }
        }
    }
    pub fn fill(&mut self, a: Area, v: u8) {
        let (left, right) = (a.sx.max(0), a.ex.min(self.w - 1));
        for y in a.sy.max(0)..=a.ey.min(self.h - 1) {
            if left <= right {
                let row = (y * self.w) as usize;
                let range = row + left as usize..=row + right as usize;
                self.px[range.clone()].fill(v);
                if !self.direct.is_empty() {
                    self.direct[range].fill([0; 4]);
                }
            }
        }
    }
    pub fn outline(&mut self, a: Area, v: u8) {
        for edge in [
            Area { ey: a.sy, ..a },
            Area { sy: a.ey, ..a },
            Area { ex: a.sx, ..a },
            Area { sx: a.ex, ..a },
        ] {
            self.fill(edge, v);
        }
    }
    /// Paint alternating pixels, with the phase anchored at the unclipped origin.
    pub fn checkerboard(&mut self, a: Area, v: u8) {
        for y in a.sy.max(0)..=a.ey.min(self.h - 1) {
            let left = a.sx.max(0);
            if left >= self.w {
                continue;
            }
            let offset = (left ^ a.sx ^ y ^ a.sy) & 1;
            for x in (left + offset..=a.ex.min(self.w - 1)).step_by(2) {
                self.set(x, y, v);
            }
        }
    }
    /// Construct a validated plane without copying the decoded indices.
    pub fn indexed(x: i32, y: i32, w: i32, h: i32, px: Vec<u8>, clear: Option<u8>) -> Option<Self> {
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || px.len() != (w * h) as usize {
            return None;
        }
        Some(Self {
            x,
            y,
            w,
            h,
            px,
            clear,
            ..Self::default()
        })
    }

    /// Opaque RGB bytes in display order. Direct pixels survive palette edits.
    pub fn rgb(w: i32, h: i32, rgb: &[u8]) -> Option<Self> {
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || rgb.len() != (w * h * 3) as usize
        {
            return None;
        }
        let mut s = Self::new(0, 0, w, h);
        s.direct = rgb
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2], 255])
            .collect();
        Some(s)
    }
    fn direct_at(&self, at: usize) -> Option<[u8; 4]> {
        self.direct.get(at).copied().filter(|p| p[3] != 0)
    }
    fn put_rgb(&mut self, at: usize, p: [u8; 4]) {
        if self.direct.is_empty() {
            self.direct.resize(self.px.len(), [0; 4]);
        }
        self.direct[at] = p;
        self.px[at] = 0;
    }
    pub fn whole(&self) -> Area {
        Area::sized(0, 0, self.w, self.h)
    }
    pub fn part(&self, a: Area) -> Sheet {
        let extent = |lo: i32, hi: i32| hi.saturating_sub(lo).saturating_add(1);
        let mut out = Self::new(a.sx, a.sy, extent(a.sx, a.ex), extent(a.sy, a.ey));
        out.draw_but(self, a, 0, 0, None);
        out
    }
    pub fn draw(&mut self, from: &Sheet, area: Area, dx: i32, dy: i32) {
        self.draw_but(from, area, dx, dy, from.clear);
    }
    /// Clip both sides before touching any pixels. A colour key compares
    /// indices only, never the placeholder byte under a direct pixel.
    pub fn draw_but(&mut self, from: &Sheet, area: Area, dx: i32, dy: i32, clear: Option<u8>) {
        let Some([sx, sy, tx, ty, w, h]) = self.clip(from, area, dx, dy) else {
            return;
        };
        for y in 0..h {
            let start = ((sy + y) * from.w + sx) as usize;
            let dest = ((ty + y) * self.w + tx) as usize;
            if from.direct.is_empty() && clear.is_none() {
                let range = dest..dest + w as usize;
                self.px[range.clone()].copy_from_slice(&from.px[start..start + w as usize]);
                if !self.direct.is_empty() {
                    self.direct[range].fill([0; 4]);
                }
                continue;
            }
            for x in 0..w as usize {
                if let Some(c) = from.direct_at(start + x) {
                    self.put_rgb(dest + x, c);
                } else {
                    let index = from.px[start + x];
                    if clear != Some(index) {
                        self.set(tx + x as i32, ty + y, index);
                    }
                }
            }
        }
    }
    /// Snapshot only the intersection so overlapping copies read old pixels.
    pub fn copy_within(&mut self, area: Area, dx: i32, dy: i32, clear: Option<u8>) {
        let Some([sx, sy, tx, ty, w, h]) = self.clip(self, area, dx, dy) else {
            return;
        };
        let part = self.part(Area::sized(sx, sy, w, h));
        self.draw_but(&part, part.whole(), tx, ty, clear);
    }
    fn clip(&self, from: &Sheet, a: Area, dx: i32, dy: i32) -> Option<[i32; 6]> {
        let axis = |lo: i32, hi: i32, to: i32, src: i32, dst: i32| {
            let (lo, to) = (i64::from(lo), i64::from(to));
            let first = 0.max(-lo).max(-to);
            let end = (i64::from(hi) + 1 - lo)
                .min(i64::from(src) - lo)
                .min(i64::from(dst) - to);
            (first < end).then_some((
                (lo + first) as i32,
                (to + first) as i32,
                (end - first) as i32,
            ))
        };
        let (sx, tx, w) = axis(a.sx, a.ex, dx, from.w, self.w)?;
        let (sy, ty, h) = axis(a.sy, a.ey, dy, from.h, self.h)?;
        Some([sx, sy, tx, ty, w, h])
    }
    /// Flood fill within the visible rows. Direct RGB compares by value.
    pub fn paint(&mut self, x: i32, y: i32, color: u8, height: i32) {
        let height = height.min(self.h);
        let sample = |s: &Self, x: i32, y: i32| (s.get(x, y), s.direct_at((y * s.w + x) as usize));
        if !(0..self.w).contains(&x) || !(0..height).contains(&y) {
            return;
        }
        let old = sample(self, x, y);
        if old == (color, None) {
            return;
        }
        let mut open = vec![(x, y)];
        while let Some((x, y)) = open.pop() {
            if sample(self, x, y) != old {
                continue;
            }
            let mut left = x;
            while left > 0 && sample(self, left - 1, y) == old {
                left -= 1;
            }
            let mut right = x;
            while right + 1 < self.w && sample(self, right + 1, y) == old {
                right += 1;
            }
            self.fill(Area::new(left, y, right, y), color);
            for next in [y - 1, y + 1] {
                if !(0..height).contains(&next) {
                    continue;
                }
                let mut inside = false;
                for x in left..=right {
                    let same = sample(self, x, next) == old;
                    if same && !inside {
                        open.push((x, next));
                    }
                    inside = same;
                }
            }
        }
    }
    /// Composite 8-bit glyph coverage in eight steps, preserving direct backgrounds.
    pub fn coverage(
        &mut self,
        palette: &Palette,
        color: u8,
        (x, y): (i32, i32),
        (w, h): (i32, i32),
        mask: &[u8],
    ) {
        if w <= 0 || h <= 0 || w.checked_mul(h).map(|n| n as usize) != Some(mask.len()) {
            return;
        }
        let mut blend = Coverage::new(palette, color);
        for ty in y.max(0)..y.saturating_add(h).min(self.h) {
            for tx in x.max(0)..x.saturating_add(w).min(self.w) {
                let a = mask[((ty - y) * w + (tx - x)) as usize];
                if a < 32 {
                    continue;
                }
                let at = (ty * self.w + tx) as usize;
                if a < 224
                    && let Some([r, g, b, _]) = self.direct_at(at)
                {
                    let [r, g, b] = blend.mix([r, g, b], a >> 5);
                    self.put_rgb(at, [r, g, b, 255]);
                } else {
                    self.set(tx, ty, blend.blend(self.px[at], a));
                }
            }
        }
    }
    /// Scale a packed MSB-first 16 × 16 monochrome glyph.
    pub fn bitmap16(&mut self, rows: &[u8; 32], x: i32, y: i32, size: i32, color: u8) {
        if size <= 0 {
            return;
        }
        let scale = |i: i32| (i64::from(i) * 16 / i64::from(size)) as usize;
        for ty in y.max(0)..y.saturating_add(size).min(self.h) {
            let by = scale(ty - y);
            for tx in x.max(0)..x.saturating_add(size).min(self.w) {
                let bx = scale(tx - x);
                if rows[by * 2 + bx / 8] & (0x80 >> (bx % 8)) != 0 {
                    self.set(tx, ty, color);
                }
            }
        }
    }
    /// Resolve a scrolled viewport with horizontal nearest-neighbour scaling
    /// and a uniform fade. The surface and palette remain unchanged.
    pub fn rgba(
        &self,
        palette: &Palette,
        (own, wide): (i32, i32),
        height: i32,
        scroll: i32,
        cover: u8,
        fade: u8,
    ) -> Option<Vec<u8>> {
        if !(1..=self.w).contains(&own)
            || !(1..=4096).contains(&wide)
            || !(1..=self.h).contains(&height)
        {
            return None;
        }
        let level = u32::from(fade);
        let fade_pixel = |c: [u8; 3]| {
            let [r, g, b] = c.map(|v| {
                ((u32::from(v) * (255 - level) + u32::from(cover) * level + 127) / 255) as u8
            });
            [r, g, b, 255]
        };
        let colors = palette.map(fade_pixel);
        let empty = fade_pixel([0; 3]);
        let mut out = Vec::with_capacity((wide * height * 4) as usize);
        for y in 0..height {
            let sy = y.saturating_add(scroll);
            for x in 0..wide {
                if !(0..height).contains(&sy) {
                    out.extend(empty);
                    continue;
                }
                let at = (sy * self.w + x * own / wide) as usize;
                out.extend(match self.direct_at(at) {
                    Some([r, g, b, _]) => fade_pixel([r, g, b]),
                    None => colors[self.px[at] as usize],
                });
            }
        }
        Some(out)
    }
}

/// A per-run cache for one foreground colour and one immutable palette.
pub struct Coverage<'a> {
    palette: &'a Palette,
    color: u8,
    known: [[Option<u8>; 256]; 6],
}
impl<'a> Coverage<'a> {
    pub fn new(palette: &'a Palette, color: u8) -> Self {
        Self {
            palette,
            color,
            known: [[None; 256]; 6],
        }
    }
    fn mix(&self, under: [u8; 3], step: u8) -> [u8; 3] {
        let fg = self.palette[self.color as usize];
        let a = u16::from(step);
        [0, 1, 2].map(|i| ((u16::from(fg[i]) * a + u16::from(under[i]) * (7 - a)) / 7) as u8)
    }
    pub fn blend(&mut self, under: u8, alpha: u8) -> u8 {
        let a = alpha >> 5;
        if a == 0 {
            return under;
        }
        if a == 7 {
            return self.color;
        }
        let (i, j) = (usize::from(a - 1), usize::from(under));
        if let Some(v) = self.known[i][j] {
            return v;
        }
        let mixed = self.mix(self.palette[j], a);
        let v = nearest(self.palette, mixed.map(i32::from)) as u8;
        self.known[i][j] = Some(v);
        v
    }
}
