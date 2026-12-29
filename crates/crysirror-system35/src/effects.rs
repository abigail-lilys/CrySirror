//! Timed screen transitions.
//!
//! Every transition is a pure function of its two pictures and a progress
//! value. The result is the picture on the window; the surface itself is only
//! changed by the command that started the transition.

use std::f32::consts::PI;

use crate::raster::{Image, Rect};
use crysirror_indexed::raster::{mosaic, smear, veil};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Crossfade,
    FadeOut,
    FadeOutNew,
    FadeIn,
    WhiteOut,
    WhiteOutNew,
    WhiteIn,
    DitherOut,
    DitherIn,
    DitherWhiteOut,
    DitherWhiteIn,
    PanDown,
    PanUp,
    SkipRows,
    SkipColumns,
    WipeIn,
    WipeOut,
    WipeRight,
    WipeLeft,
    WipeDown,
    WipeUp,
    WipeOutV,
    WipeInV,
    WipeOutH,
    WipeInH,
    CircleOut,
    CircleIn,
    BlindDown,
    BlindUp,
    BlindRight,
    BlindLeft,
    BlindUpDown,
    BlindDownRight,
    BlendRows,
    BlendColumns,
    BandDown,
    BandUp,
    BandRight,
    BandLeft,
    BandSides,
    BandHalves,
    MosaicCross,
    Mosaic,
    ZoomBlur,
    BlurAcross,
    BlurDown,
    PentagramOut,
    PentagramIn,
    HexagramOut,
    HexagramIn,
    Windmill,
    Windmill180,
    Windmill360,
    ZoomIn,
    RotateOut,
    RotateIn,
    RotateOutCw,
    RotateInCw,
    TurnY,
    TurnYCw,
    TurnX,
    TurnXCw,
    Zigzag,
    Raster,
}

impl Transition {
    /// Numbers of the CE command.
    pub(crate) fn for_copy(no: i32) -> Option<Self> {
        use Transition::*;
        Some(match no {
            1 => PanDown,
            2 => PanUp,
            3 => SkipRows,
            4 => SkipColumns,
            7 => WipeIn,
            8 => WipeOut,
            10 => ZoomIn,
            11 => BlindDown,
            12 => WipeRight,
            13 => WipeLeft,
            14 => WipeDown,
            15 => WipeUp,
            18 => WipeOutV,
            19 => WipeInV,
            20 => WipeOutH,
            21 => WipeInH,
            24 => Mosaic,
            25 => CircleOut,
            26 => CircleIn,
            27 => FadeIn,
            28 => WhiteIn,
            29 => FadeOutNew,
            30 => WhiteOutNew,
            31 => Crossfade,
            32 => MosaicCross,
            33 => BlindUp,
            34 => BlindUpDown,
            35 => BandDown,
            36 => BandUp,
            37 => BandRight,
            38 => BandLeft,
            39 => BlendRows,
            40 => BlendColumns,
            41 => BandSides,
            42 => BandHalves,
            44 => PentagramOut,
            45 => PentagramIn,
            46 => HexagramOut,
            47 => HexagramIn,
            48 => BlindRight,
            49 => BlindLeft,
            50 => Windmill,
            51 => Windmill180,
            52 => Windmill360,
            53 => BlurAcross,
            _ => return None,
        })
    }
    /// Numbers of the CD command.
    pub(crate) fn for_sprite(no: i32) -> Option<Self> {
        Some(match no {
            1 => Self::PanDown,
            2 => Self::PanUp,
            3 => Self::SkipRows,
            4 => Self::SkipColumns,
            5 => Self::Raster,
            _ => return None,
        })
    }
    /// Numbers of the SACT module.
    pub(crate) fn for_sact(no: i32) -> Option<Self> {
        use Transition::*;
        Some(match no {
            1 => Crossfade,
            2 => FadeOut,
            3 => FadeIn,
            4 => WhiteOut,
            5 => WhiteIn,
            6 => MosaicCross,
            7 => BlindDown,
            8 => BlindRight,
            9 => BlindDownRight,
            10 => ZoomBlur,
            11 => BlurAcross,
            12 => BandDown,
            13 => BandUp,
            14 => PentagramOut,
            15 => PentagramIn,
            16 => HexagramOut,
            17 => HexagramIn,
            19 => BlurDown,
            20 => RotateOut,
            21 => RotateIn,
            22 => RotateOutCw,
            23 => RotateInCw,
            25 => TurnY,
            26 => TurnYCw,
            28 => TurnX,
            29 => TurnXCw,
            31 => Zigzag,
            _ => return None,
        })
    }
}

/// Running time in milliseconds of the CE and CD commands.
pub(crate) fn copy_duration(no: i32, option: i32, r: Rect) -> i32 {
    let or = |default| if option != 0 { option } else { default };
    let scaled = |by: i32, default| {
        if option != 0 {
            option.saturating_mul(by)
        } else {
            default
        }
    };
    match no {
        1 | 2 => or(20) * (r.h / 24),
        3 => or(3) * (r.h / 2),
        4 => or(3) * (r.w / 2),
        5 => or(25) * r.h,
        10 => scaled(64, 500),
        11 | 33 => or(40) * (r.h / 16 + 16),
        34 => or(40) * (r.h / 16 + 16) / 2,
        48 | 49 => or(40) * (r.w / 16 + 16),
        7 | 8 => or(40) * (r.w / 48),
        12 | 13 => or(20) * r.w / 8,
        14 | 15 => or(20) * r.h / 8,
        18 | 19 => or(30) * r.w / 16,
        20 | 21 => or(30) * r.h / 16,
        24 => or(100) * 8,
        25 | 26 => (or(20) as f32 * ((r.w * r.w + r.h * r.h) as f32).sqrt() / 40.) as i32,
        27..=30 => scaled(32, 1700),
        31 => scaled(256, 2700),
        32 => scaled(256, 1400),
        35 | 36 => scaled(r.h + 256, 1150),
        37 | 38 => scaled(r.w + 256, 1150),
        39 => or(3) * r.h,
        40 => or(3) * r.w,
        41 => scaled(127 + r.w / 2, 1300),
        42 => scaled(127 + r.h / 2, 1300),
        43 => {
            if option != 0 {
                option + 300
            } else {
                2000
            }
        }
        44..=47 | 50..=52 => or(1000),
        53 => or(1700),
        _ => 1000,
    }
}

enum Shape {
    Normal(Transition),
    /// Enlarge from the whole picture to this part of it.
    Magnify(Rect),
    /// Reveal by the brightness of a mask.
    Mask(Vec<u8>, i32),
}

/// A transition in progress.
pub struct Effect {
    shape: Shape,
    /// Target on the view.
    area: Rect,
    old: Image,
    new: Image,
    /// The new picture carries its own transparency.
    sprite: bool,
    trail: Vec<Image>,
    trail_at: usize,
}

const BLUR_STEPS: usize = 10;
const ZOOM_STEPS: usize = 6;

impl Effect {
    pub fn new(kind: Transition, area: Rect, old: Image, new: Image) -> Self {
        Self {
            shape: Shape::Normal(kind),
            area,
            old,
            new,
            sprite: false,
            trail: Vec::new(),
            trail_at: 0,
        }
    }
    pub(crate) fn sprite(kind: Transition, area: Rect, old: Image, new: Image) -> Self {
        Self {
            sprite: true,
            ..Self::new(kind, area, old, new)
        }
    }
    pub(crate) fn magnify(area: Rect, picture: Image, part: Rect) -> Self {
        Self {
            shape: Shape::Magnify(part),
            ..Self::new(Transition::Crossfade, area, picture, Image::default())
        }
    }
    pub(crate) fn mask(old: Image, new: Image, mask: Vec<u8>, w: i32, h: i32) -> Self {
        Self {
            shape: Shape::Mask(mask, w),
            ..Self::new(Transition::Crossfade, Rect::new(0, 0, w, h), old, new)
        }
    }

    fn put(&self, out: &mut Image, new: bool, part: Rect) {
        let (x, y) = (self.area.x + part.x, self.area.y + part.y);
        match (new, self.sprite) {
            (true, true) => out.blend(&self.new, part, x, y, 255),
            (true, false) => out.copy(&self.new, part, x, y),
            _ => out.copy(&self.old, part, x, y),
        }
    }

    /// Draw one step over `out`, which holds the picture outside the area.
    pub fn draw(&mut self, out: &mut Image, progress: f32) {
        let p = progress.clamp(0., 1.);
        let a = self.area;
        let (w, h) = (a.w, a.h);
        let all = Rect::new(0, 0, w, h);
        let kind = match &self.shape {
            Shape::Normal(k) => *k,
            Shape::Magnify(to) => {
                let at = |from: i32, to: i32| from as f32 + (to - from) as f32 * p;
                let from = [at(0, to.x), at(0, to.y), at(w, to.w), at(h, to.h)];
                out.stretch(&self.old, from, a, |t, s| *t = s);
                return;
            }
            Shape::Mask(mask, stride) => {
                self.put(out, false, all);
                let level = (255. * p) as i32;
                for y in 0..h.min(out.h).min(self.new.h) {
                    for x in 0..w.min(out.w).min(self.new.w) {
                        let m =
                            i32::from(mask.get((y * stride + x) as usize).copied().unwrap_or(0));
                        let k = (255 - (m - level) * 16).clamp(0, 255) as u32;
                        let i = (y * out.w + x) as usize;
                        out.px[i] =
                            0xff00_0000 | crate::raster::mix(self.new.get(x, y), out.px[i], k);
                    }
                }
                return;
            }
        };
        use Transition::*;
        match kind {
            Crossfade => {
                self.put(out, false, all);
                out.mix(&self.new, all, a.x, a.y, (p * 255.) as u32);
            }
            FadeOut | FadeOutNew | FadeIn | WhiteOut | WhiteOutNew | WhiteIn => {
                let from_new = !matches!(kind, FadeOut | WhiteOut);
                let k = if matches!(kind, FadeIn | WhiteIn) {
                    1. - p
                } else {
                    p
                };
                let c = if matches!(kind, FadeOut | FadeOutNew | FadeIn) {
                    0xff00_0000
                } else {
                    0xffff_ffff
                };
                self.put(out, from_new, all);
                veil(out, a, c, (k * 255.) as u32);
            }
            DitherOut | DitherIn | DitherWhiteOut | DitherWhiteIn => {
                const X: [i32; 16] = [0, 2, 2, 0, 1, 3, 3, 1, 1, 3, 3, 1, 0, 2, 2, 0];
                const Y: [i32; 16] = [0, 2, 0, 2, 1, 3, 1, 3, 0, 2, 0, 2, 1, 3, 1, 3];
                let inward = matches!(kind, DitherIn | DitherWhiteIn);
                self.put(out, inward, all);
                let c = if matches!(kind, DitherOut | DitherIn) {
                    0xff00_0000
                } else {
                    0xffff_ffff
                };
                let level = ((if inward { 1. - p } else { p }) * 16.).round() as usize;
                let mut hit = [false; 16];
                for i in 0..level {
                    hit[(Y[i] * 4 + X[i]) as usize] = true;
                }
                let r = a.clip(out.bounds());
                for y in r.y..r.bottom() {
                    for (i, t) in out.span(r.x, y, r.w).iter_mut().enumerate() {
                        if hit[(((y - a.y) & 3) * 4 + (r.x - a.x + i as i32 & 3)) as usize] {
                            *t = c;
                        }
                    }
                }
            }
            PanDown | PanUp => {
                self.put(out, false, all);
                let n = (h as f32 * p) as i32;
                let (sy, dy) = if kind == PanDown {
                    (h - n, 0)
                } else {
                    (0, h - n)
                };
                let part = Rect::new(0, sy, w, n);
                if self.sprite {
                    out.blend(&self.new, part, a.x, a.y + dy, 255);
                } else {
                    out.copy(&self.new, part, a.x, a.y + dy);
                }
            }
            SkipRows => {
                self.put(out, false, all);
                let bottom = (h - 1) | 1;
                for y in (0..(h as f32 * p) as i32).step_by(2) {
                    self.put(out, true, Rect::new(0, y, w, 1));
                    self.put(out, true, Rect::new(0, bottom - y, w, 1).clip(all));
                }
            }
            SkipColumns => {
                self.put(out, false, all);
                let right = (w - 1) | 1;
                for x in (0..(w as f32 * p) as i32).step_by(2) {
                    self.put(out, true, Rect::new(x, 0, 1, h));
                    self.put(out, true, Rect::new(right - x, 0, 1, h).clip(all));
                }
            }
            WipeIn | WipeOut | WipeRight | WipeLeft | WipeDown | WipeUp | WipeOutV | WipeInV
            | WipeOutH | WipeInH => {
                let back = matches!(kind, WipeLeft | WipeUp | WipeIn | WipeInV | WipeInH);
                let k = if back { 1. - p } else { p };
                self.put(out, back, all);
                let (pw, ph) = ((w as f32 * k) as i32, (h as f32 * k) as i32);
                let part = match kind {
                    WipeRight | WipeLeft => Rect::new(0, 0, pw, h),
                    WipeDown | WipeUp => Rect::new(0, 0, w, ph),
                    WipeOutV | WipeInV => Rect::new((w - pw) / 2, 0, pw, h),
                    WipeOutH | WipeInH => Rect::new(0, (h - ph) / 2, w, ph),
                    _ => Rect::new((w - pw) / 2, (h - ph) / 2, pw, ph),
                };
                self.put(out, !back, part);
            }
            CircleOut | CircleIn => {
                let back = kind == CircleIn;
                let k = if back { 1. - p } else { p };
                self.put(out, back, all);
                let (hw, hh) = (w / 2, h / 2);
                let r = (((hw * hw + hh * hh) as f32).sqrt() * k) as i32;
                for y in (-r).max(-hh)..r.min(hh) {
                    let x = (((r * r - y * y).max(0)) as f32).sqrt() as i32;
                    let x = x.min(hw);
                    if x > 0 {
                        self.put(out, !back, Rect::new(hw - x, hh + y, 2 * x, 1));
                    }
                }
            }
            BlindDown | BlindUp | BlindRight | BlindLeft | BlindUpDown | BlindDownRight => {
                self.put(out, false, all);
                if matches!(kind, BlindDown | BlindUp | BlindDownRight) {
                    self.blind(out, all, p, false, kind == BlindUp);
                }
                if kind == BlindUpDown {
                    let top = h / 32 * 16;
                    self.blind(out, Rect::new(0, 0, w, top), p, false, false);
                    self.blind(out, Rect::new(0, top, w, h - top), p, false, true);
                }
                if matches!(kind, BlindRight | BlindLeft | BlindDownRight) {
                    self.blind(out, all, p, true, kind == BlindLeft);
                }
            }
            BlendRows | BlendColumns => {
                let across = kind == BlendColumns;
                let late = p >= 0.5;
                let k = if late { 1. - p } else { p };
                self.put(out, late, all);
                let n = ((if across { w } else { h }) as f32 * k) as i32;
                let over = if late { &self.old } else { &self.new };
                let strips = if across {
                    [Rect::new(0, 0, n, h), Rect::new(w - n, 0, n, h)]
                } else {
                    [Rect::new(0, 0, w, n), Rect::new(0, h - n, w, n)]
                };
                for s in strips {
                    out.mix(over, s, a.x + s.x, a.y + s.y, 127);
                }
            }
            BandDown | BandUp | BandRight | BandLeft => {
                self.put(out, false, all);
                let across = matches!(kind, BandRight | BandLeft);
                self.band(out, all, p, 254, across, matches!(kind, BandUp | BandLeft));
            }
            BandSides => {
                self.put(out, false, all);
                self.band(out, Rect::new(0, 0, w / 2, h), p, 127, true, true);
                self.band(out, Rect::new(w / 2, 0, w - w / 2, h), p, 127, true, false);
            }
            BandHalves => {
                self.put(out, false, all);
                self.band(out, Rect::new(0, 0, w, h / 2), p, 127, false, true);
                self.band(out, Rect::new(0, h / 2, w, h - h / 2), p, 127, false, false);
            }
            Mosaic => {
                let scale = ((1. - p) * 79.) as i32 + 1;
                mosaic(out, &self.new, a, scale as f32, 255);
            }
            MosaicCross => {
                let k = if p < 0.5 { p } else { 1. - p };
                let scale = k * 2. * 95. + 1.;
                mosaic(out, &self.old, a, scale, 255);
                mosaic(out, &self.new, a, scale, (p * 255.) as u32);
            }
            ZoomBlur => {
                let k = (if p < 0.5 { 1. - p * 2. } else { (p - 0.5) * 2. }) * 0.9 + 0.1;
                let (pw, ph) = ((w as f32 * k) as i32, (h as f32 * k) as i32);
                let mut one = Image::new(w, h, 0xff00_0000);
                let from = [
                    ((w - pw) / 2) as f32,
                    ((h - ph) / 2) as f32,
                    pw as f32,
                    ph as f32,
                ];
                one.stretch(&self.new, from, all, |t, s| *t = s);
                if self.trail.len() < ZOOM_STEPS {
                    self.trail.push(one);
                } else {
                    self.trail[self.trail_at] = one;
                }
                self.trail_at = (self.trail_at + 1) % ZOOM_STEPS;
                out.fill(a, 0xff00_0000);
                for i in 0..ZOOM_STEPS {
                    out.add(
                        self.trail.get(i).unwrap_or(&self.new),
                        all,
                        a.x,
                        a.y,
                        255 / ZOOM_STEPS as u32,
                    );
                }
            }
            BlurAcross | BlurDown => self.blur(out, p, kind == BlurDown),
            PentagramOut | PentagramIn | HexagramOut | HexagramIn => {
                let k = if matches!(kind, PentagramIn | HexagramIn) {
                    1. - p
                } else {
                    p
                };
                let radius = w.max(h) as f32 * k;
                self.put(out, false, all);
                let mut mask = vec![false; (w * h) as usize];
                star(
                    &mut mask,
                    w,
                    h,
                    radius,
                    PI * p,
                    matches!(kind, PentagramOut | PentagramIn),
                );
                self.reveal(out, |x, y| mask[(y * w + x) as usize]);
            }
            Windmill | Windmill180 | Windmill360 => {
                self.put(out, false, all);
                let period = match kind {
                    Windmill => PI / 2.,
                    Windmill180 => PI,
                    _ => 2. * PI,
                };
                let (cx, cy) = (w as f32 / 2., h as f32 / 2.);
                self.reveal(out, |x, y| {
                    let angle = (y as f32 + 0.5 - cy).atan2(x as f32 + 0.5 - cx) + PI;
                    angle % period < period * p
                });
            }
            ZoomIn | RotateOut | RotateIn | RotateOutCw | RotateInCw => {
                let outward = matches!(kind, RotateOut | RotateOutCw);
                let scale = if outward { 1. - p } else { p };
                let turn = match kind {
                    ZoomIn => 0.,
                    RotateOut | RotateIn => -p,
                    _ => p,
                } * 2.
                    * PI;
                self.put(out, outward, all);
                let top = if outward { &self.old } else { &self.new };
                if scale > 0. {
                    let (sin, cos) = turn.sin_cos();
                    let (cx, cy) = (w as f32 / 2., h as f32 / 2.);
                    let r = a.clip(out.bounds());
                    for y in r.y..r.bottom() {
                        for x in r.x..r.right() {
                            let (dx, dy) =
                                ((x - a.x) as f32 + 0.5 - cx, (y - a.y) as f32 + 0.5 - cy);
                            let sx = ((dx * cos + dy * sin) / scale + cx).floor() as i32;
                            let sy = ((dy * cos - dx * sin) / scale + cy).floor() as i32;
                            if all.contains(sx, sy) {
                                out.px[(y * out.w + x) as usize] = top.get(sx, sy);
                            }
                        }
                    }
                }
            }
            TurnY | TurnYCw | TurnX | TurnXCw => {
                out.fill(a, 0xff00_0000);
                self.turn(
                    out,
                    p,
                    matches!(kind, TurnY | TurnYCw),
                    matches!(kind, TurnYCw | TurnXCw),
                );
            }
            Zigzag => {
                let k = if p < 0.5 { p } else { 1. - p };
                let (amp, len, phase) = (k * 80., k * 20., p * 10.);
                let wave =
                    |i: i32| ((phase + i as f32 * (2. * PI / 360. * len)).sin() * amp) as i32;
                let (rows, columns): (Vec<_>, Vec<_>) =
                    ((0..h).map(wave).collect(), (0..w).map(wave).collect());
                let r = a.clip(out.bounds());
                for y in r.y..r.bottom() {
                    for x in r.x..r.right() {
                        let sy = y - a.y - columns[(x - a.x) as usize];
                        let c = if (0..h).contains(&sy) {
                            let sx = x - a.x - rows[sy as usize];
                            crate::raster::mix(
                                self.new.get(sx, sy),
                                self.old.get(sx, sy),
                                (p * 255.) as u32,
                            )
                        } else {
                            0
                        };
                        out.px[(y * out.w + x) as usize] = 0xff00_0000 | c;
                    }
                }
            }
            Raster => {
                for y in 0..h {
                    let t = 1. - 4. * p + 3. * y as f32 / h as f32;
                    let x = if t < 0. {
                        0
                    } else {
                        ((2. * PI * t).sin() * 50.) as i32
                    };
                    out.blend(&self.new, Rect::new(0, y, w, 1), a.x + x, a.y + y, 255);
                }
            }
        }
    }

    fn reveal(&self, out: &mut Image, inside: impl Fn(i32, i32) -> bool) {
        let r = self.area.clip(out.bounds());
        for y in r.y..r.bottom() {
            for x in r.x..r.right() {
                let (sx, sy) = (x - self.area.x, y - self.area.y);
                if inside(sx, sy) {
                    out.px[(y * out.w + x) as usize] = self.new.get(sx, sy);
                }
            }
        }
    }

    fn blind(&self, out: &mut Image, r: Rect, p: f32, across: bool, back: bool) {
        const N: i32 = 16;
        let long = if across { r.w } else { r.h };
        let step = ((long / N + N - 1) as f32 * p) as i32;
        let strip = |at: i32, n: i32| {
            let at = if back { long - at - n } else { at };
            if across {
                Rect::new(r.x + at, r.y, n, r.h)
            } else {
                Rect::new(r.x, r.y + at, r.w, n)
            }
        };
        let done = ((step - (N - 1)) * N).min(long);
        if done > 0 {
            self.put(out, true, strip(0, done));
        }
        for i in 1..N {
            let at = (step - i) * N;
            if (0..long).contains(&at) {
                self.put(out, true, strip(at, i).clip(r));
            }
        }
    }

    fn band(&self, out: &mut Image, r: Rect, p: f32, width: i32, across: bool, back: bool) {
        let long = if across { r.w } else { r.h };
        let top = ((long + width) as f32 * p) as i32 - width;
        for i in 0..long {
            let a = match i - top {
                ..0 => 255,
                n if n < width => (255 - (n + 1) * (256 / width)).max(0),
                _ => break,
            };
            let at = if back { long - 1 - i } else { i };
            let s = if across {
                Rect::new(r.x + at, r.y, 1, r.h)
            } else {
                Rect::new(r.x, r.y + at, r.w, 1)
            };
            out.mix(&self.new, s, self.area.x + s.x, self.area.y + s.y, a as u32);
        }
    }

    fn blur(&mut self, out: &mut Image, p: f32, down: bool) {
        let step = (p * 2. * BLUR_STEPS as f32) as usize;
        let all = Rect::new(0, 0, self.area.w, self.area.h);
        if step >= BLUR_STEPS * 2 {
            self.put(out, true, all);
            return;
        }
        // The trail holds old and new in turn, each blurred once more.
        while self.trail.len() < (step.min(BLUR_STEPS - 1) + 1) * 2 {
            let n = self.trail.len();
            let from = match n {
                0 => &self.old,
                1 => &self.new,
                _ => &self.trail[n - 2],
            };
            let next = smear(from, 1 << (n / 2), down);
            self.trail.push(next);
        }
        let i = if step < BLUR_STEPS {
            step
        } else {
            BLUR_STEPS * 2 - 1 - step
        };
        out.copy(&self.trail[i * 2], all, self.area.x, self.area.y);
        out.mix(
            &self.trail[i * 2 + 1],
            all,
            self.area.x,
            self.area.y,
            (255. * p) as u32,
        );
    }

    fn turn(&self, out: &mut Image, p: f32, upright: bool, clockwise: bool) {
        let (picture, mut angle) = if p < 0.5 {
            (&self.old, p * PI)
        } else {
            (&self.new, (p - 1.) * PI)
        };
        if clockwise {
            angle = -angle;
        }
        const DISTANCE: f32 = 2.;
        let (sin, cos) = angle.sin_cos();
        let (lz, rz) = (DISTANCE - 0.5 * sin, DISTANCE + 0.5 * sin);
        let (lx, rx) = (-0.5 * cos / lz, 0.5 * cos / rz);
        let (w, h) = if upright {
            (self.area.w, self.area.h)
        } else {
            (self.area.h, self.area.w)
        };
        let (from, to) = (
            w as f32 * (lx * DISTANCE + 0.5),
            w as f32 * (rx * DISTANCE + 0.5),
        );
        if to - from < 1. {
            return;
        }
        for x in (from as i32).max(0)..=(to as i32).min(w - 1) {
            let t = ((x as f32 - from) / (to - from)).clamp(0., 1.);
            let near = (1. - t) / lz + t / rz;
            let sx = (t * (w as f32 / rz) / near).min(w as f32 - 1.).floor();
            let dh = h as f32 * near * DISTANCE;
            let (y, n) = (((h as f32 - dh) / 2.) as i32, dh as i32);
            let (part, to) = if upright {
                (
                    [sx, 0., 1., h as f32],
                    Rect::new(self.area.x + x, self.area.y + y, 1, n),
                )
            } else {
                (
                    [0., sx, h as f32, 1.],
                    Rect::new(self.area.x + y, self.area.y + x, n, 1),
                )
            };
            out.stretch(picture, part, to, |t, s| *t = s);
        }
    }
}

fn star(mask: &mut [bool], w: i32, h: i32, radius: f32, turn: f32, five: bool) {
    const FIVE: [[f32; 2]; 10] = [
        [1.5, 0.],
        [0.4635, 0.3368],
        [0.4635, 1.4266],
        [-0.1771, 0.5449],
        [-1.2135, 0.8817],
        [-0.5729, 0.],
        [-1.2135, -0.8817],
        [-0.1771, -0.5449],
        [0.4635, -1.4266],
        [0.4635, -0.3368],
    ];
    const SIX: [[f32; 2]; 6] = [
        [0., -1.],
        [-0.866, 0.5],
        [0.866, 0.5],
        [-0.866, -0.5],
        [0., 1.],
        [0.866, -0.5],
    ];
    let (points, triangles): (&[[f32; 2]], &[[usize; 3]]) = if five {
        (
            &FIVE,
            &[[0, 3, 7], [2, 5, 9], [4, 7, 1], [6, 9, 3], [8, 1, 5]],
        )
    } else {
        (&SIX, &[[0, 1, 2], [3, 4, 5]])
    };
    let (sin, cos) = turn.sin_cos();
    let at = |i: usize| {
        let [x, y] = points[i];
        [
            radius * (x * cos - y * sin) + w as f32 / 2.,
            radius * (x * sin + y * cos) + h as f32 / 2.,
        ]
    };
    for t in triangles {
        let v = t.map(at);
        let (lo, hi) = (
            v.iter().map(|p| p[1]).fold(f32::MAX, f32::min),
            v.iter().map(|p| p[1]).fold(f32::MIN, f32::max),
        );
        for y in (lo.floor() as i32).max(0)..(hi.ceil() as i32).min(h) {
            let line = y as f32 + 0.5;
            let (mut from, mut to) = (f32::MAX, f32::MIN);
            for i in 0..3 {
                let (p, q) = (v[i], v[(i + 1) % 3]);
                if (p[1] <= line) != (q[1] <= line) {
                    let x = p[0] + (line - p[1]) / (q[1] - p[1]) * (q[0] - p[0]);
                    from = from.min(x);
                    to = to.max(x);
                }
            }
            for x in (from.round().max(0.) as i32)..(to.round().min(w as f32) as i32) {
                mask[(y * w + x) as usize] = true;
            }
        }
    }
}
