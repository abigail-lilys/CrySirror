//! Native surface depth, palette timing, shadow plane and view policy.
//! The VM chooses coordinates and raw keys before calling shared raster operations.

use crate::io::{Picture, Pixels};
pub(crate) use crysirror_indexed::Palette;
pub use crysirror_indexed::raster::{Image, Rect};
pub(crate) use crysirror_indexed::raster::{clip_copy, from565, mix, parts, rgb, scale_rgb, to565};

/// Pixels cut out of the surface, in its own format.
#[derive(Clone)]
pub struct Region(Image);

/// The off-screen surface scripts draw on. `raw` holds palette indices, RGB565
/// words or RGB triples, one per element, depending on `depth`.
pub struct Surface {
    pub depth: u8,
    pub raw: Image,
    /// Separate shadow plane. Empty in the indexed mode.
    pub alpha: Vec<u8>,
}

/// The surface, its palettes, and the picture on the window.
pub struct Gfx {
    pub surface: Surface,
    /// The palette scripts edit.
    pub palette: Palette,
    /// The palette drawing and display use.
    pub active: Palette,
    pub palette_changed: bool,
    pub view: Rect,
    pub screen: Image,
    pub dirty: bool,
    pub expose: bool,
    pub faded: bool,
}

/// Which bits a shadow copy moves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plane {
    High,
    Low,
    Red,
    Green,
    Blue,
}

fn initial_palette() -> Palette {
    let mut p = [[0; 3]; 256];
    let low: [[u8; 3]; 10] = [
        [0, 0, 0],
        [128, 0, 0],
        [0, 128, 0],
        [128, 128, 0],
        [0, 0, 128],
        [128, 0, 128],
        [0, 128, 128],
        [192, 192, 192],
        [192, 220, 192],
        [166, 202, 240],
    ];
    let high: [[u8; 3]; 10] = [
        [255, 251, 240],
        [160, 160, 164],
        [128, 128, 128],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [0, 0, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];
    p[..10].copy_from_slice(&low);
    p[246..].copy_from_slice(&high);
    p[15] = [255; 3];
    p
}

impl Default for Gfx {
    fn default() -> Self {
        let palette = initial_palette();
        Self {
            surface: Surface {
                depth: 8,
                raw: Image::new(640, 480, 0),
                alpha: Vec::new(),
            },
            palette,
            active: palette,
            palette_changed: false,
            view: Rect::new(0, 0, 640, 480),
            screen: Image::new(640, 480, 0xff00_0000),
            dirty: true,
            expose: true,
            faded: false,
        }
    }
}

impl Gfx {
    pub(crate) fn reset_palette(&mut self) {
        self.palette = initial_palette();
        self.active = self.palette;
        self.palette_changed = true;
    }
    pub fn width(&self) -> i32 {
        self.surface.raw.w
    }
    pub fn height(&self) -> i32 {
        self.surface.raw.h
    }
    pub fn depth(&self) -> u8 {
        self.surface.depth
    }
    pub(crate) fn set_world(&mut self, w: i32, h: i32, depth: u8) {
        self.surface.depth = depth;
        self.surface.raw = Image::new(w, h, 0);
        self.surface.alpha = if depth > 8 {
            vec![255; self.surface.raw.px.len()]
        } else {
            Vec::new()
        };
        self.faded = false;
        self.palette_changed = true;
    }
    pub(crate) fn set_view(&mut self, view: Rect) {
        let resized = (view.w, view.h) != (self.view.w, self.view.h);
        self.view = view;
        if resized {
            self.screen = Image::new(view.w, view.h, 0xff00_0000);
            self.dirty = true;
        }
    }

    // Colour conversion.

    fn check_palette(&mut self) {
        if std::mem::take(&mut self.palette_changed) {
            self.active = self.palette;
        }
    }
    pub(crate) fn pack(&self, c: u32) -> u32 {
        if self.surface.depth == 16 {
            to565(c)
        } else {
            c & 0xff_ffff
        }
    }
    /// Raw value for a palette entry.
    pub(crate) fn key(&mut self, index: i32) -> u32 {
        self.check_palette();
        let index = index as u8;
        if self.surface.depth == 8 {
            return index.into();
        }
        let [r, g, b] = self.active[index as usize];
        self.pack(rgb(r, g, b))
    }
    pub(crate) fn unpack(&self, raw: u32) -> u32 {
        match self.surface.depth {
            8 => {
                let [r, g, b] = self.active[raw as u8 as usize];
                rgb(r, g, b)
            }
            16 => from565(raw),
            _ => raw & 0xff_ffff,
        }
    }
    /// A 32-bit copy of a part of the surface.
    pub(crate) fn snapshot(&self, r: Rect) -> Image {
        let mut out = Image::new(r.w, r.h, 0xff00_0000);
        out.zip(&self.surface.raw, r, 0, 0, |t, s| {
            *t = 0xff00_0000 | self.unpack(s)
        });
        out
    }
    /// The same with the shadow plane as alpha.
    pub(crate) fn snapshot_alpha(&self, r: Rect) -> Image {
        let mut out = self.snapshot(r);
        if self.surface.alpha.is_empty() {
            return out;
        }
        let b = Rect::new(r.x, r.y, out.w, out.h).clip(self.surface.raw.bounds());
        for y in b.y..b.bottom() {
            for x in b.x..b.right() {
                let a = self.surface.alpha[(y * self.width() + x) as usize];
                let t = &mut out.px[((y - r.y) * out.w + x - r.x) as usize];
                *t = *t & 0xff_ffff | u32::from(a) << 24;
            }
        }
        out
    }
    pub(crate) fn snapshot_key(&mut self, r: Rect, key: i32) -> Image {
        let key = self.key(key);
        let mut out = Image::new(r.w, r.h, 0);
        out.zip(&self.surface.raw, r, 0, 0, |t, s| {
            if s != key {
                *t = 0xff00_0000 | self.unpack(s);
            }
        });
        out
    }

    // Argument clipping, with the original's own rules.

    pub fn clip_area(&self, x: &mut i32, y: &mut i32, w: &mut i32, h: &mut i32) -> bool {
        if *x >= self.width() || *y >= self.height() {
            return false;
        }
        if *x < 0 {
            *w = w.saturating_add(*x);
            *x = 0;
        }
        if *y < 0 {
            *h = h.saturating_add(*y);
            *y = 0;
        }
        *w = (*w).min(self.width() - *x);
        *h = (*h).min(self.height() - *y);
        *w > 0 && *h > 0
    }
    pub(crate) fn clip_rect(&self, mut r: Rect) -> Option<Rect> {
        self.clip_area(&mut r.x, &mut r.y, &mut r.w, &mut r.h)
            .then_some(r)
    }
    /// Clip source and target together the way every copy command does.
    pub(crate) fn clip_pair(
        &self,
        mut s: Rect,
        mut dx: i32,
        mut dy: i32,
    ) -> Option<(Rect, i32, i32)> {
        (self.clip_area(&mut s.x, &mut s.y, &mut s.w, &mut s.h)
            && self.clip_area(&mut dx, &mut dy, &mut s.w, &mut s.h))
        .then_some((s, dx, dy))
    }
    pub(crate) fn clip_point(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        (x < self.width() && y < self.height()).then(|| (x.max(0), y.max(0)))
    }

    // Drawing.

    pub fn fill(&mut self, r: Rect, color: i32) {
        if let Some(r) = self.clip_rect(r) {
            let key = self.key(color);
            self.surface.raw.fill(r, key);
        }
    }
    pub(crate) fn fill_rgb(&mut self, r: Rect, c: u32) {
        if self.surface.depth != 8 {
            let c = self.pack(c);
            self.surface.raw.fill(r, c);
        }
    }
    pub fn frame_rect(&mut self, r: Rect, color: i32) {
        if let Some(r) = self.clip_rect(r) {
            let key = self.key(color);
            for edge in [
                Rect::new(r.x, r.y, r.w, 1),
                Rect::new(r.x, r.y, 1, r.h),
                Rect::new(r.x, r.bottom() - 1, r.w, 1),
                Rect::new(r.right() - 1, r.y, 1, r.h),
            ] {
                self.surface.raw.fill(edge, key);
            }
        }
    }
    pub(crate) fn circle(&mut self, left: i32, top: i32, diameter: i32, color: i32) {
        let d = diameter & !1;
        if d <= 0 {
            return;
        }
        let key = self.key(color);
        self.surface.raw.fill_disc(left, top, d / 2, key);
    }
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: i32) {
        let (Some((x, y)), Some((x1, y1))) = (self.clip_point(x0, y0), self.clip_point(x1, y1))
        else {
            return;
        };
        let key = self.key(color);
        self.surface.raw.line(x, y, x1, y1, key);
    }
    /// The area that changed, empty when nothing did.
    pub fn flood(&mut self, x: i32, y: i32, color: i32) -> Rect {
        let Some((x, y)) = self.clip_point(x, y) else {
            return Rect::default();
        };
        let new = self.key(color);
        self.surface.raw.flood(x, y, new)
    }
    pub fn copy(&mut self, s: Rect, dx: i32, dy: i32) {
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            self.surface.raw.copy_within(s, dx, dy, None);
        }
    }
    pub fn copy_key(&mut self, s: Rect, dx: i32, dy: i32, key: i32) {
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            let key = self.key(key);
            self.surface.raw.copy_within(s, dx, dy, Some(key));
        }
    }
    /// Blend a 32-bit picture onto the surface.
    pub(crate) fn blend_image(&mut self, image: &Image, dx: i32, dy: i32, a: u32) {
        self.blend_inside(image, dx, dy, a, self.surface.raw.bounds());
    }
    /// The same, touching only `clip` of the surface.
    pub(crate) fn blend_inside(&mut self, image: &Image, dx: i32, dy: i32, a: u32, clip: Rect) {
        let depth = self.surface.depth;
        let d = Rect::new(dx, dy, image.w, image.h).clip(clip);
        if depth == 8 || d.is_empty() {
            return;
        }
        self.surface.raw.zip(
            image,
            Rect::new(d.x - dx, d.y - dy, d.w, d.h),
            d.x,
            d.y,
            |t, s| {
                let k = (s >> 24) * a.min(255) / 255;
                if k == 0 {
                    return;
                }
                *t = if depth == 16 {
                    to565(mix(s, from565(*t), k))
                } else {
                    mix(s, *t, k)
                };
            },
        );
    }
    /// Store a 32-bit picture as it is, colours and shadow plane.
    pub(crate) fn write(&mut self, image: &Image, dx: i32, dy: i32) {
        let depth = self.surface.depth;
        if depth != 8 {
            self.surface.raw.zip(image, image.bounds(), dx, dy, |t, s| {
                *t = if depth == 16 { to565(s) } else { s & 0xff_ffff };
            });
        }
        let alpha: Vec<u8> = image.px.iter().map(|p| (p >> 24) as u8).collect();
        self.alpha_put(dx, dy, image.w, image.h, &alpha);
    }
    /// Copy the pixels that differ from the colour `key`.
    pub(crate) fn copy_except(&mut self, s: Rect, dx: i32, dy: i32, key: u32) {
        let key = self.pack(key);
        self.surface.raw.copy_within(s, dx, dy, Some(key));
    }
    /// Copy with the shadow plane as alpha, scaled by `level`.
    pub fn copy_shadow(&mut self, s: Rect, dx: i32, dy: i32, level: i32) {
        if self.surface.depth == 8 || level <= 0 {
            return;
        }
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            let part = self.snapshot_alpha(s);
            self.blend_image(&part, dx, dy, level as u32);
        }
    }
    /// Copy scaled in brightness by `level`.
    pub(crate) fn copy_level(&mut self, s: Rect, dx: i32, dy: i32, level: i32) {
        if self.surface.depth == 8 {
            return;
        }
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            self.surface.raw.fill(Rect::new(dx, dy, s.w, s.h), 0);
            let part = self.snapshot(s);
            self.blend_image(&part, dx, dy, level.clamp(0, 255) as u32);
        }
    }
    /// Copy with constant weight `level`.
    pub(crate) fn copy_blend(&mut self, s: Rect, dx: i32, dy: i32, level: i32) {
        if self.surface.depth == 8 {
            return;
        }
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            let part = self.snapshot(s);
            self.blend_image(&part, dx, dy, level.clamp(0, 255) as u32);
        }
    }
    /// Lay a palette colour over an area.
    pub fn tint(&mut self, r: Rect, color: i32, rate: i32) {
        if self.surface.depth == 8 {
            return;
        }
        if let Some(r) = self.clip_rect(r) {
            let key = self.key(color);
            let c = 0xff00_0000 | self.unpack(key);
            self.blend_image(
                &Image::new(r.w, r.h, c),
                r.x,
                r.y,
                rate.clamp(0, 255) as u32,
            );
        }
    }
    pub fn copy_scaled(&mut self, s: Rect, d: Rect, mirror: i32) {
        let (Some(s), Some(d)) = (self.clip_rect(s), self.clip_rect(d)) else {
            return;
        };
        let part = self.surface.raw.part(s);
        let (ix, iy) = (
            (i64::from(s.w) << 16) / i64::from(d.w),
            (i64::from(s.h) << 16) / i64::from(d.h),
        );
        for y in 0..d.h {
            let sy = (i64::from(y) * iy + iy / 2 >> 16) as i32;
            let row = part.row(sy.min(s.h - 1));
            for (x, t) in self
                .surface
                .raw
                .span(d.x, d.y + y, d.w)
                .iter_mut()
                .enumerate()
            {
                *t = row[((x as i64 * ix + ix / 2) >> 16) as usize];
            }
        }
        self.surface.raw.flip(d, mirror & 2 != 0, mirror & 1 != 0);
    }
    /// Move the upper four bits of palette indices.
    pub(crate) fn copy_bank(&mut self, s: Rect, dx: i32, dy: i32, key: i32) {
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            let part = self.surface.raw.part(s);
            self.surface.raw.zip(&part, part.bounds(), dx, dy, |t, s| {
                if s != key as u32 & 255 {
                    *t = s & 0xf0 | *t & 0x0f;
                }
            });
        }
    }
    pub(crate) fn renumber(&mut self, r: Rect, dst: i32, src: i32, count: i32) {
        if self.surface.depth != 8 {
            return;
        }
        if let Some(r) = self.clip_rect(r) {
            for y in r.y..r.bottom() {
                for v in self.surface.raw.span(r.x, y, r.w) {
                    let i = *v as i32;
                    if i >= src && i < src + count {
                        *v = (i + dst - src) as u32 & 255;
                    }
                }
            }
        }
    }
    pub fn save(&self, r: Rect) -> Option<Region> {
        self.clip_rect(r).map(|r| Region(self.surface.raw.part(r)))
    }
    pub fn put(&mut self, region: &Region, x: i32, y: i32) {
        if let Some((x, y)) = self.clip_point(x, y) {
            self.surface.raw.copy(&region.0, region.0.bounds(), x, y);
        }
    }
    /// Raw value and colour of one pixel.
    pub fn pixel(&self, x: i32, y: i32) -> (u32, [u8; 3]) {
        match self.clip_point(x, y) {
            Some((x, y)) => {
                let raw = self.surface.raw.get(x, y);
                (raw, parts(self.unpack(raw)))
            }
            None => (0, [0; 3]),
        }
    }

    // Shadow plane.

    fn each_alpha(&mut self, r: Rect, mut f: impl FnMut(&mut u8)) {
        if self.surface.alpha.is_empty() {
            return;
        }
        if let Some(r) = self.clip_rect(r) {
            let w = self.width() as usize;
            for y in r.y as usize..r.bottom() as usize {
                self.surface.alpha[y * w + r.x as usize..][..r.w as usize]
                    .iter_mut()
                    .for_each(&mut f);
            }
        }
    }
    pub(crate) fn alpha_low(&mut self, r: Rect, border: i32, set: i32) {
        self.each_alpha(r, |a| {
            if *a <= border as u8 {
                *a = set as u8;
            }
        });
    }
    pub(crate) fn alpha_high(&mut self, r: Rect, border: i32, set: i32) {
        self.each_alpha(r, |a| {
            if *a >= border as u8 {
                *a = set as u8;
            }
        });
    }
    pub(crate) fn alpha_fill(&mut self, r: Rect, level: i32) {
        self.each_alpha(r, |a| *a = level as u8);
    }
    pub(crate) fn alpha_get(&self, x: i32, y: i32) -> Option<u8> {
        if self.surface.alpha.is_empty() {
            return None;
        }
        Some(self.clip_point(x, y).map_or(0, |(x, y)| {
            self.surface.alpha[(y * self.width() + x) as usize]
        }))
    }
    pub(crate) fn alpha_copy(&mut self, s: Rect, dx: i32, dy: i32) {
        if self.surface.alpha.is_empty() {
            return;
        }
        if let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) {
            crysirror_indexed::raster::copy_plane_within(
                &mut self.surface.alpha,
                self.surface.raw.w,
                s,
                dx,
                dy,
                None,
            );
        }
    }
    /// Write a picture's alpha (or an 8-bit picture used as one).
    pub(crate) fn alpha_put(&mut self, x: i32, y: i32, w: i32, h: i32, data: &[u8]) {
        if self.surface.alpha.is_empty()
            || w <= 0
            || h <= 0
            || data.len() / (w as usize) < h as usize
        {
            return;
        }
        let bounds = self.surface.raw.bounds();
        if let Some((sx, sy, d)) =
            clip_copy(Rect::new(0, 0, w, h), x, y, Rect::new(0, 0, w, h), bounds)
        {
            for i in 0..d.h {
                let from = &data[(sy + i) as usize * w as usize + sx as usize..][..d.w as usize];
                self.surface.alpha[((d.y + i) * bounds.w + d.x) as usize..][..d.w as usize]
                    .copy_from_slice(from);
            }
        }
    }
    pub(crate) fn alpha_to_pixels(&mut self, s: Rect, dx: i32, dy: i32, plane: Plane) {
        if self.surface.alpha.is_empty() {
            return;
        }
        let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) else {
            return;
        };
        let (w, depth) = (self.width(), self.surface.depth);
        // These planes cannot overlap, even when the rectangles do.
        for i in 0..s.h {
            let from = &self.surface.alpha[((s.y + i) * w + s.x) as usize..][..s.w as usize];
            for (t, &a) in self.surface.raw.span(dx, dy + i, s.w).iter_mut().zip(from) {
                let a = u32::from(a);
                *t = match (plane, depth) {
                    (Plane::High, 16) => a << 8 | *t & 0xff,
                    (Plane::Low, 16) => a | *t & 0xff00,
                    (Plane::High | Plane::Low, _) => *t,
                    (Plane::Red, 16) => to565(a << 16) | *t & 0x07ff,
                    (Plane::Green, 16) => to565(a << 8) | *t & 0xf81f,
                    (Plane::Blue, 16) => to565(a) | *t & 0xffe0,
                    (Plane::Red, _) => a << 16 | *t & 0x00_ffff,
                    (Plane::Green, _) => a << 8 | *t & 0xff_00ff,
                    (Plane::Blue, _) => a | *t & 0xff_ff00,
                };
            }
        }
    }
    pub(crate) fn pixels_to_alpha(&mut self, s: Rect, dx: i32, dy: i32, plane: Plane) {
        if self.surface.alpha.is_empty() {
            return;
        }
        let Some((s, dx, dy)) = self.clip_pair(s, dx, dy) else {
            return;
        };
        let (w, depth) = (self.width(), self.surface.depth);
        for i in 0..s.h {
            for x in 0..s.w {
                let v = self.surface.raw.get(s.x + x, s.y + i);
                let word = if depth == 16 { v } else { to565(v) };
                let a = match plane {
                    Plane::High => word >> 8,
                    Plane::Low => word & 255,
                    Plane::Red if depth == 16 => v >> 8 & 0xf8,
                    Plane::Green if depth == 16 => v >> 3 & 0xfc,
                    Plane::Blue if depth == 16 => v << 3 & 0xf8,
                    Plane::Red => v >> 16 & 255,
                    Plane::Green => v >> 8 & 255,
                    Plane::Blue => v & 255,
                };
                self.surface.alpha[((dy + i) * w + dx + x) as usize] = a as u8;
            }
        }
    }

    // Archive pictures.

    /// Draw a decoded picture. `key` is a palette index left out of 8-bit ones.
    pub(crate) fn picture(
        &mut self,
        p: &Picture,
        bank: Option<u8>,
        x: i32,
        y: i32,
        light: i32,
        key: i32,
        blend: bool,
    ) {
        let light = light.clamp(0, 255) as u32;
        let whole = Rect::new(0, 0, p.width, p.height);
        let Some((sx, sy, d)) = clip_copy(whole, x, y, whole, self.surface.raw.bounds()) else {
            return;
        };
        let depth = self.surface.depth;
        if depth == 8 && !matches!(p.pixels, Pixels::Indexed(_)) {
            return;
        }
        self.check_palette();
        // Indexed pictures use their own palette on a true-colour surface.
        let mut colors = [0u32; 256];
        if let Pixels::Indexed(_) = p.pixels {
            for (i, c) in colors.iter_mut().enumerate() {
                let i = bank.map_or(i, |b| i & 15 | usize::from(b) << 4);
                *c = if depth == 8 {
                    i as u32
                } else {
                    let [r, g, b] = match (&p.palette, bank) {
                        (Some(own), Some(_)) => own[i & 15],
                        (Some(own), None) => own[i],
                        _ => self.active[i],
                    };
                    self.pack(rgb(r, g, b))
                };
            }
        }
        for i in 0..d.h {
            let at = ((sy + i) * p.width + sx) as usize;
            let row = at..at + d.w as usize;
            let alpha = if blend {
                p.alpha.as_ref().map(|a| &a[row.clone()])
            } else {
                None
            };
            let to = self.surface.raw.span(d.x, d.y + i, d.w);
            match &p.pixels {
                Pixels::Indexed(v) => {
                    for (t, &s) in to.iter_mut().zip(&v[row]) {
                        let s = bank.map_or(s, |b| s & 15 | b << 4);
                        if i32::from(s) != key {
                            *t = colors[s as usize];
                        }
                    }
                }
                Pixels::High(v) => {
                    for (n, (t, &s)) in to.iter_mut().zip(&v[row]).enumerate() {
                        let a = alpha.map_or(255, |a| u32::from(a[n]));
                        if a == 255 && light == 255 && depth == 16 {
                            *t = s.into();
                            continue;
                        }
                        let under = if depth == 16 { from565(*t) } else { *t };
                        let c = mix(scale_rgb(from565(s.into()), light), under, a);
                        *t = if depth == 16 { to565(c) } else { c };
                    }
                }
                Pixels::True(v) => {
                    for (t, s) in to
                        .iter_mut()
                        .zip(v[row.start * 3..row.end * 3].chunks_exact(3))
                    {
                        let c = scale_rgb(rgb(s[0], s[1], s[2]), light);
                        *t = if depth == 16 { to565(c) } else { c };
                    }
                }
            }
        }
    }

    // Presentation.

    /// Copy a part of the surface to a place on the view.
    pub(crate) fn show(&mut self, s: Rect, dx: i32, dy: i32) {
        let bounds = self.surface.raw.bounds();
        let Some((sx, sy, d)) = clip_copy(s, dx, dy, bounds, self.screen.bounds()) else {
            return;
        };
        let (depth, active) = (self.surface.depth, &self.active);
        for i in 0..d.h {
            let from = &self.surface.raw.row(sy + i)[sx as usize..][..d.w as usize];
            for (t, &v) in self.screen.span(d.x, d.y + i, d.w).iter_mut().zip(from) {
                let c = match depth {
                    8 => {
                        let [r, g, b] = active[v as u8 as usize];
                        rgb(r, g, b)
                    }
                    16 => from565(v),
                    _ => v & 0xff_ffff,
                };
                *t = 0xff00_0000 | c;
            }
        }
        self.dirty = true;
    }
    pub fn update(&mut self, r: Rect) {
        if self.faded || !self.expose {
            return;
        }
        let r = self.view.clip(r);
        if !r.is_empty() {
            self.show(r, r.x - self.view.x, r.y - self.view.y);
        }
    }
    pub fn update_all(&mut self) {
        if !self.faded && self.expose {
            self.show(self.view, 0, 0);
        }
    }
    pub(crate) fn set_colors(&mut self, first: usize, colors: &[[u8; 3]]) {
        for (t, &c) in self.palette.iter_mut().skip(first).zip(colors) {
            *t = c;
        }
        self.palette_changed = true;
    }
    pub(crate) fn activate_colors(&mut self, first: usize, count: usize) {
        if !self.faded {
            let end = (first + count).min(256);
            if first < end {
                self.active[first..end].copy_from_slice(&self.palette[first..end]);
            }
        }
    }
}
