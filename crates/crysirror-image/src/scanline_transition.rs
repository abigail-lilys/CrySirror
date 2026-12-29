// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Divisible two-input transitions driven by small per-frame integer tables.
//!
//! The programs follow the KiriKiri 2 `extrans` providers (krkrz/krkr2
//! dec49af9, plugins/win32/extrans: wave, mosaic, turn, rotatezoom,
//! rotatevanish, rotateswap, ripple) and three providers of the extNagano
//! reconstruction (wamsoft/extNagano 4b403e2f: scanline, rgbfade, spin).
//! Each frame is computed once from the elapsed time; the same table drives
//! the CPU reference [`apply`] and the GPU composite shader, so both use the
//! native integer arithmetic on straight BGRA words (`0xAARRGGBB`).
//!
//! Where a native routine leaves the alpha byte undefined (the opaque-layer
//! constant blends) the alpha bytes are blended like the colour channels.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Header words in row 0 of every frame table.
pub const HEADER: usize = 16;
/// Regions a native rotate scanline can hold (tRotateDrawData::region).
pub const REGIONS: usize = 5;
/// Words of one span row: count, regions, then the src1 and src2 lines.
pub const SPAN_WORDS: usize = 1 + 3 * REGIONS + 10;

pub const KIND_SPANS: i32 = 1;
pub const KIND_MOSAIC: i32 = 2;
pub const KIND_TURN: i32 = 3;
pub const KIND_RIPPLE: i32 = 4;
pub const KIND_RGB_FADE: i32 = 5;
pub const KIND_COLUMNS: i32 = 6;

/// Span region types: background colour, src1, src2, or src1/src2 blended at
/// the frame ratio with the src1 line's coordinates.
pub const SPAN_BACKGROUND: i32 = 0;
pub const SPAN_SRC1: i32 = 1;
pub const SPAN_SRC2: i32 = 2;
pub const SPAN_BLEND: i32 = 3;

/// Destination layer blending used by blends that depend on the layer type
/// (`ltOpaque` and others, `ltAlpha`, `ltAddAlpha`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerBlend {
    #[default]
    Opaque,
    Alpha,
    AddAlpha,
}

/// One native transition provider with its resolved options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "program", rename_all = "snake_case", deny_unknown_fields)]
pub enum Program {
    /// extrans `wave`: raster scroll by a sine whose amplitude and angular
    /// speed rise and fall, cross-faded, edges filled with a fading colour.
    Wave { max_h: i32, max_omega: f64, bg1: u32, bg2: u32, wave_type: i32, blend: LayerBlend },
    /// extrans `mosaic`: square blocks growing to `max_size` and back.
    Mosaic { max_size: i32 },
    /// extrans `turn`: 64x64 tiles flipping from the bottom left.
    Turn { bg: u32 },
    /// extrans `rotatezoom` / `rotatevanish` (one handler, two option sets).
    RotateZoom {
        factor: f64,
        target_factor: f64,
        accel: f64,
        twist: f64,
        twist_accel: f64,
        center: [i32; 2],
        fix_src1: bool,
    },
    /// extrans `rotateswap`.
    RotateSwap { bg: u32, twist: f64 },
    /// extrans `ripple`: displacement-map ripple, cross-faded.
    Ripple { center: [i32; 2], width: i32, roundness: f32, speed: f32, max_drift: i32 },
    /// extNagano `scanline`: alternate rows push the new image in.
    ScanLine,
    /// extNagano `rgbfade`: per-channel delayed cross-fade.
    RgbFade { delay: [i32; 4] },
    /// extNagano `spin`: both images turn about vertical axes.
    Spin { type1: i32, type2: i32 },
}

/// One frame's table: `rows` rows of `width` words, row 0 is the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: usize,
    pub rows: usize,
    pub words: Vec<i32>,
}

impl Frame {
    fn new(kind: i32, width: usize, rows: usize, size: [u32; 2]) -> Self {
        let width = width.max(HEADER);
        let mut f = Self { width, rows: rows + 1, words: vec![0; width * (rows + 1)] };
        f.words[0] = kind;
        f.words[14] = size[0] as i32;
        f.words[15] = size[1] as i32;
        f
    }
    pub fn kind(&self) -> i32 {
        self.words[0]
    }
    pub fn header(&self, i: usize) -> i32 {
        self.words[i]
    }
    fn set(&mut self, i: usize, v: i32) {
        self.words[i] = v;
    }
    fn row_mut(&mut self, row: usize) -> &mut [i32] {
        let w = self.width;
        &mut self.words[(row + 1) * w..(row + 2) * w]
    }
    fn row(&self, row: usize) -> &[i32] {
        &self.words[(row + 1) * self.width..(row + 2) * self.width]
    }
    /// The `i`th word of the data area (rows after the header, row-major).
    fn data(&self, i: usize) -> i32 {
        self.words[self.width + i]
    }
    /// Little-endian bytes for an RGBA8 table texture (one word per texel).
    pub fn texels(&self) -> Vec<u8> {
        self.words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
}

/// Native time handling: elapsed clamps to the transition time.
fn clamp_time(elapsed: u64, time: u64) -> (i64, i64) {
    let time = time.max(1) as i64;
    ((elapsed as i64).min(time), time)
}

impl Program {
    /// Option checks of the native providers' StartTransition that do not
    /// depend on the image size.
    pub fn validate_options(&self) -> Result<()> {
        match self {
            Self::Wave { max_omega, .. } => ensure!(max_omega.is_finite(), "wave maxomega"),
            Self::Mosaic { max_size } => ensure!(*max_size >= 2 && *max_size <= 4096, "mosaic maxsize must be 2..4096"),
            Self::RotateZoom { factor, target_factor, accel, twist, twist_accel, .. } => ensure!(
                [factor, target_factor, accel, twist, twist_accel].iter().all(|v| v.is_finite()),
                "rotate options must be finite"
            ),
            Self::RotateSwap { twist, .. } => ensure!(twist.is_finite(), "rotateswap twist"),
            Self::Ripple { width, roundness, max_drift, speed, .. } => {
                ensure!(matches!(width, 16 | 32 | 64 | 128), "rwidth must be 16, 32, 64 or 128");
                ensure!(*roundness > 0.0 && roundness.is_finite(), "roundness cannot be nagative or equal to 0");
                ensure!(speed.is_finite(), "ripple speed");
                ensure!((0..128).contains(max_drift), "maxdrift cannot be nagative or larger than 127");
            }
            Self::RgbFade { delay } => ensure!(delay.iter().all(|d| (0..=255).contains(d)), "rgbfade delay"),
            Self::Turn { .. } | Self::ScanLine | Self::Spin { .. } => {}
        }
        Ok(())
    }

    /// All StartTransition checks for a `size` image.
    pub fn validate(&self, size: [u32; 2]) -> Result<()> {
        ensure!(size[0] > 0 && size[1] > 0 && size[0] <= 16384 && size[1] <= 16384, "transition size");
        self.validate_options()?;
        if let Self::Ripple { center, max_drift, .. } = self {
            ensure!(
                center[0] >= 0 && center[1] >= 0 && (center[0] as u32) < size[0] && (center[1] as u32) < size[1],
                "centerx and centery cannot be out of the image"
            );
            ensure!(
                (*max_drift as u32) < size[0] && (*max_drift as u32) < size[1],
                "maxdrift must be lesser than both image width and height"
            );
        }
        Ok(())
    }

    /// The table for `elapsed` of `time` milliseconds over a `size` image.
    pub fn frame(&self, elapsed: u64, time: u64, size: [u32; 2]) -> Result<Frame> {
        self.validate(size)?;
        let (w, h) = (size[0] as i32, size[1] as i32);
        let (cur, time) = clamp_time(elapsed, time);
        let mut frame = self.table(cur, time, w, h, size)?;
        // EndProcess stops at the full time; MakeFinalImage shows src2.
        frame.set(9, i32::from(cur == time));
        Ok(frame)
    }

    fn table(&self, cur: i64, time: i64, w: i32, h: i32, size: [u32; 2]) -> Result<Frame> {
        Ok(match self {
            Self::Wave { max_h, max_omega, bg1, bg2, wave_type, blend } => {
                let half = time / 2;
                let mut t = cur;
                if t >= half {
                    t = time - t;
                }
                let t = t.max(0);
                let tt = ((std::f64::consts::PI / 2.0) * t as f64 / half.max(1) as f64).sin();
                let cur_h = (tt * f64::from(*max_h)) as i32;
                let omega = match wave_type {
                    1 => max_omega * (time - cur) as f64 / time as f64,
                    2 => max_omega * cur as f64 / time as f64,
                    _ => max_omega * tt,
                };
                let start = -omega * f64::from(h / 2);
                let ratio = ((cur * 255 / time) as i32).min(255);
                let mut f = Frame::new(KIND_SPANS, SPAN_WORDS, h as usize, size);
                f.set(1, ratio);
                f.set(2, blend_argb(*bg1, *bg2, ratio as u32) as i32);
                f.set(3, *blend as i32);
                for y in 0..h {
                    let d = ((f64::from(y) * omega + start).sin() * f64::from(cur_h)) as i32;
                    let row = f.row_mut(y as usize);
                    let mut n = 0;
                    let mut push = |l: i32, r: i32, ty: i32| {
                        let (l, r) = (l.max(0), r.min(w));
                        if l < r {
                            row[1 + 3 * n..4 + 3 * n].copy_from_slice(&[l, r, ty]);
                            n += 1;
                        }
                    };
                    if d > 0 {
                        push(0, d, SPAN_BACKGROUND);
                    }
                    if d < 0 {
                        push(d + w, w, SPAN_BACKGROUND);
                    }
                    push(d, w + d, SPAN_BLEND);
                    row[0] = n as i32;
                    row[16..21].copy_from_slice(&[d, 0, y << 16, 65536, 0]);
                }
                f
            }
            Self::Mosaic { max_size } => {
                let half = time / 2;
                let mut t = cur;
                if t >= half {
                    t = time - t;
                }
                let t = t.max(0);
                let bs = ((i64::from(*max_size) - 2) * t / half.max(1) + 2) as i32;
                let ratio = ((cur * 255 / time) as i32).min(255);
                let (x, y) = ((w / 2) / bs * bs, (h / 2) / bs * bs);
                let mut ox = (w - bs) / 2 - x;
                let mut oy = (h - bs) / 2 - y;
                if ox > 0 {
                    ox -= bs;
                }
                if oy > 0 {
                    oy -= bs;
                }
                let mut f = Frame::new(KIND_MOSAIC, HEADER, 0, size);
                f.set(1, ratio);
                f.set(4, bs);
                f.set(5, ox);
                f.set(6, oy);
                f
            }
            Self::Turn { bg } => {
                let xc = (w - 1) / 64 + 1;
                let yc = (h - 1) / 64 + 1;
                let phase = (cur * i64::from(64 + (xc + yc) * TURN_WIDTH_FACTOR) / time) as i32 - yc * TURN_WIDTH_FACTOR;
                let table = turn_table();
                let mut f = Frame::new(KIND_TURN, 6, 64 * 64, size);
                f.set(2, *bg as i32);
                f.set(4, phase);
                for (i, p) in table.iter().enumerate() {
                    f.row_mut(i)[..6].copy_from_slice(&[p.start, p.len, p.sx, p.sy, p.stepx, p.stepy]);
                }
                f
            }
            Self::RotateZoom { .. } | Self::RotateSwap { .. } => {
                let bg = match self {
                    Self::RotateSwap { bg, .. } => *bg,
                    _ => 0,
                };
                let mut lines = vec![RotateLine::default(); h as usize];
                for l in &mut lines {
                    l.count = 1;
                    l.region[0] = [0, w, SPAN_BACKGROUND];
                }
                let mut r = Rotate { w, h, lines };
                self.rotate_positions(&mut r, cur as i32, time as i32);
                let mut f = Frame::new(KIND_SPANS, SPAN_WORDS, h as usize, size);
                f.set(2, bg as i32);
                for (y, l) in r.lines.iter().enumerate() {
                    let row = f.row_mut(y);
                    row[0] = l.count as i32;
                    for i in 0..l.count {
                        row[1 + 3 * i..4 + 3 * i].copy_from_slice(&l.region[i]);
                    }
                    row[16..21].copy_from_slice(&l.src[0]);
                    row[21..26].copy_from_slice(&l.src[1]);
                }
                f
            }
            Self::Ripple { center, width: rw, roundness, speed, max_drift } => {
                let table = ripple_table([w, h], *center, *rw, *roundness, *max_drift);
                let ratio = ((cur * 255 / time) as i32).min(255);
                let mut phase = (f64::from(*speed) * ((1.0 / (RIPPLE_PI * 2.0)) * (1.0 / 1000.0)) * cur as f64
                    * f64::from(*rw)) as i32
                    % rw;
                if phase < 0 {
                    phase = 0;
                }
                phase = rw - phase - 1;
                let s = (RIPPLE_PI * cur as f64 / time as f64).sin() as f32;
                let limit = max_drift * RIPPLE_DRIFT_PREC;
                let drift = ((s * (*max_drift * RIPPLE_DRIFT_PREC) as f32) as i32).clamp(0, (limit - 1).max(0));
                let (mw, mh) = (table.map_w as usize, table.map_h as usize);
                let entries = (*rw * RIPPLE_DIR_PREC) as usize;
                let data = mw * mh + entries;
                let rows = data.div_ceil(mw.max(HEADER));
                let mut f = Frame::new(KIND_RIPPLE, mw, rows, size);
                f.set(1, ratio);
                f.set(4, center[0]);
                f.set(5, center[1]);
                f.set(6, table.map_w);
                f.set(7, table.map_h);
                let base = f.width;
                for (i, v) in table.displace.iter().enumerate() {
                    f.words[base + i] = i32::from(*v);
                }
                let drift_row = if limit > 0 {
                    let start = drift as usize * *rw as usize * (2 * RIPPLE_DIR_PREC as usize) + phase as usize * RIPPLE_DIR_PREC as usize;
                    &table.drift[start..start + entries]
                } else {
                    &[][..]
                };
                for i in 0..entries {
                    f.words[base + mw * mh + i] = drift_row.get(i).map_or(0, |v| i32::from(*v));
                }
                f
            }
            Self::ScanLine => {
                let pos = if cur >= time { w } else { (i64::from(w) * cur / time) as i32 };
                let mut f = Frame::new(KIND_SPANS, SPAN_WORDS, h as usize, size);
                for y in 0..h {
                    let row = f.row_mut(y as usize);
                    let (a, b) = if y & 1 == 0 {
                        ([0, pos, SPAN_SRC2], [pos, w, SPAN_SRC1])
                    } else {
                        ([0, w - pos, SPAN_SRC1], [w - pos, w, SPAN_SRC2])
                    };
                    row[0] = 2;
                    row[1..4].copy_from_slice(&a);
                    row[4..7].copy_from_slice(&b);
                    let (l1, l2) = if y & 1 == 0 { ([pos, 0], [0, (w - pos) << 16]) } else { ([0, pos << 16], [w - pos, 0]) };
                    row[16..21].copy_from_slice(&[l1[0], l1[1], y << 16, 65536, 0]);
                    row[21..26].copy_from_slice(&[l2[0], l2[1], y << 16, 65536, 0]);
                }
                f
            }
            Self::RgbFade { delay } => {
                let d: Vec<i64> = delay.iter().map(|v| i64::from(*v) * time / 255).collect();
                let max = i64::from(*delay.iter().max().unwrap());
                let eff = ((255 - max) * time / 255).max(1);
                let mut f = Frame::new(KIND_RGB_FADE, HEADER, 0, size);
                for (i, di) in d.iter().enumerate() {
                    f.set(4 + i, (((cur - di) * 255) / eff).clamp(0, 255) as i32);
                }
                f.set(8, if cur == 0 { 1 } else if cur == time { 2 } else { 0 });
                f
            }
            Self::Spin { type1, type2 } => {
                let pos = cur.max(1);
                let r = pos as f64 / time as f64;
                let sign1 = if type1 & 1 == 0 { 1.0 } else { -1.0 };
                let sign2 = -(if type2 & 1 == 0 { 1.0 } else { -1.0 });
                let theta1 = if *type1 == -1 { 0.0 } else { sign1 * (std::f64::consts::PI * 0.5) * r };
                let theta2 = if *type2 == -1 { 0.0 } else { sign2 * (std::f64::consts::PI * 0.5) * (r - 1.0) };
                let (c1, s1) = spin_columns(w, *type1, theta1);
                let (c2, s2) = spin_columns(w, *type2, theta2);
                let mut f = Frame::new(KIND_COLUMNS, w as usize, 5, size);
                for x in 0..w as usize {
                    let ok1 = (0..w).contains(&c1[x]);
                    let ok2 = (0..w).contains(&c2[x]);
                    let sel = if !ok1 {
                        if ok2 { 1 } else { -1 }
                    } else if ok2 && s2[x] < s1[x] {
                        1
                    } else {
                        0
                    };
                    f.row_mut(0)[x] = sel;
                    f.row_mut(1)[x] = c1[x];
                    f.row_mut(2)[x] = s1[x];
                    f.row_mut(3)[x] = c2[x];
                    f.row_mut(4)[x] = s2[x];
                }
                f
            }
        })
    }

    fn rotate_positions(&self, r: &mut Rotate, cur: i32, time: i32) {
        let (w, h) = (r.w, r.h);
        let (scx, scy) = (w / 2, h / 2);
        let zm0 = cur as f32 / time as f32;
        match self {
            Self::RotateZoom { factor, target_factor, accel, twist, twist_accel, center, fix_src1 } => {
                r.add_source(&[[0, 0], [w - 1, 0], [0, h - 1]], if *fix_src1 { 1 } else { 2 });
                let curve = |v: f32, a: f64| -> f32 {
                    if a < 0.0 {
                        (1.0 - (1.0 - f64::from(v)).powf(-a) as f32) as f32
                    } else if a > 0.0 {
                        f64::from(v).powf(a) as f32
                    } else {
                        v
                    }
                };
                let mut zm = curve(zm0, *accel);
                let cx = ((scx - center[0]) as f32 * zm + center[0] as f32) as i32;
                let cy = ((scy - center[1]) as f32 * zm + center[1] as f32) as i32;
                let tm = curve(zm0, *twist_accel);
                let rad = if cur == time { 0.0 } else { (2.0 * 3.14159265368979 * twist * f64::from(tm)) as f32 };
                zm = ((target_factor - factor) * f64::from(zm) + factor) as f32;
                let s = (f64::from(rad).sin() * f64::from(zm)) as f32;
                let c = (f64::from(rad).cos() * f64::from(zm)) as f32;
                let p = |x: i32, y: i32| -> [i32; 2] {
                    [
                        (x as f32 * c + y as f32 * s + scx as f32) as i32,
                        (x as f32 * -s + y as f32 * c + scy as f32) as i32,
                    ]
                };
                let pts = [p(-cx, -cy), p(w - 1 - cx, -cy), p(-cx, h - 1 - cy)];
                r.add_source(&pts, if *fix_src1 { 2 } else { 1 });
            }
            Self::RotateSwap { twist, .. } => {
                let twist = (twist * 3.14159265368979 * 2.0) as f32;
                let zm = zm0;
                let place = |r: &mut Rotate, which: i32| {
                    let (tm, cx, cy, rad, scale);
                    if which == 1 {
                        let t = zm * zm;
                        cx = ((-scx) as f32 * t + scx as f32) as f64 + (f64::from(t) * 3.14159265368979).sin() * f64::from(scx) * 1.5;
                        cy = (-scy) as f32 * t + scy as f32;
                        rad = t * twist;
                        tm = 1.0 - t;
                        scale = tm;
                    } else {
                        let t = (1.0 - (1.0 - f64::from(zm)) * (1.0 - f64::from(zm))) as f32;
                        cx = ((scx - (w - 1)) as f32 * t + (w - 1) as f32) as f64 - (f64::from(t) * 3.14159265368979).sin() * f64::from(scx) * 1.5;
                        cy = (scy - (h - 1)) as f32 * t + (h - 1) as f32;
                        rad = ((-1.0 + f64::from(t)) * f64::from(twist)) as f32;
                        tm = t;
                        scale = t;
                    }
                    let cx = cx as i32;
                    let cy = cy as i32;
                    let s = (f64::from(rad).sin() * f64::from(scale)) as f32;
                    let c = (f64::from(rad).cos() * f64::from(scale)) as f32;
                    let p = |x: i32, y: i32| -> [i32; 2] {
                        [
                            (x as f32 * c + y as f32 * s + cx as f32) as i32,
                            ((x as f32 * -s + y as f32 * c) * tm + cy as f32) as i32,
                        ]
                    };
                    r.add_source(&[p(-scx, -scy), p(w - 1 - scx, -scy), p(-scx, h - 1 - scy)], which);
                };
                // The native switch enters at src1 from the half time on,
                // otherwise at src2, then draws the other one over it.
                if cur >= time / 2 {
                    place(r, 1);
                    place(r, 2);
                } else {
                    place(r, 2);
                    place(r, 1);
                }
            }
            _ => unreachable!(),
        }
    }
}

const TURN_WIDTH_FACTOR: i32 = 2;
const TURN_GLOSS: [u32; 64] = {
    let mut g = [0; 64];
    let head = [0, 0, 0, 0, 16, 48, 80, 128, 192, 128, 80, 48, 16];
    let mut i = 0;
    while i < head.len() {
        g[i] = head[i];
        i += 1;
    }
    g
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnParams {
    pub start: i32,
    pub len: i32,
    pub sx: i32,
    pub sy: i32,
    pub ex: i32,
    pub ey: i32,
    pub stepx: i32,
    pub stepy: i32,
}

/// The `turn` deformation table, generated as extrans
/// maketable/mkturntranstable.pl does: tile phase `n` (1..62) maps each
/// scanline of a 64x64 square onto a lozenge. Rows 0 and 63 are unused.
pub fn turn_table() -> &'static [TurnParams; 64 * 64] {
    static TABLE: std::sync::OnceLock<Box<[TurnParams; 64 * 64]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = Box::new([TurnParams::default(); 64 * 64]);
        let pi = 3.14159265358979f64;
        for n in 1..=62i32 {
            let (ax, ay) = if n < 32 {
                let p = n * n / 31;
                let d = ((f64::from(p) * pi / 64.0).sin() * 4.0) as i32;
                (p - d, 63 - p - d)
            } else {
                let p = 63 - (63 - n) * (63 - n) / 31;
                let d = ((f64::from(63 - p) * pi / 64.0).sin() * 4.0) as i32;
                (63 - p + d, p + d)
            };
            let (bx, by) = (63 - ax, 63 - ay);
            for y in 0..64i32 {
                let fdiv = |a: i32, b: i32| (f64::from(a) / f64::from(b)) as i32;
                let l = if y <= ay {
                    if ay == 0 { 0 } else { fdiv(ax * y, ay) }
                } else if ay != 63 {
                    ax + fdiv((63 - ax) * (y - ay), 63 - ay)
                } else {
                    63
                };
                let mut r = if y <= by {
                    if by == 0 { 63 } else { fdiv(bx * y, by) }
                } else if by != 63 {
                    bx + fdiv((63 - bx) * (y - by), 63 - by)
                } else {
                    63
                };
                if l > r {
                    r = l;
                }
                let len = r - l + 1;
                let (sx, sy) = if y <= ay { (0, if ay != 0 { fdiv(63 * y, ay) } else { 0 }) } else { (fdiv(63 * (y - ay), 63 - ay), 63) };
                let (ex, ey) = if y <= by { (if by != 0 { fdiv(63 * y, by) } else { 63 }, 0) } else { (63, fdiv(63 * (y - by), 63 - by)) };
                let step = |e: i32, s: i32| {
                    if len >= 2 { (f64::from(e - s) / f64::from(len - 1) * 65536.0) as i32 } else { 0 }
                };
                t[(n * 64 + y) as usize] = TurnParams {
                    start: l,
                    len,
                    sx: sx << 16,
                    sy: sy << 16,
                    ex: ex << 16,
                    ey: ey << 16,
                    stepx: step(ex, sx),
                    stepy: step(ey, sy),
                };
            }
        }
        t
    })
}

#[derive(Clone, Copy, Debug, Default)]
struct RotateLine {
    count: usize,
    region: [[i32; 3]; REGIONS],
    /// start, sx, sy, stepx, stepy for src1 and src2.
    src: [[i32; 5]; 2],
}
struct Rotate {
    w: i32,
    h: i32,
    lines: Vec<RotateLine>,
}
impl Rotate {
    /// tTVPBaseRotateTransHandler::AddLine.
    fn add_line(&mut self, line: i32, mut left: i32, mut right: i32, ty: i32) {
        left = left.max(0);
        right = right.min(self.w);
        if left >= right {
            return;
        }
        let d = &mut self.lines[line as usize];
        let mut i = 0;
        while i < d.count {
            let [l, r, t] = d.region[i];
            if l == r {
                i += 1;
                continue;
            }
            if l >= left && r <= right {
                d.region[i][1] = l;
                i += 1;
                continue;
            }
            if l < left && r > right {
                if d.count < d.region.len() {
                    d.region[d.count] = [right, r, t];
                    d.count += 1;
                }
                d.region[i][1] = left;
                break;
            }
            if l < left && r > left {
                d.region[i][1] = left;
                i += 1;
                continue;
            }
            if l < right && r > right {
                d.region[i][0] = right;
            }
            i += 1;
        }
        let slot = (0..d.count).find(|&i| d.region[i][0] == d.region[i][1]).unwrap_or(d.count);
        if slot >= d.region.len() {
            return;
        }
        d.region[slot] = [left, right, ty];
        if slot == d.count {
            d.count += 1;
        }
    }

    /// tTVPBaseRotateTransHandler::AddSource (LayerBitmapIntf affine scan).
    fn add_source(&mut self, points: &[[i32; 2]; 3], ty: i32) {
        let (w, h) = (self.w, self.h);
        let px = [points[0][0], points[1][0], points[1][0] - points[0][0] + points[2][0], points[2][0]];
        let py = [points[0][1], points[1][1], points[1][1] - points[0][1] + points[2][1], points[2][1]];
        let (mut top, mut bottom) = (0usize, 0usize);
        let (mut left, mut right, mut first, mut last) = (px[0], px[0], py[0], py[0]);
        for i in 1..4 {
            left = left.min(px[i]);
            right = right.max(px[i]);
            if first > py[i] {
                first = py[i];
                top = i;
            }
            if last < py[i] {
                last = py[i];
                bottom = i;
            }
        }
        if left >= w || right < 0 || first >= h || last < 0 {
            return;
        }
        let mut y = first.max(0);
        let ylim = (h - 1).min(last);
        let dec = |v: usize| (v + 3) & 3;
        let inc = |v: usize| (v + 1) & 3;
        let (mut pd, mut pdn) = (top, dec(top));
        while pdn != bottom && py[pdn] < y {
            pdn = dec(pdn);
            pd = dec(pd);
        }
        while pdn != bottom && py[pdn] == y {
            pd = dec(pd);
            pdn = dec(pdn);
        }
        let (mut pa, mut pan) = (top, inc(top));
        while pan != bottom && py[pan] < y {
            pan = inc(pan);
            pa = inc(pa);
        }
        while pan != bottom && py[pan] == y {
            pa = inc(pa);
            pan = inc(pan);
        }
        let xstep = |a: usize, b: usize| {
            let span = py[b].wrapping_sub(py[a]).wrapping_add(1);
            if span != 0 { 65536i32.wrapping_mul(px[b].wrapping_sub(px[a])) / span } else { 65536 }
        };
        let dstep = |a: usize, b: usize| {
            let span = py[b].wrapping_sub(py[a]).wrapping_add(1);
            if span == 0 {
                return 65536;
            }
            let v = match a {
                0 => h,
                1 => -w,
                2 => -h,
                _ => w,
            };
            65536i32.wrapping_mul(v) / span
        };
        let astep = |a: usize, b: usize| {
            let span = py[b].wrapping_sub(py[a]).wrapping_add(1);
            if span == 0 {
                return 65536;
            }
            let v = match a {
                0 => w,
                1 => h,
                2 => -w,
                _ => -h,
            };
            65536i32.wrapping_mul(v) / span
        };
        let dstart = |a: usize| match a {
            0 | 3 => 0,
            1 => w * 65536 - 1,
            _ => h * 65536 - 1,
        };
        let astart = |a: usize| match a {
            0 | 1 => 0,
            2 => w * 65536 - 1,
            _ => h * 65536 - 1,
        };
        let mut pdstepx = xstep(pd, pdn);
        let mut pastepx = xstep(pa, pan);
        let mut sdstep = dstep(pd, pdn);
        let mut sastep = astep(pa, pan);
        let mut pdx = px[pd].wrapping_mul(65536);
        if py[pd] < y {
            pdx = pdx.wrapping_add(pdstepx.wrapping_mul(y - py[pd]));
        }
        let mut pax = px[pa].wrapping_mul(65536);
        if py[pa] < y {
            pax = pax.wrapping_add(pastepx.wrapping_mul(y - py[pa]));
        }
        let mut sd = dstart(pd);
        if py[pd] < y {
            sd = sd.wrapping_add(sdstep.wrapping_mul(y - py[pd]));
        }
        let mut sa = astart(pa);
        if py[pa] < y {
            sa = sa.wrapping_add(sastep.wrapping_mul(y - py[pa]));
        }
        while y <= ylim {
            let mut ddx = pdx >> 16;
            let mut adx = pax >> 16;
            let (mut dx, mut dy) = match pd {
                0 => (0, sd),
                1 => (sd, 0),
                2 => (w * 65536 - 1, sd),
                _ => (sd, h * 65536 - 1),
            };
            let (mut ax, mut ay) = match pa {
                0 => (sa, 0),
                1 => (w * 65536 - 1, sa),
                2 => (sa, h * 65536 - 1),
                _ => (0, sa),
            };
            if adx < ddx {
                std::mem::swap(&mut dx, &mut ax);
                std::mem::swap(&mut dy, &mut ay);
                std::mem::swap(&mut adx, &mut ddx);
            }
            let (sxs, sys) = if adx != ddx {
                let n = adx - ddx + 1;
                (ax.wrapping_sub(dx).wrapping_add(1) / n, ay.wrapping_sub(dy).wrapping_add(1) / n)
            } else {
                (65536, 65536)
            };
            self.add_line(y, ddx, adx + 1, ty);
            self.lines[y as usize].src[(ty - 1) as usize] = [ddx, dx, dy, sxs, sys];
            if py[pdn] == y {
                loop {
                    pd = dec(pd);
                    pdn = dec(pdn);
                    if !(pdn != bottom && py[pdn] == y) {
                        break;
                    }
                }
                pdstepx = xstep(pd, pdn);
                sdstep = dstep(pd, pdn);
                sd = dstart(pd);
                pdx = px[pd].wrapping_mul(65536);
            }
            if py[pan] == y {
                loop {
                    pa = inc(pa);
                    pan = inc(pan);
                    if !(pan != bottom && py[pan] == y) {
                        break;
                    }
                }
                pastepx = xstep(pa, pan);
                sastep = astep(pa, pan);
                sa = astart(pa);
                pax = px[pa].wrapping_mul(65536);
            }
            pdx = pdx.wrapping_add(pdstepx);
            pax = pax.wrapping_add(pastepx);
            sd = sd.wrapping_add(sdstep);
            sa = sa.wrapping_add(sastep);
            y += 1;
        }
    }
}

const RIPPLE_DIR_PREC: i32 = 32;
const RIPPLE_DRIFT_PREC: i32 = 4;
/// ripple.cpp defines its own M_PI when the compiler has none; the
/// constant as written there.
const RIPPLE_PI: f64 = 3.14159263589793238462;

struct RippleTable {
    key: ([i32; 2], [i32; 2], i32, u32, i32),
    map_w: i32,
    map_h: i32,
    displace: Vec<u16>,
    drift: Vec<u16>,
}

/// tTVPRippleTable::MakeTable, cached like the native four-entry cache.
fn ripple_table(size: [i32; 2], center: [i32; 2], rw: i32, roundness: f32, max_drift: i32) -> Arc<RippleTable> {
    static CACHE: Mutex<Vec<Arc<RippleTable>>> = Mutex::new(Vec::new());
    let key = (size, center, rw, roundness.to_bits(), max_drift);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = cache.iter().position(|t| t.key == key) {
        let t = cache.remove(i);
        cache.insert(0, t.clone());
        return t;
    }
    let [w, h] = size;
    let map_w = if center[0] < w >> 1 { w - center[0] } else { center[0] };
    let map_h = if center[1] < h >> 1 { h - center[1] } else { center[1] };
    let mask = rw - 1;
    let mut displace = Vec::with_capacity((map_w * map_h) as usize);
    for y in 0..map_h {
        let yy = ((y as f32 as f64 + 0.5) * f64::from(roundness)) as f32;
        let fac = (1.0 / f64::from(yy)) as f32;
        for x in 0..map_w {
            let xx = (x as f32 as f64 + 0.5) as f32;
            let dir = (f64::from(xx * fac).atan() * ((1.0 / (RIPPLE_PI / 2.0)) * f64::from(RIPPLE_DIR_PREC))) as i32;
            let dist = (f64::from(xx * xx + yy * yy).sqrt() as i32) & mask;
            displace.push((dist * RIPPLE_DIR_PREC + dir) as u16);
        }
    }
    let rcp = (1.0 / rw as f32 as f64) as f32;
    let form: Vec<i32> = (0..rw)
        .map(|wi| {
            let rad = (f64::from(wi as f32 * rcp) * (RIPPLE_PI * -2.0)) as f32;
            let s = ((f64::from(rad).sin() + f64::from(rad * 2.0 - 2.0).sin() * 0.2) / 1.19) as f32;
            let s = (s * s).clamp(-1.0, 1.0);
            let s = (f64::from(s) * 2048.0) as f32;
            (if s < 0.0 { s - 0.5 } else { s + 0.5 }) as i32
        })
        .collect();
    let round = |v: f32| (if v < 0.0 { v - 0.5 } else { v + 0.5 }) as i32;
    let (mut cos, mut sin) = ([0i32; 32], [0i32; 32]);
    for wi in 0..RIPPLE_DIR_PREC as usize {
        let fdir = (RIPPLE_PI * 0.5 - (f64::from(wi as f32) + 0.5) * ((1.0 / f64::from(RIPPLE_DIR_PREC as f32)) * (RIPPLE_PI / 2.0))) as f32;
        cos[wi] = round((f64::from(fdir).cos() * 2048.0) as f32);
        sin[wi] = round((f64::from(fdir).sin() * 2048.0) as f32);
    }
    let step = (rw * RIPPLE_DIR_PREC) as usize;
    let mut drift = vec![0u16; (max_drift * RIPPLE_DRIFT_PREC * rw * 2 * RIPPLE_DIR_PREC) as usize];
    for d in 0..max_drift * RIPPLE_DRIFT_PREC {
        let fdrift = (d << 10) / RIPPLE_DRIFT_PREC;
        let base = (d * rw * 2 * RIPPLE_DIR_PREC) as usize;
        for wi in 0..rw as usize {
            let fd = form[wi].wrapping_mul(fdrift) >> 10;
            for dir in 0..RIPPLE_DIR_PREC as usize {
                let xd = cos[dir].wrapping_mul(fd) >> 11;
                let yd = sin[dir].wrapping_mul(fd) >> 11;
                let v = (((xd >> 11) as i8 as i32) << 8).wrapping_add((yd >> 11) as i8 as i32) as u16;
                let at = base + wi * RIPPLE_DIR_PREC as usize + dir;
                drift[at] = v;
                drift[at + step] = v;
            }
        }
    }
    let t = Arc::new(RippleTable { key, map_w, map_h, displace, drift });
    cache.insert(0, t.clone());
    cache.truncate(4);
    t
}

/// extNagano spin ComputeColumns: source column and vertical scale (x256)
/// per destination column; invalid columns hold `w`.
fn spin_columns(w: i32, ty: i32, theta: f64) -> (Vec<i32>, Vec<i32>) {
    if ty == -1 {
        return ((0..w).collect(), vec![256; w as usize]);
    }
    let d = f64::from(w * 2);
    let axis = match ty {
        4 | 5 => 0.0,
        6 | 7 => f64::from(w),
        _ => f64::from(w) * 0.5,
    };
    let (c, s) = (theta.cos(), theta.sin());
    let round = |v: f64| (v + 0.5).floor() as i32;
    let mut col = vec![w; w as usize];
    let mut slope = vec![256; w as usize];
    for x in 0..w {
        let u = f64::from(x) - axis;
        let denom = d * c - u * s;
        if denom.abs() > 1e-6 {
            let x0 = u * d / denom;
            let sx = axis + x0;
            let zpd = x0 * s + d;
            if zpd > 1e-6 && sx >= 0.0 && sx < f64::from(w) {
                col[x as usize] = round(sx).clamp(0, w - 1);
                slope[x as usize] = round(256.0 * zpd / d).max(1);
            }
        }
    }
    (col, slope)
}

/// common.h Blend: packed per-channel blend of two ARGB words (0 = a).
pub fn blend_argb(a: u32, b: u32, opa: u32) -> u32 {
    let ch = |shift: u32| {
        let t = (a >> shift) & 0xff;
        (t.wrapping_add(((b >> shift) & 0xff).wrapping_sub(t).wrapping_mul(opa) >> 8) & 0xff) << shift
    };
    let lo = |mask: u32| {
        let t = a & mask;
        mask & t.wrapping_add((b & mask).wrapping_sub(t).wrapping_mul(opa) >> 8)
    };
    lo(0xff) | lo(0xff00) | lo(0xff0000) | ch(24)
}

/// tvpgl const_alpha_blend (opaque destinations); alpha blended per channel.
pub fn blend_opaque(s1: u32, s2: u32, opa: u32) -> u32 {
    let mut lo = s1 & 0xff00ff;
    lo = lo.wrapping_add((s2 & 0xff00ff).wrapping_sub(lo).wrapping_mul(opa) >> 8) & 0xff00ff;
    let (g1, g2) = (s1 & 0xff00, s2 & 0xff00);
    let g = g1.wrapping_add(g2.wrapping_sub(g1).wrapping_mul(opa) >> 8) & 0xff00;
    let (a1, a2) = (s1 >> 24, s2 >> 24);
    let a = a1.wrapping_add(a2.wrapping_sub(a1).wrapping_mul(opa) >> 8) & 0xff;
    lo | g | a << 24
}

/// TVPOpacityOnOpacityTable (krkrz tvpgl.c TVPCreateTable).
pub fn opacity_on_opacity(source: u32, dest: u32) -> u32 {
    if dest == 0 {
        return 255;
    }
    let at = (f64::from(dest) / 255.0) as f32;
    let bt = (f64::from(source) / 255.0) as f32;
    let mut c = bt / at;
    c /= (1.0 - f64::from(bt) + f64::from(c)) as f32;
    ((c * 255.0) as i32).min(255) as u32
}

/// tvpgl sd_const_alpha_blend_d (alpha destinations).
pub fn blend_alpha(s1: u32, s2: u32, opa: u32) -> u32 {
    let (o, io) = if opa > 127 { (opa + 1, 255 - opa) } else { (opa, 256 - opa) };
    let (a1, a2) = (s1 >> 24, s2 >> 24);
    let addr = (a2.wrapping_mul(o) & 0xff00) + (a1.wrapping_mul(io) >> 8);
    let alpha = opacity_on_opacity(addr >> 8, addr & 0xff);
    let mut lo = s1 & 0xff00ff;
    lo = lo.wrapping_add((s2 & 0xff00ff).wrapping_sub(lo).wrapping_mul(alpha) >> 8) & 0xff00ff;
    lo |= a1.wrapping_add(a2.wrapping_sub(a1).wrapping_mul(o) >> 8) << 24;
    let (g1, g2) = (s1 & 0xff00, s2 & 0xff00);
    lo | (g1.wrapping_add(g2.wrapping_sub(g1).wrapping_mul(alpha) >> 8) & 0xff00)
}

fn layer_blend(mode: i32, s1: u32, s2: u32, opa: u32) -> u32 {
    match mode {
        1 => blend_alpha(s1, s2, opa),
        2 => blend_argb(s1, s2, opa),
        _ => blend_opaque(s1, s2, opa),
    }
}

/// CPU reference: write one frame of `src1`→`src2` (`w*h` ARGB words each).
pub fn apply(frame: &Frame, src1: &[u32], src2: &[u32], dest: &mut [u32]) -> Result<()> {
    let (w, h) = (frame.header(14), frame.header(15));
    let n = (w as usize) * (h as usize);
    ensure!(src1.len() == n && src2.len() == n && dest.len() == n, "transition buffer size");
    for y in 0..h {
        for x in 0..w {
            dest[(y * w + x) as usize] = pixel(frame, src1, src2, x, y);
        }
    }
    Ok(())
}

/// One destination pixel of a frame; mirrors the WGSL composite mode.
pub fn pixel(f: &Frame, src1: &[u32], src2: &[u32], x: i32, y: i32) -> u32 {
    let (w, h) = (f.header(14), f.header(15));
    let at = |s: &[u32], sx: i32, sy: i32| s[(sy.clamp(0, h - 1) * w + sx.clamp(0, w - 1)) as usize];
    let ratio = f.header(1) as u32;
    let bg = f.header(2) as u32;
    if f.header(9) != 0 {
        return at(src2, x, y);
    }
    match f.kind() {
        KIND_SPANS => {
            let row = f.row(y as usize);
            for i in 0..row[0] as usize {
                let [l, r, ty] = [row[1 + 3 * i], row[2 + 3 * i], row[3 + 3 * i]];
                if l == r || x < l || x >= r {
                    continue;
                }
                if ty == SPAN_BACKGROUND {
                    return bg;
                }
                let line = if ty == SPAN_SRC2 { &row[21..26] } else { &row[16..21] };
                let k = x.wrapping_sub(line[0]);
                let sx = line[1].wrapping_add(k.wrapping_mul(line[3])) >> 16;
                let sy = line[2].wrapping_add(k.wrapping_mul(line[4])) >> 16;
                return match ty {
                    SPAN_SRC1 => at(src1, sx, sy),
                    SPAN_SRC2 => at(src2, sx, sy),
                    _ => layer_blend(f.header(3), at(src1, sx, sy), at(src2, sx, sy), ratio),
                };
            }
            bg
        }
        KIND_MOSAIC => {
            let (bs, ox, oy) = (f.header(4), f.header(5), f.header(6));
            let mx = ((x - ox) / bs * bs + ox + bs / 2).clamp(0, w - 1);
            let my = ((y - oy) / bs * bs + oy + bs / 2).clamp(0, h - 1);
            blend_argb(at(src1, mx, my), at(src2, mx, my), ratio)
        }
        KIND_TURN => {
            let (bx, by) = (x / 64, y / 64);
            let phase = (f.header(4) - (bx - by) * TURN_WIDTH_FACTOR).clamp(0, 63);
            if phase == 0 {
                return at(src1, x, y);
            }
            if phase == 63 {
                return at(src2, x, y);
            }
            let p = f.row((phase * 64 + y % 64) as usize);
            let local = x % 64;
            if local < p[0] || local >= p[0] + p[1] {
                return bg;
            }
            let k = local - p[0];
            let sx = p[2].wrapping_add(p[4].wrapping_mul(k)) >> 16;
            let yy = by * 64 + (p[3].wrapping_add(p[5].wrapping_mul(k)) >> 16);
            if yy >= h {
                return bg;
            }
            let s = at(if phase < 32 { src1 } else { src2 }, bx * 64 + sx, yy);
            let gl = TURN_GLOSS[phase as usize];
            if gl != 0 { blend_argb(s, 0xffffff, gl) } else { s }
        }
        KIND_RIPPLE => {
            let (cx, cy, mw) = (f.header(4), f.header(5), f.header(6));
            let mh = f.header(7);
            let mx = if x < cx { cx - x - 1 } else { x - cx };
            let my = if y < cy { cy - y - 1 } else { y - cy };
            let code = f.data((my * mw + mx) as usize);
            let v = f.data((mw * mh + code) as usize);
            let (dx, dy) = ((v >> 8) as i8 as i32, v as i8 as i32);
            let mut sx = if x < cx { x + dx } else { x - dx };
            let mut sy = if y < cy { y + dy } else { y - dy };
            if sx < 0 {
                sx = -sx;
            }
            if sy < 0 {
                sy = -sy;
            }
            if sx >= w {
                sx = w - 1 - (sx - w);
            }
            if sy >= h {
                sy = h - 1 - (sy - h);
            }
            blend_opaque(at(src1, sx, sy), at(src2, sx, sy), ratio)
        }
        KIND_RGB_FADE => {
            let (s1, s2) = (at(src1, x, y), at(src2, x, y));
            match f.header(8) {
                1 => return s1,
                2 => return s2,
                _ => {}
            }
            let o = [f.header(4), f.header(5), f.header(6), f.header(7)];
            let c = |s: u32, k: u32| ((s >> k) & 0xff) as i32;
            let (a1, a2) = (c(s1, 24), c(s2, 24));
            let [db, dg, dr, da] = if a2 == 0 || a1 == 0 {
                let da = if a2 == 0 { a1 - ((a1 * o[3]) >> 8) } else { (a2 * o[3]) >> 8 };
                [(c(s1, 0) * o[2]) & 0xff, (c(s1, 8) * o[1]) & 0xff, (c(s1, 16) * o[0]) & 0xff, da]
            } else {
                let mix = |k: u32, opa: i32| c(s1, k) + (((c(s2, k) - c(s1, k)) * opa) >> 8);
                [mix(0, o[2]), mix(8, o[1]), mix(16, o[0]), mix(24, o[3])]
            };
            ((da & 0xff) as u32) << 24 | ((dr & 0xff) as u32) << 16 | ((dg & 0xff) as u32) << 8 | (db & 0xff) as u32
        }
        KIND_COLUMNS => {
            let xi = x as usize;
            let sel = f.row(0)[xi];
            if sel < 0 {
                return 0;
            }
            let (col, slope, src) = if sel == 0 { (f.row(1)[xi], f.row(2)[xi], src1) } else { (f.row(3)[xi], f.row(4)[xi], src2) };
            let hc = h >> 1;
            let srow = (slope.wrapping_mul(y - hc) >> 8) + hc;
            if (0..h).contains(&srow) { at(src, col, srow) } else { 0 }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn solid(n: usize, c: u32) -> Vec<u32> {
        vec![c; n]
    }
    fn run(p: &Program, elapsed: u64, size: [u32; 2], a: &[u32], b: &[u32]) -> Vec<u32> {
        let f = p.frame(elapsed, 1000, size).unwrap();
        let mut out = vec![0; a.len()];
        apply(&f, a, b, &mut out).unwrap();
        out
    }

    #[test]
    fn turn_table_matches_the_shipped_generator_output() {
        let t = turn_table();
        // Rows from extrans turntrans_table.cpp (n = 1, 31, 62); the whole
        // generated table was compared with that file when this was written.
        assert_eq!(t[64], TurnParams { start: 0, len: 64, sx: 0, sy: 0, ex: 63 << 16, ey: 0, stepx: 65536, stepy: 0 });
        assert_eq!(
            t[31 * 64 + 10],
            TurnParams { start: 9, len: 2, sx: 0, sy: 1376256, ex: 1179648, ey: 0, stepx: 1179648, stepy: -1376256 }
        );
        assert_eq!(
            t[62 * 64 + 63],
            TurnParams { start: 0, len: 64, sx: 0, sy: 4128768, ex: 4128768, ey: 4128768, stepx: 65536, stepy: 0 }
        );
        assert!(t.iter().take(64).all(|p| *p == TurnParams::default()));
    }

    #[test]
    fn endpoints_show_the_old_then_the_new_image() {
        let size = [96, 70];
        let n = 96 * 70;
        let (a, b) = (solid(n, 0xff102030), solid(n, 0xffa0b0c0));
        for p in [
            Program::Wave { max_h: 50, max_omega: 0.2, bg1: 0, bg2: 0, wave_type: 0, blend: LayerBlend::Opaque },
            Program::Mosaic { max_size: 30 },
            Program::Turn { bg: 0 },
            Program::Ripple { center: [48, 35], width: 32, roundness: 1.0, speed: 6.0, max_drift: 24 },
            Program::ScanLine,
            Program::RgbFade { delay: [0, 40, 80, 0] },
        ] {
            assert!(run(&p, 0, size, &a, &b).iter().all(|v| *v == 0xff102030), "{p:?} start");
            assert!(run(&p, 1000, size, &a, &b).iter().all(|v| *v == 0xffa0b0c0), "{p:?} end");
        }
        let zoom = Program::RotateZoom {
            factor: 1.0,
            target_factor: 1.0,
            accel: 0.0,
            twist: 2.0,
            twist_accel: -2.0,
            center: [48, 35],
            fix_src1: true,
        };
        assert!(run(&zoom, 1000, size, &a, &b).iter().all(|v| *v == 0xffa0b0c0));
    }

    #[test]
    fn wave_shifts_rows_and_fills_the_edge_with_the_blended_colour() {
        let size = [64, 32];
        let a: Vec<u32> = (0..64 * 32).map(|i| 0xff000000 | (i % 64) as u32).collect();
        let p = Program::Wave { max_h: 8, max_omega: 0.2, bg1: 0xff00ff00, bg2: 0xff0000ff, wave_type: 0, blend: LayerBlend::Opaque };
        let f = p.frame(400, 1000, size).unwrap();
        let out = run(&p, 400, size, &a, &a);
        let d = f.row(8)[16];
        assert!(d.abs() > 0 && d.abs() <= 8, "{d}");
        let bg = blend_argb(0xff00ff00, 0xff0000ff, 102);
        let row = &out[8 * 64..9 * 64];
        if d > 0 {
            assert_eq!(row[0], bg);
            assert_eq!(row[d as usize] & 0xff, 0);
        } else {
            assert_eq!(row[63], bg);
            assert_eq!(row[0] & 0xff, (-d) as u32);
        }
    }

    #[test]
    fn mosaic_uses_block_centres_and_rotate_vanish_reveals_src1_background() {
        let size = [40, 40];
        let a: Vec<u32> = (0..1600).map(|i| 0xff000000 | i as u32).collect();
        let p = Program::Mosaic { max_size: 10 };
        let f = p.frame(500, 1000, size).unwrap();
        assert_eq!(f.header(4), 10);
        let out = run(&p, 500, size, &a, &a);
        assert_eq!(out[0], out[1]);
        assert!(out.iter().all(|v| v >> 24 == 0xff));
        let vanish = Program::RotateZoom {
            factor: 1.0,
            target_factor: 0.0,
            accel: 2.0,
            twist: 2.0,
            twist_accel: 2.0,
            center: [20, 20],
            fix_src1: false,
        };
        let b = solid(1600, 0xff0000ff);
        let out = run(&vanish, 999, size, &a, &b);
        // src2 is the fixed background; src1 shrinks to the centre.
        assert_eq!(out[0], 0xff0000ff);
    }

    #[test]
    fn rgbfade_and_spin_follow_the_extnagano_handlers() {
        let size = [16, 8];
        let (a, b) = (solid(128, 0xff000000), solid(128, 0xffffffff));
        let p = Program::RgbFade { delay: [255, 0, 0, 0] };
        let out = run(&p, 500, size, &a, &b);
        assert_eq!((out[0] >> 16) & 0xff, 0, "red has not started");
        assert!(out[0] & 0xff > 0x70);
        let spin = Program::Spin { type1: 0, type2: 1 };
        let f = spin.frame(500, 1000, size).unwrap();
        assert!(f.row(0).iter().all(|s| (-1..=1).contains(s)));
        let out = run(&spin, 1000, size, &a, &b);
        assert!(out.iter().all(|v| *v == 0xffffffff));
    }

    #[test]
    fn options_fail_like_the_native_providers() {
        let p = Program::Ripple { center: [100, 0], width: 32, roundness: 1.0, speed: 6.0, max_drift: 2 };
        assert!(p.frame(0, 10, [10, 10]).unwrap_err().to_string().contains("centerx"));
        let p = Program::Ripple { center: [1, 1], width: 20, roundness: 1.0, speed: 6.0, max_drift: 2 };
        assert!(p.frame(0, 10, [10, 10]).unwrap_err().to_string().contains("rwidth"));
    }
}
