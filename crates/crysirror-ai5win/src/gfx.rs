//! Drawing surfaces, the palette, and the picture that the player sees.
//!
//! Scripts read their surfaces back: they swap parts, move pictures from one
//! to another and test colours. So these are plain memory here, and the host
//! gets the finished picture.

use crate::formats::picture::{Palette, Picture, Pixels, from555};

/// Alpha of a full pixel.
const FULL: u32 = 0xff00_0000;
const COLOR: u32 = 0x00ff_ffff;

/// How the numbers of a title name a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// Palette indices.
    Indexed,
    /// Five bits per part.
    High,
    /// Blue in the high byte.
    True,
    /// Red in the high byte, and surfaces with alpha.
    Alpha,
}

impl Depth {
    pub fn is_true(self) -> bool {
        matches!(self, Self::True | Self::Alpha)
    }
    pub fn color(self, c: u32) -> u32 {
        match self {
            Self::Indexed => c & 0xff,
            Self::High => from555(c as u16),
            Self::True => FULL | (c & 0xff) << 16 | c & 0xff00 | c >> 16 & 0xff,
            Self::Alpha => FULL | c & COLOR,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub const fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    /// From corners that both belong to the area.
    pub fn corners(x: i32, y: i32, right: i32, bottom: i32) -> Self {
        rect(x, y, right - x + 1, bottom - y + 1)
    }
    pub fn clip(self, w: i32, h: i32) -> Option<Self> {
        let (x, y) = (self.x.max(0), self.y.max(0));
        let r = rect(
            x,
            y,
            (self.x + self.w).min(w) - x,
            (self.y + self.h).min(h) - y,
        );
        (r.w > 0 && r.h > 0).then_some(r)
    }
    pub fn has(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
    fn rows(self, stride: i32) -> impl Iterator<Item = std::ops::Range<usize>> {
        (self.y..self.y + self.h).map(move |y| {
            let at = (y * stride + self.x) as usize;
            at..at + self.w as usize
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Surface {
    pub w: i32,
    pub h: i32,
    /// Palette indices, or alpha, red, green and blue.
    pub px: Vec<u32>,
}

impl Surface {
    pub fn new(w: i32, h: i32, fill: u32) -> Self {
        Self {
            w,
            h,
            px: vec![fill; (w * h) as usize],
        }
    }
    pub fn at(&self, x: i32, y: i32) -> u32 {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize]
        } else {
            0
        }
    }
    pub fn set(&mut self, x: i32, y: i32, c: u32) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize] = c;
        }
    }
    pub(crate) fn each(&mut self, r: Rect, mut f: impl FnMut(&mut u32)) {
        if let Some(r) = r.clip(self.w, self.h) {
            for row in r.rows(self.w) {
                self.px[row].iter_mut().for_each(&mut f);
            }
        }
    }
}

/// A picture above the screen, with its own transparency.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub shown: bool,
    pub surface: Surface,
}

pub const OVERLAYS: usize = 8;

/// A masked sprite drawn from a live surface at presentation time.
pub(crate) struct Sprite {
    pub surface: usize,
    pub source: Rect,
    pub at: (i32, i32),
    pub mask: u32,
}

pub struct Gfx {
    pub depth: Depth,
    pub view: (i32, i32),
    pub surfaces: Vec<Surface>,
    /// The surface that is on the screen, and its first visible point.
    pub screen: usize,
    pub origin: (i32, i32),
    /// Moves the picture on the screen.
    pub shift: (i32, i32),
    /// Rows by which the picture is stretched, or squeezed when negative.
    pub stretch: i32,
    pub palette: Palette,
    pub overlays: Vec<Overlay>,
    /// One colour over everything, and how much of it.
    veil: Option<(u32, u8)>,
    /// The last picture stays while the surfaces change.
    frozen: Option<Vec<u32>>,
    pub dirty: bool,
    /// A surface number that no surface has.
    pub wrong: Option<usize>,
    nearest: Vec<u16>,
}

pub fn mix(new: u32, old: u32, a: u32) -> u32 {
    let one =
        |s: u32| ((a + 1) * (new >> s & 255) + (256 - a) * (old >> s & 255) >> 8).min(255) << s;
    FULL | one(16) | one(8) | one(0)
}
/// The same with a rounded division.
fn mix255(new: u32, old: u32, a: u32) -> u32 {
    let one = |s: u32| (((new >> s & 255) * a + (old >> s & 255) * (255 - a) + 127) / 255) << s;
    one(16) | one(8) | one(0)
}
/// Put a pixel with alpha over another one.
pub fn over(new: u32, old: u32) -> u32 {
    let a = new >> 24;
    match a {
        0 => old,
        255 => new,
        _ => {
            let (inv, under) = (255 - a, old >> 24);
            let out = a + (under * inv + 127) / 255;
            if under == 255 {
                return FULL | mix255(new, old, a);
            }
            if under == 0 {
                return new;
            }
            let one = |s: u32| {
                ((new >> s & 255) * a * 255 + (old >> s & 255) * under * inv + out * 127)
                    / (out * 255)
            };
            out << 24 | one(16) << 16 | one(8) << 8 | one(0)
        }
    }
}
pub fn pack(c: [u8; 3]) -> u32 {
    FULL | u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])
}
pub fn unpack(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

impl Gfx {
    pub fn new(depth: Depth, view: (i32, i32), sizes: &[(i32, i32)]) -> Self {
        let empty = if depth == Depth::Indexed { 0 } else { FULL };
        Self {
            depth,
            view,
            surfaces: sizes
                .iter()
                .map(|&(w, h)| Surface::new(w, h, empty))
                .collect(),
            screen: 0,
            origin: (0, 0),
            shift: (0, 0),
            stretch: 0,
            palette: [[0; 3]; 256],
            overlays: (0..OVERLAYS)
                .map(|_| Overlay {
                    shown: false,
                    surface: Surface::new(view.0, view.1, 0),
                })
                .collect(),
            veil: None,
            frozen: None,
            dirty: true,
            wrong: None,
            nearest: Vec::new(),
        }
    }

    /// A surface by its number. A wrong number means the first one.
    fn index(&mut self, i: usize) -> usize {
        if i < self.surfaces.len() {
            return i;
        }
        self.wrong = Some(i);
        0
    }
    pub fn surface(&mut self, i: usize) -> &mut Surface {
        let i = self.index(i);
        self.dirty |= i == self.screen;
        &mut self.surfaces[i]
    }
    /// Colour of a pixel as red, green and blue.
    pub fn shown_color(&self, c: u32) -> u32 {
        match self.depth {
            Depth::Indexed => pack(self.palette[(c & 255) as usize]),
            _ => FULL | c,
        }
    }

    /// Clip a copy against both surfaces.
    fn clip(from: (i32, i32), to: (i32, i32), s: Rect, x: i32, y: i32) -> Option<(Rect, i32, i32)> {
        let (mut s, mut x, mut y) = (s, x, y);
        if s.x < 0 {
            (s.w, x, s.x) = (s.w + s.x, x - s.x, 0);
        }
        if s.y < 0 {
            (s.h, y, s.y) = (s.h + s.y, y - s.y, 0);
        }
        if x < 0 {
            (s.w, s.x, x) = (s.w + x, s.x - x, 0);
        }
        if y < 0 {
            (s.h, s.y, y) = (s.h + y, s.y - y, 0);
        }
        s.w = s.w.min(from.0 - s.x).min(to.0 - x);
        s.h = s.h.min(from.1 - s.y).min(to.1 - y);
        (s.w > 0 && s.h > 0).then_some((s, x, y))
    }

    /// Replace an overlay with a clipped surface region. Preserve source
    /// alpha for text, or replace it with a uniform opacity for opaque art.
    pub(crate) fn place_overlay(
        &mut self,
        layer: usize,
        from: usize,
        rect: Rect,
        (x, y): (i32, i32),
        opacity: Option<u8>,
    ) {
        self.dirty = true;
        let source = &self.surfaces[from];
        let overlay = &mut self.overlays[layer];
        overlay.shown = false;
        let target = &mut overlay.surface;
        let Some((r, x, y)) = Self::clip((source.w, source.h), (target.w, target.h), rect, x, y)
        else {
            return;
        };
        target.px.fill(0);
        let dst = Rect { x, y, ..r };
        for (a, b) in r.rows(source.w).zip(dst.rows(target.w)) {
            let row = &mut target.px[b];
            row.copy_from_slice(&source.px[a]);
            if let Some(alpha) = opacity {
                for c in row {
                    *c = (*c & COLOR) | (u32::from(alpha) << 24);
                }
            }
        }
        overlay.shown = true;
    }

    /// Write each pixel of an area through `f(new, old)`.
    pub fn combine(
        &mut self,
        from: usize,
        s: Rect,
        to: usize,
        (x, y): (i32, i32),
        mut f: impl FnMut(u32, u32) -> u32,
    ) {
        let (from, to) = (self.index(from), self.index(to));
        let size = |i: usize| (self.surfaces[i].w, self.surfaces[i].h);
        let Some((s, x, y)) = Self::clip(size(from), size(to), s, x, y) else {
            return;
        };
        self.dirty |= to == self.screen;
        // An area may lie over its own target.
        let part: Vec<u32> = s
            .rows(self.surfaces[from].w)
            .flat_map(|row| &self.surfaces[from].px[row])
            .copied()
            .collect();
        let t = &mut self.surfaces[to];
        let rows = rect(x, y, s.w, s.h).rows(t.w);
        for (row, new) in rows.zip(part.chunks(s.w as usize)) {
            for (old, &new) in t.px[row].iter_mut().zip(new) {
                *old = f(new, *old);
            }
        }
    }

    pub fn copy(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32)) {
        match self.depth {
            // The alpha stays what it was.
            Depth::Alpha => self.combine(from, s, to, at, |n, o| o & FULL | n & COLOR),
            _ => self.combine(from, s, to, at, |n, _| n),
        }
    }
    pub fn copy_masked(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32), mask: u32) {
        let mask = self.depth.color(mask) & COLOR;
        match self.depth {
            Depth::Alpha => self.combine(from, s, to, at, |n, o| {
                if n & COLOR == mask {
                    o
                } else {
                    o & FULL | n & COLOR
                }
            }),
            _ => self.combine(
                from,
                s,
                to,
                at,
                |n, o| if n & COLOR == mask { o } else { n },
            ),
        }
    }
    /// Leave out colour 0, and what lies on colours up to `above`.
    pub fn copy_behind(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32), above: u32) {
        self.combine(
            from,
            s,
            to,
            at,
            |n, o| if n != 0 && o > above { n } else { o },
        );
    }
    /// The same, with the alpha.
    pub fn copy_masked_alpha(
        &mut self,
        from: usize,
        s: Rect,
        to: usize,
        at: (i32, i32),
        mask: u32,
    ) {
        let mask = self.depth.color(mask) & COLOR;
        self.combine(
            from,
            s,
            to,
            at,
            |n, o| if n & COLOR == mask { o } else { n },
        );
    }
    pub fn copy_with_alpha(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32)) {
        self.combine(from, s, to, at, |n, _| n);
    }
    /// Mix by the alpha of the source.
    pub fn copy_over(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32)) {
        self.combine(from, s, to, at, |n, o| {
            let a = n >> 24;
            match a {
                0 => o,
                255 => n,
                _ => (a + ((o >> 24) * (255 - a) + 127) / 255).min(255) << 24 | mix255(n, o, a),
            }
        });
    }
    pub fn swap(&mut self, from: usize, s: Rect, to: usize, (x, y): (i32, i32)) {
        let (from, to) = (self.index(from), self.index(to));
        let size = |i: usize| (self.surfaces[i].w, self.surfaces[i].h);
        let Some((s, x, y)) = Self::clip(size(from), size(to), s, x, y) else {
            return;
        };
        self.dirty |= from == self.screen || to == self.screen;
        for row in 0..s.h {
            for col in 0..s.w {
                let a = ((s.y + row) * self.surfaces[from].w + s.x + col) as usize;
                let b = ((y + row) * self.surfaces[to].w + x + col) as usize;
                let kept = self.surfaces[from].px[a];
                self.surfaces[from].px[a] = std::mem::replace(&mut self.surfaces[to].px[b], kept);
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn compose(
        &mut self,
        front: usize,
        s: Rect,
        back: usize,
        at: (i32, i32),
        to: usize,
        place: (i32, i32),
        mask: u32,
    ) {
        self.copy(back, rect(at.0, at.1, s.w, s.h), to, place);
        self.copy_masked(front, s, to, place, mask);
    }
    pub fn blend(&mut self, from: usize, s: Rect, to: usize, at: (i32, i32), a: u32) {
        self.combine(from, s, to, at, |n, o| {
            let c = mix255(n, o, a.min(255));
            o & FULL | c
        });
    }
    /// Mix by a table of steps: none, one to `most`, or all.
    pub fn blend_table(
        &mut self,
        from: usize,
        s: Rect,
        to: usize,
        at: (i32, i32),
        table: &[u8],
        most: u8,
    ) {
        let step = if most > 7 { 16 } else { 32 };
        let mut table = table.iter();
        self.combine(from, s, to, at, |n, o| {
            match table.next().copied().unwrap_or(0) {
                0 => o,
                v if v > most => n,
                v => mix(n, o, u32::from(v) * step - step / 2),
            }
        });
    }
    /// Mix `a` and `b` into a third place by a table that covers surface `a`.
    pub fn blend_two(
        &mut self,
        a: (usize, Rect),
        b: (usize, i32, i32),
        to: (usize, i32, i32),
        table: (&[u8], i32),
    ) {
        let (ai, bi) = (self.index(a.0), self.index(b.0));
        let s = a.1;
        let mut made = Surface::new(s.w.max(0), s.h.max(0), 0);
        for y in 0..s.h {
            for x in 0..s.w {
                let old = self.surfaces[ai].at(s.x + x, s.y + y);
                let new = self.surfaces[bi].at(b.1 + x, b.2 + y);
                let i = (s.y + y) * table.1 + s.x + x;
                let c = match table.0.get(i as usize).copied().unwrap_or(0) {
                    0 => old,
                    v @ 1..=7 => mix(new, old, u32::from(v) * 32 - 16),
                    _ => new,
                };
                made.px[(y * s.w + x) as usize] = c;
            }
        }
        let t = self.surface(to.0);
        for y in 0..s.h {
            for x in 0..s.w {
                t.set(to.1 + x, to.2 + y, made.px[(y * s.w + x) as usize]);
            }
        }
    }

    pub fn fill(&mut self, i: usize, r: Rect, c: u32) {
        let c = self.depth.color(c);
        match self.depth {
            Depth::Alpha => self.surface(i).each(r, |p| *p = *p & FULL | c & COLOR),
            _ => self.surface(i).each(r, |p| *p = c),
        }
    }
    pub fn fill_alpha(&mut self, i: usize, r: Rect, a: u8) {
        self.surface(i)
            .each(r, |p| *p = *p & COLOR | u32::from(a) << 24);
    }
    pub fn blend_fill(&mut self, i: usize, r: Rect, c: u32, a: u8) {
        let c = self.depth.color(c);
        self.surface(i)
            .each(r, |p| *p = *p & FULL | mix(c, *p, a.into()) & COLOR);
    }
    pub fn swap_colors(&mut self, i: usize, r: Rect, a: u32, b: u32) {
        let (a, b) = (self.depth.color(a), self.depth.color(b));
        if self.depth == Depth::Indexed {
            self.surface(i).each(r, |p| {
                if *p == a {
                    *p = b;
                } else if *p == b {
                    *p = a;
                }
            });
        } else {
            // Text on a plain ground: all that is not the one is the other.
            self.surface(i)
                .each(r, |p| *p = if *p == b { a } else { b });
        }
    }
    pub fn invert(&mut self, i: usize, r: Rect) {
        self.surface(i).each(r, |p| *p ^= 15);
    }

    /// Draw a decoded picture.
    pub fn draw(&mut self, i: usize, p: &Picture, x: i32, y: i32) {
        let depth = self.depth;
        if depth == Depth::Indexed && matches!(p.pixels, Pixels::Direct(_)) {
            self.nearest = vec![u16::MAX; 0x8000];
        }
        let palette = self.palette;
        let mut nearest = std::mem::take(&mut self.nearest);
        let s = self.surface(i);
        let shown = rect(x, y, p.w as i32, p.h as i32).clip(s.w, s.h);
        for ty in shown.map_or(0..0, |r| r.y..r.y + r.h) {
            let r = shown.unwrap_or_default();
            for tx in r.x..r.x + r.w {
                let at = (ty - y) as usize * p.w + (tx - x) as usize;
                let t = &mut s.px[(ty * s.w + tx) as usize];
                *t = match (&p.pixels, depth) {
                    (Pixels::Indexed(px, _), Depth::Indexed) => px[at].into(),
                    (Pixels::Indexed(px, colors), _) => pack(colors[usize::from(px[at])]),
                    (Pixels::Direct(px), Depth::Indexed) => near(&mut nearest, &palette, px[at]),
                    (Pixels::Direct(px), Depth::Alpha) => px[at] | if p.alpha { 0 } else { FULL },
                    (Pixels::Direct(px), _) if p.alpha => over(px[at], FULL | *t),
                    (Pixels::Direct(px), _) => FULL | px[at],
                };
            }
        }
    }

    // The screen.

    /// Keep the last picture on the screen.
    pub fn freeze(&mut self) {
        if self.frozen.is_none() {
            self.frozen = Some(self.compose_view());
        }
    }
    pub fn unfreeze(&mut self) {
        self.frozen = None;
        self.dirty = true;
    }
    pub fn hidden(&self) -> bool {
        self.frozen.is_some() || matches!(self.veil, Some((_, 255)))
    }
    /// Cover the screen with a colour. None shows it again.
    pub fn cover(&mut self, veil: Option<(u32, u8)>) {
        self.frozen = None;
        self.veil = veil;
        self.dirty = true;
    }
    pub fn covered(&self) -> Option<(u32, u8)> {
        self.veil
    }
    /// The colour that a number means now.
    pub fn solid(&self, c: u32) -> u32 {
        self.shown_color(self.depth.color(c))
    }

    fn compose_view(&self) -> Vec<u32> {
        let (w, h) = self.view;
        let s = &self.surfaces[self.screen];
        let (shift, origin) = (self.shift, self.origin);
        let mut out = vec![FULL; (w * h) as usize];
        // First and last row of the stretched picture.
        let (first, rows, top, high) = match self.stretch {
            0 => (0, h, 0, h),
            m if m < 0 => (0, (h + m).max(1), m, h),
            m => (0, (h - m).max(1), m, h),
        };
        for y in 0..h {
            let from = if self.stretch == 0 {
                y - shift.1
            } else {
                first + (y - top) * rows / high.max(1)
            };
            if !(0..h).contains(&from) {
                continue;
            }
            for x in 0..w {
                let fx = x - shift.0;
                if (0..w).contains(&fx) {
                    out[(y * w + x) as usize] =
                        self.shown_color(s.at(fx + origin.0, from + origin.1));
                }
            }
        }
        for o in self.overlays.iter().filter(|o| o.shown) {
            for (t, &c) in out.iter_mut().zip(&o.surface.px) {
                *t = over(c, *t);
            }
        }
        out
    }
    /// The picture for the host.
    pub fn picture(&self) -> Vec<u32> {
        self.picture_with(None)
    }
    pub(crate) fn picture_with(&self, sprite: Option<Sprite>) -> Vec<u32> {
        let mut out = match (&self.frozen, self.veil) {
            (Some(kept), _) => kept.clone(),
            (_, Some((c, 255))) => return vec![c | FULL; (self.view.0 * self.view.1) as usize],
            _ => self.compose_view(),
        };
        if let Some(sprite) = sprite
            && let Some(src) = self.surfaces.get(sprite.surface)
            && let Some((r, x, y)) = Self::clip(
                (src.w, src.h),
                self.view,
                sprite.source,
                sprite.at.0,
                sprite.at.1,
            )
        {
            for dy in 0..r.h {
                let dst = ((y + dy) * self.view.0 + x) as usize;
                for dx in 0..r.w {
                    let pixel = src.at(r.x + dx, r.y + dy);
                    if pixel != sprite.mask {
                        out[dst + dx as usize] = self.shown_color(pixel);
                    }
                }
            }
        }
        if let Some((c, a)) = self.veil {
            out.iter_mut()
                .for_each(|p| *p = FULL | mix255(c, *p, a.into()));
        }
        out
    }

    pub fn set_palette(&mut self, colors: &[[u8; 3]], start: usize) {
        for (t, c) in self.palette.iter_mut().skip(start).zip(colors) {
            *t = *c;
        }
        self.dirty = true;
    }
}

/// Closest palette entry, as the scripts expect it for five bits per part.
fn near(known: &mut [u16], palette: &Palette, c: u32) -> u32 {
    let [r, g, b] = unpack(c).map(|v| usize::from(v >> 3));
    let key = r << 10 | g << 5 | b;
    if known[key] == u16::MAX {
        let want = [r, g, b].map(|v| (v << 3 | v >> 2) as i32);
        let far = |p: &[u8; 3]| {
            (0..3)
                .map(|i| (want[i] - i32::from(p[i])).pow(2))
                .sum::<i32>()
        };
        known[key] = (0..256).min_by_key(|&i| far(&palette[i])).unwrap_or(0) as u16;
    }
    known[key].into()
}
