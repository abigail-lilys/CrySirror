// SPDX-License-Identifier: GPL-2.0-or-later
//! Clipped CPU operations on word-addressed images. Coordinates are in pixels,
//! with an exclusive right and bottom edge. Raw copies preserve every bit.
//! Colour operations take straight ARGB and write opaque RGB unless specified.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> i32 {
        self.x.saturating_add(self.w)
    }
    pub fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn clip(self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let r = Rect {
            x,
            y,
            w: self.right().min(other.right()).saturating_sub(x),
            h: self.bottom().min(other.bottom()).saturating_sub(y),
        };
        if r.is_empty() { Rect::default() } else { r }
    }
    pub fn union(self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect {
            x,
            y,
            w: self.right().max(other.right()).saturating_sub(x),
            h: self.bottom().max(other.bottom()).saturating_sub(y),
        }
    }
}

/// Clip a copy to both surfaces. Gives the source corner and the target area.
pub fn clip_copy(
    src: Rect,
    dx: i32,
    dy: i32,
    src_bounds: Rect,
    dst_bounds: Rect,
) -> Option<(i32, i32, Rect)> {
    // Offset both rectangles by the same delta, even if the original
    // coordinates are at opposite ends of the signed range.
    fn axis(
        s: i32,
        d: i32,
        n: i32,
        from: i32,
        end: i32,
        to: i32,
        limit: i32,
    ) -> Option<(i32, i32, i32)> {
        let (s, d) = (i64::from(s), i64::from(d));
        let lo = 0.max(i64::from(from) - s).max(i64::from(to) - d);
        let hi = i64::from(n)
            .min(i64::from(end) - s)
            .min(i64::from(limit) - d);
        (hi > lo).then(|| ((s + lo) as i32, (d + lo) as i32, (hi - lo) as i32))
    }
    let (sx, x, w) = axis(
        src.x,
        dx,
        src.w,
        src_bounds.x,
        src_bounds.right(),
        dst_bounds.x,
        dst_bounds.right(),
    )?;
    let (sy, y, h) = axis(
        src.y,
        dy,
        src.h,
        src_bounds.y,
        src_bounds.bottom(),
        dst_bounds.y,
        dst_bounds.bottom(),
    )?;
    Some((sx, sy, Rect::new(x, y, w, h)))
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}
pub const fn parts(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}
pub const fn to565(c: u32) -> u32 {
    c >> 8 & 0xf800 | c >> 5 & 0x07e0 | c >> 3 & 0x1f
}
pub const fn from565(v: u32) -> u32 {
    let (r, g, b) = (v >> 11 & 31, v >> 5 & 63, v & 31);
    (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | (b << 3 | b >> 2)
}
/// `over` on top of `under` with weight `a` of 255.
pub fn mix(over: u32, under: u32, a: u32) -> u32 {
    let one = |shift: u32| {
        let (o, u) = (over >> shift & 255, under >> shift & 255);
        ((o * a + u * (255 - a) + 127) / 255) << shift
    };
    match a {
        0 => under & 0xff_ffff,
        255.. => over & 0xff_ffff,
        _ => one(16) | one(8) | one(0),
    }
}
pub fn scale_rgb(c: u32, by: u32) -> u32 {
    if by >= 255 { c } else { mix(c, 0, by) }
}

/// Contiguous 32-bit words. Blend and filter operations use 0xAARRGGBB.
/// Keep the length of `px` equal to `w * h` when editing pixels.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Image {
    pub fn new(w: i32, h: i32, fill: u32) -> Self {
        let (w, h) = (w.clamp(0, 16384), h.clamp(0, 16384));
        Self {
            w,
            h,
            px: vec![fill; w as usize * h as usize],
        }
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }
    pub fn get(&self, x: i32, y: i32) -> u32 {
        if self.bounds().contains(x, y) {
            self.px[(y * self.w + x) as usize]
        } else {
            0
        }
    }
    /// Borrow one in-bounds row.
    pub fn row(&self, y: i32) -> &[u32] {
        let w = self.w as usize;
        &self.px[y as usize * w..][..w]
    }
    /// Mutably borrow one in-bounds run on a row.
    pub fn span(&mut self, x: i32, y: i32, w: i32) -> &mut [u32] {
        let at = (y * self.w + x) as usize;
        &mut self.px[at..at + w as usize]
    }
    pub fn fill(&mut self, r: Rect, c: u32) {
        let r = r.clip(self.bounds());
        for y in r.y..r.bottom() {
            self.span(r.x, y, r.w).fill(c);
        }
    }
    /// Run `f(target, source)` for every pixel of a clipped copy.
    pub fn zip(
        &mut self,
        src: &Image,
        area: Rect,
        dx: i32,
        dy: i32,
        mut f: impl FnMut(&mut u32, u32),
    ) {
        let Some((sx, sy, d)) = clip_copy(area, dx, dy, src.bounds(), self.bounds()) else {
            return;
        };
        for i in 0..d.h {
            let from = &src.row(sy + i)[sx as usize..(sx + d.w) as usize];
            for (t, &s) in self.span(d.x, d.y + i, d.w).iter_mut().zip(from) {
                f(t, s);
            }
        }
    }
    pub fn copy(&mut self, src: &Image, area: Rect, dx: i32, dy: i32) {
        self.zip(src, area, dx, dy, |t, s| *t = s);
    }
    /// Draw with constant weight, ignoring the source's own alpha.
    pub fn mix(&mut self, src: &Image, area: Rect, dx: i32, dy: i32, a: u32) {
        self.zip(src, area, dx, dy, |t, s| {
            *t = 0xff00_0000 | mix(s, *t, a.min(255))
        });
    }
    /// Draw with the source's alpha times `a`.
    pub fn blend(&mut self, src: &Image, area: Rect, dx: i32, dy: i32, a: u32) {
        self.zip(src, area, dx, dy, |t, s| {
            let k = (s >> 24) * a.min(255) / 255;
            *t = 0xff00_0000 | mix(s, *t, k);
        });
    }
    pub fn add(&mut self, src: &Image, area: Rect, dx: i32, dy: i32, a: u32) {
        self.zip(src, area, dx, dy, |t, s| {
            let a = a.min(255);
            let one =
                |shift: u32| ((*t >> shift & 255) + (s >> shift & 255) * a / 255).min(255) << shift;
            *t = 0xff00_0000 | one(16) | one(8) | one(0);
        });
    }
    /// Nearest-sample scaling of `from` onto `to`.
    pub fn stretch(
        &mut self,
        src: &Image,
        from: [f32; 4],
        to: Rect,
        mut f: impl FnMut(&mut u32, u32),
    ) {
        if to.is_empty() {
            return;
        }
        let d = to.clip(self.bounds());
        let (kx, ky) = (from[2] / to.w as f32, from[3] / to.h as f32);
        for y in d.y..d.bottom() {
            let sy = (from[1] + ((y - to.y) as f32 + 0.5) * ky).floor() as i32;
            if sy < 0 || sy >= src.h {
                continue;
            }
            for (i, t) in self.span(d.x, y, d.w).iter_mut().enumerate() {
                let sx = (from[0] + ((d.x - to.x) as f32 + i as f32 + 0.5) * kx).floor() as i32;
                if sx >= 0 && sx < src.w {
                    f(t, src.px[(sy * src.w + sx) as usize]);
                }
            }
        }
    }
    pub fn part(&self, r: Rect) -> Image {
        let mut out = Image::new(r.w, r.h, 0);
        out.copy(self, r, 0, 0);
        out
    }
    pub fn flip(&mut self, r: Rect, horizontal: bool, vertical: bool) {
        let r = r.clip(self.bounds());
        if horizontal {
            for y in r.y..r.bottom() {
                self.span(r.x, y, r.w).reverse();
            }
        }
        if vertical {
            for i in 0..r.h / 2 {
                for x in r.x..r.right() {
                    self.px.swap(
                        ((r.y + i) * self.w + x) as usize,
                        ((r.bottom() - 1 - i) * self.w + x) as usize,
                    );
                }
            }
        }
    }

    /// Copy inside this image. Each source word is read before it can be
    /// overwritten, including on diagonal moves and colour-keyed copies.
    pub fn copy_within(&mut self, area: Rect, dx: i32, dy: i32, key: Option<u32>) {
        copy_plane_within(&mut self.px, self.w, area, dx, dy, key);
    }

    /// Draw a line including both endpoints. Both must lie inside the image.
    pub fn line(&mut self, mut x: i32, mut y: i32, x1: i32, y1: i32, key: u32) {
        if !self.bounds().contains(x, y) || !self.bounds().contains(x1, y1) {
            return;
        }
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let (ix, iy) = ((x1 - x).signum(), (y1 - y).signum());
        let mut e = dx + dy;
        loop {
            self.px[(y * self.w + x) as usize] = key;
            if (x, y) == (x1, y1) {
                break;
            }
            let e2 = 2 * e;
            if e2 >= dy {
                e += dy;
                x += ix;
            }
            if e2 <= dx {
                e += dx;
                y += iy;
            }
        }
    }

    /// Fill a four-connected region of identical words and return its bounds.
    pub fn flood(&mut self, x: i32, y: i32, new: u32) -> Rect {
        if !self.bounds().contains(x, y) {
            return Rect::default();
        }
        let s = self;
        let old = s.get(x, y);
        if old == new {
            return Rect::default();
        }
        let (mut lo, mut hi) = ((x, y), (x, y));
        let mut stack = vec![(x, y)];
        while let Some((x, y)) = stack.pop() {
            if s.get(x, y) != old {
                continue;
            }
            let row = s.row(y);
            let mut a = x as usize;
            while a > 0 && row[a - 1] == old {
                a -= 1;
            }
            let mut b = x as usize + 1;
            while b < row.len() && row[b] == old {
                b += 1;
            }
            s.span(a as i32, y, (b - a) as i32).fill(new);
            lo = (lo.0.min(a as i32), lo.1.min(y));
            hi = (hi.0.max(b as i32 - 1), hi.1.max(y));
            for next in [y - 1, y + 1] {
                if next < 0 || next >= s.h {
                    continue;
                }
                let row = s.row(next);
                let mut inside = false;
                for (i, &v) in row[a..b].iter().enumerate() {
                    if v == old && !inside {
                        stack.push(((a + i) as i32, next));
                    }
                    inside = v == old;
                }
            }
        }
        Rect::new(lo.0, lo.1, hi.0 - lo.0 + 1, hi.1 - lo.1 + 1)
    }

    /// Fill an even-diameter disc with whole-row centres and half-column
    /// sample positions. The caller chooses how to round odd diameters.
    pub fn fill_disc(&mut self, left: i32, top: i32, radius: i32, key: u32) {
        if radius <= 0 {
            return;
        }
        let d = 2 * i64::from(radius);
        let top = i64::from(top);
        let left = i64::from(left);
        for y in top.max(0)..(top + d).min(i64::from(self.h)) {
            let dy = d - 2 * (y - top);
            let max_dx = ((d as u64).pow(2) - (dy.unsigned_abs()).pow(2)).isqrt() as i64;
            let inset = (d - max_dx) / 2;
            let x0 = (left + inset).max(0);
            let x1 = (left + d - inset).min(i64::from(self.w));
            if x1 > x0 {
                self.span(x0 as i32, y as i32, (x1 - x0) as i32).fill(key);
            }
        }
    }
}

/// Tint a clipped rectangle with constant opacity.
pub fn veil(out: &mut Image, r: Rect, c: u32, a: u32) {
    let r = r.clip(out.bounds());
    for y in r.y..r.bottom() {
        for t in out.span(r.x, y, r.w) {
            *t = 0xff00_0000 | mix(c, *t, a);
        }
    }
}

/// Draw a centred pixelation of a source whose origin maps to the destination corner.
pub fn mosaic(out: &mut Image, src: &Image, a: Rect, scale: f32, weight: u32) {
    let r = a.clip(out.bounds());
    if r.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return;
    }
    // Build the sampling table only for visible columns.
    let sample = |i: i32, n: i32| {
        let half = (n / 2) as f32;
        let cell = ((i as f32 + 0.5 - n as f32 * (1. - scale) / 2.) / scale).floor();
        (((cell + 0.5 - (half - half / scale)) * scale).floor() as i32).clamp(0, n - 1)
    };
    let xs: Vec<i32> = (r.x..r.right()).map(|x| sample(x - a.x, a.w)).collect();
    for y in r.y..r.bottom() {
        let sy = sample(y - a.y, a.h);
        for (t, &sx) in out.span(r.x, y, r.w).iter_mut().zip(&xs) {
            *t = 0xff00_0000 | mix(src.get(sx, sy), *t, weight);
        }
    }
}

/// Average each pixel with its neighbours half a stride away on both sides.
pub fn smear(src: &Image, stride: i32, down: bool) -> Image {
    let mut out = Image::new(src.w, src.h, 0xff00_0000);
    let stride = stride.max(0);
    let (back, on) = (stride / 2, (stride / 2).max(1));
    for y in 0..src.h {
        for x in 0..src.w {
            let (p, q) = if down {
                (
                    src.get(x, (y + back).min(src.h - 1)),
                    src.get(x, (y - on).max(0)),
                )
            } else {
                (
                    src.get((x + back).min(src.w - 1), y),
                    src.get((x - on).max(0), y),
                )
            };
            out.px[(y * src.w + x) as usize] =
                0xff00_0000 | ((p & 0xfe_fefe) >> 1) + ((q & 0xfe_fefe) >> 1);
        }
    }
    out
}

/// Move a rectangle within a tightly packed plane, with an optional raw key.
/// An incomplete final row is excluded. The operation uses no scratch buffer.
pub fn copy_plane_within<T: Copy + Eq>(
    pixels: &mut [T],
    width: i32,
    area: Rect,
    dx: i32,
    dy: i32,
    key: Option<T>,
) {
    if width <= 0 {
        return;
    }
    let stride = width as usize;
    let height = i32::try_from(pixels.len() / stride).unwrap_or(i32::MAX);
    let bounds = Rect::new(0, 0, width, height);
    let Some((sx, sy, d)) = clip_copy(area, dx, dy, bounds, bounds) else {
        return;
    };
    if (sx, sy) == (d.x, d.y) {
        return;
    }
    let width = d.w as usize;
    for row in 0..d.h {
        let y = if d.y > sy { d.h - 1 - row } else { row };
        let from = (sy + y) as usize * stride + sx as usize;
        let to = (d.y + y) as usize * stride + d.x as usize;
        if let Some(key) = key {
            for i in 0..width {
                let i = if to > from { width - 1 - i } else { i };
                let word = pixels[from + i];
                if word != key {
                    pixels[to + i] = word;
                }
            }
        } else {
            pixels.copy_within(from..from + width, to);
        }
    }
}
