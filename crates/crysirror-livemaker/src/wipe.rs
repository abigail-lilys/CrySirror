// SPDX-License-Identifier: MPL-2.0
//! Flip wipes (`TCustomWipe` family, factory 0x165450 of live102).
//!
//! Two native families map onto shared layer services:
//!
//! * `TWipeMask` subclasses (draw 0x165F74) copy the incoming pixel where a
//!   per-frame mask byte is set; the generators are soft thresholds
//!   `clamp(255·(T − d(x,y))/soft)` with `T = (soft + Dmax)·elapsed/time`
//!   over a static reveal distance `d`, or hard reveal orders. They become
//!   one static rule image for the shared rule crossfade, with
//!   `rule = d·255/Dmax` and `vague = soft·255/Dmax`, which reproduces the
//!   native threshold (low rule levels reveal first).
//! * The other wipes move or recolour whole scenes each frame; they become
//!   pieces: the frozen outgoing scene, the incoming scene or a solid colour
//!   with a rectangle, UV crop, opacity, transform or source distortion.
//!
//! Params: p1 → +36 and p2 → +40 through the setter 0x165F34 (p1 at least
//! 2, p2 at least 1); the pie wipes read p1 as a start angle in degrees.
use anyhow::{Result, bail, ensure};
use serde_json::{Value as Json, json};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// What a piece shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Src {
    Old,
    New,
    Color([u8; 3]),
    /// The outgoing scene captured once as an image (Crack), and both
    /// scenes captured and box-blurred once (BlurWhite/BlurBlack), as the
    /// native constructors do (`needs_capture`).
    OldImage,
    OldBlur,
    NewBlur,
}

/// One drawn piece of a wipe frame, in canvas pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub src: Src,
    pub rect: [f32; 4],
    /// Source UV rectangle of the scene (None: the whole scene).
    pub uv: Option<[f32; 4]>,
    pub opacity: u8,
    pub filter: Option<Json>,
    pub transform: Option<Json>,
    /// Layer blend (`"add"`/`"subtract"`), None for source-over.
    pub blend: Option<&'static str>,
    /// Alpha from one channel of this frame's mask (`frame_mask`).
    pub mask: Option<Channel>,
}
/// A channel of the per-frame mask image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Channel {
    Red,
    Green,
}
impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Red => "red",
            Channel::Green => "green",
        }
    }
}
impl Piece {
    /// The whole scene (or colour) over the canvas.
    pub fn full(src: Src, size: [u32; 2]) -> Self {
        Piece { src, rect: [0.0, 0.0, size[0] as f32, size[1] as f32], uv: None, opacity: 255, filter: None, transform: None, blend: None, mask: None }
    }
    fn masked(mut self, channel: Channel) -> Self {
        self.mask = Some(channel);
        self
    }
    fn blended(mut self, blend: &'static str) -> Self {
        self.blend = Some(blend);
        self
    }
    fn at(mut self, x: f32, y: f32) -> Self {
        self.rect[0] = x;
        self.rect[1] = y;
        self
    }
    pub fn alpha(mut self, a: u8) -> Self {
        self.opacity = a;
        self
    }
}

/// A static reveal order for the shared rule crossfade.
pub struct Rule {
    pub size: [u32; 2],
    /// One byte per pixel, row-major.
    pub levels: Vec<u8>,
    pub vague: u32,
}

/// Wipes drawn through a static rule (mask family).
pub fn is_mask(wipe: u8) -> bool {
    matches!(wipe, 2..=5 | 11 | 31 | 34..=38)
}

/// Wipes whose native mask changes shape every frame (`frame_mask`):
/// Grid/GridH/GridV, Spot, Shadow, ShadowWhite, ShadowBlack.
pub fn is_frame_mask(wipe: u8) -> bool {
    matches!(wipe, 8..=10 | 18..=21)
}

/// Wipes drawn from scene images captured when the wipe starts.
pub fn needs_capture(wipe: u8) -> bool {
    matches!(wipe, 25 | 26 | 29)
}

/// The BlurWhite/BlurBlack radius (0x16BAD4): min(w, h)/20, applied by
/// the bitmap `Blur` (0x69590/0x6911C, `BoxBlurClipped` with the repeated
/// far edge).
pub fn blur_radius(size: [u32; 2]) -> u16 {
    (size[0].min(size[1]) / 20).min(8192) as u16
}

/// Delphi's RTL generator (`Random`, 0x12CC4): seed·134775813 + 1, result
/// (seed·n) >> 32.
struct Rtl(u32);
impl Rtl {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(134_775_813).wrapping_add(1);
        ((u64::from(self.0) * u64::from(n)) >> 32) as u32
    }
}

/// Crack (0x16C9EC/0x16CC88/0x16C688): cells of N = max(p1, 16) px in a
/// random order (`Random(count)` pick-and-remove, then `Random(200) − 100`
/// as the cell's horizontal speed); cell k starts after k·D steps,
/// D = max(p2, 0). Of S = F + D·(count−1) steps (F the first step with
/// (5F² − 1500F)/1000 ≥ h), step v = S·elapsed/time. Over the incoming
/// scene, cells not yet started are drawn in place in order, then started
/// cells in reverse order at (x0 + dt·vx/100, y0 + (5dt² − 1500dt)/1000),
/// dt = v − start; a cell leaves once that y reaches h. The native mask
/// plane (+72) is all set unless the wipe's +12 flag is, which no Flip
/// path writes (inferred), so every cell is a plain copy.
fn crack(size: [u32; 2], e: u64, time: u64, p1: i32, p2: i32, seed: u32) -> Vec<Piece> {
    let [w, h] = size;
    let (wi, hi) = (i64::from(w), i64::from(h));
    let n = i64::from(p1.max(16));
    let d = i64::from(p2.max(0));
    let (cols, rows) = ((wi + n - 1) / n, (hi + n - 1) / n);
    let count = (cols * rows) as usize;
    let mut fall = 0i64;
    while (5 * fall * fall - 1500 * fall) / 1000 < hi {
        fall += 1;
    }
    let total = fall + d * (count as i64 - 1);
    let v = total * e as i64 / time.max(1) as i64;
    let mut rtl = Rtl(seed);
    let mut list: Vec<usize> = (0..count).collect();
    let mut cells = Vec::with_capacity(count);
    for k in 0..count {
        let index = list.remove(rtl.next(list.len() as u32) as usize);
        let vx = i64::from(rtl.next(200)) - 100;
        cells.push((k as i64 * d, index as i64, vx));
    }
    let piece = |&(start, index, vx): &(i64, i64, i64)| -> Option<Piece> {
        let (x0, y0) = ((index % cols) * n, (index / cols) * n);
        let (cw, ch) = (n.min(wi - x0), n.min(hi - y0));
        let (mut x, mut y) = (x0, y0);
        if v >= start {
            let dt = v - start;
            x += dt * vx / 100;
            y += (5 * dt * dt - 1500 * dt) / 1000;
            if y >= hi {
                return None;
            }
        }
        let uv = [x0 as f32 / w as f32, y0 as f32 / h as f32, (x0 + cw) as f32 / w as f32, (y0 + ch) as f32 / h as f32];
        Some(Piece { src: Src::OldImage, rect: [x as f32, y as f32, cw as f32, ch as f32], uv: Some(uv), opacity: 255, filter: None, transform: None, blend: None, mask: None })
    };
    let mut out = vec![Piece::full(Src::New, size)];
    out.extend(cells.iter().filter(|c| v < c.0).filter_map(piece));
    out.extend(cells.iter().rev().filter(|c| v >= c.0).filter_map(piece));
    out
}

/// Wipes that read the Flip source image (`frame_mask` gray levels).
pub fn reads_source(wipe: u8) -> bool {
    matches!(wipe, 19..=21)
}

/// Delphi `Round` (x87 FISTP, ties to even).
fn round(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// The gray source plane of Shadow/ShadowWhite/ShadowBlack (0x168CBC,
/// 0x169108): an 8-bit screen-sized bitmap filled with 255; a loaded source
/// image is inverted when reversed and tiled from the origin at 1:1
/// (BitBlt, 0x168C28/0x169074). `source` is (width, height, gray bytes).
/// Gray is the mean of the RGB channels (inferred: the native blit into its
/// 8-bit bitmap has not been traced to a palette).
pub fn source_gray(size: [u32; 2], source: Option<(u32, u32, &[u8])>, reverse: bool) -> Result<Vec<u8>> {
    let [w, h] = size;
    let Some((sw, sh, gray)) = source else { return Ok(vec![255; (w * h) as usize]) };
    ensure!(sw > 0 && sh > 0 && gray.len() == (sw * sh) as usize, "wipe source size");
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let row = &gray[((y % sh) * sw) as usize..][..sw as usize];
        for x in 0..w {
            let g = row[(x % sw) as usize];
            out.push(if reverse { 255 - g } else { g });
        }
    }
    Ok(out)
}

/// The per-frame mask of a `is_frame_mask` wipe as RGBA at `size`: red is
/// the incoming scene's alpha (the native mask byte or the old/new choice),
/// green the level the native adds to (Spot, ShadowWhite) or subtracts from
/// (ShadowBlack) the chosen pixel with saturation. `gray` is `source_gray`.
pub fn frame_mask(wipe: u8, size: [u32; 2], elapsed: u64, time: u64, p1: i32, p2: i32, reverse: bool, gray: Option<&[u8]>) -> Result<Vec<u8>> {
    ensure!(size[0] > 0 && size[1] > 0 && size[0] <= 8192 && size[1] <= 8192, "wipe size {size:?}");
    let [w, h] = size;
    let time = time.max(1) as i64;
    let e = (elapsed as i64).min(time);
    let mut out = vec![0u8; (w * h * 4) as usize];
    let mut put = |x: u32, y: u32, r: u8, g: u8| {
        let i = ((y * w + x) * 4) as usize;
        out[i] = r;
        out[i + 1] = g;
        out[i + 3] = 255;
    };
    match wipe {
        // Grid (0x166E04): cells of N = p1 px; cell k = column (GridH),
        // row (GridV) or Round(hypot) from the first cell (Grid), mirrored
        // when reversed. T = (soft + 4·K)·elapsed/time with K the last
        // column or row, or Round(hypot(cols−1, rows−1)) − 1 for Grid (the
        // native subtracts one after rounding). From 4k ≤ T a centred
        // square of min(N, N·(T−4k)/soft) px is filled with mask level
        // min(255, 255·(T−4k)/soft); the rest of the mask is 0.
        8..=10 => {
            let n = i64::from(p1.max(2));
            let soft = i64::from(p2.max(1));
            let (wi, hi) = (i64::from(w), i64::from(h));
            let (cols, rows) = ((wi + n - 1) / n, (hi + n - 1) / n);
            let top = match wipe {
                9 => cols - 1,
                10 => rows - 1,
                _ => round(((cols - 1) as f64).hypot((rows - 1) as f64)) - 1,
            };
            let t = (soft + 4 * top) * e / time;
            for i in 0..rows {
                for j in 0..cols {
                    let k = match wipe {
                        9 => if reverse { cols - 1 - j } else { j },
                        10 => if reverse { rows - 1 - i } else { i },
                        _ if reverse => round(((cols - 1 - j) as f64).hypot((rows - 1 - i) as f64)),
                        _ => round((j as f64).hypot(i as f64)),
                    };
                    if 4 * k > t {
                        continue;
                    }
                    let level = (255 * (t - 4 * k) / soft).min(255);
                    let side = (n * (t - 4 * k) / soft).min(n);
                    if level <= 0 || side <= 0 {
                        continue;
                    }
                    let x0 = j * n + (n - side) / 2;
                    let y0 = i * n + (n - side) / 2;
                    for y in y0.max(0)..(y0 + side).min(hi) {
                        for x in x0.max(0)..(x0 + side).min(wi) {
                            put(x as u32, y as u32, level as u8, 0);
                        }
                    }
                }
            }
        }
        // Spot (0x1683B8/0x168578): d = Round(hypot(|x−cx|, |y−cy|)) about
        // (w/2, h/2), R − d when reversed, R = Round(hypot(w/2, h/2)).
        // v = (R + 512)·elapsed/time; the incoming pixel from v ≥ d + 256;
        // while d ≤ v < d + 512 the chosen pixel gets v − d added, then
        // 255 − (v − d − 256) (a white front).
        18 => {
            let (cx, cy) = (i64::from(w / 2), i64::from(h / 2));
            let r = round((cx as f64).hypot(cy as f64));
            let v = (r + 512) * e / time;
            for y in 0..h {
                for x in 0..w {
                    let d = round(((i64::from(x) - cx).abs() as f64).hypot((i64::from(y) - cy).abs() as f64));
                    let d = if reverse { r - d } else { d };
                    let incoming = v >= d + 256;
                    let glow = if d <= v && v < d + 512 { if incoming { 255 - (v - d - 256) } else { v - d } } else { 0 };
                    put(x, y, if incoming { 255 } else { 0 }, glow as u8);
                }
            }
        }
        // Shadow (0x168CBC/0x168F6C): mask = table[512·elapsed/time + gray]
        // with table 0 below 256, i − 256 to 511, then 255.
        19 => {
            let Some(gray) = gray else { bail!("Flip wipe Shadow needs its gray plane") };
            ensure!(gray.len() == (w * h) as usize, "Shadow gray plane size");
            let s = 512 * e / time;
            for (p, g) in gray.iter().enumerate() {
                let u = s + i64::from(*g);
                put(p as u32 % w, p as u32 / w, (u - 256).clamp(0, 255) as u8, 0);
            }
        }
        // ShadowWhite/ShadowBlack (0x169108/0x1693C0/0x169AC0):
        // g = table[768·elapsed/time + gray], table 0 below 256, i − 256 to
        // 767, then 511. g < 256: the outgoing pixel ± g; otherwise the
        // incoming pixel ± (511 − g).
        20 | 21 => {
            let Some(gray) = gray else { bail!("Flip wipe ShadowWhite/Black needs its gray plane") };
            ensure!(gray.len() == (w * h) as usize, "Shadow gray plane size");
            let s = 768 * e / time;
            for (p, g) in gray.iter().enumerate() {
                let u = (s + i64::from(*g)).min(1023);
                let level = (u - 256).clamp(0, 511);
                let (r, g) = if level >= 256 { (255, 511 - level) } else { (0, level) };
                put(p as u32 % w, p as u32 / w, r, g as u8);
            }
        }
        other => bail!("Flip wipe {other} has no per-frame mask"),
    }
    Ok(out)
}

fn quantize(d: &[f64], dmax: f64, size: [u32; 2], soft: f64) -> Rule {
    let dmax = dmax.max(1.0);
    let levels = d.iter().map(|v| ((v / dmax).clamp(0.0, 1.0) * 255.0).round() as u8).collect();
    let vague = ((soft * 255.0 / dmax).round() as u32).clamp(1, 4096);
    Rule { size, levels, vague }
}

fn field(size: [u32; 2], f: impl Fn(u32, u32) -> f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(size[0] as usize * size[1] as usize);
    for y in 0..size[1] {
        for x in 0..size[0] {
            out.push(f(x, y));
        }
    }
    out
}

/// The BlockRandom cell order (0x16DFD0): cells listed row by row, then
/// repeatedly `Random(count)` (Delphi RTL: `seed = seed·134775813 + 1`,
/// result `(seed·n) >> 32`, 0x12CC4) picks and removes the next one. The
/// runtime seeds the RTL generator once with the time of day in ms
/// (`Randomize`, 0x12A28), so the order differs per session; callers pass
/// that seed.
fn random_cells(n: usize, mut seed: u32) -> Vec<usize> {
    let mut list: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n);
    while !list.is_empty() {
        seed = seed.wrapping_mul(134_775_813).wrapping_add(1);
        let k = ((u64::from(seed) * list.len() as u64) >> 32) as usize;
        out.push(list.remove(k));
    }
    out
}

/// The Dither reveal order: the drawing class at 0xD4E18 (seed 12341)
/// takes, without replacement, element `s mod len` of the list 0..4096 with
/// `s = seed + 5·s` (32-bit) per draw (0xD4E94/0xD4ECC); a drawn value v is
/// tile pixel (v & 63, v >> 6).
fn dither_order() -> Vec<usize> {
    let mut list: Vec<usize> = (0..4096).collect();
    let mut state = 0u32;
    let mut out = Vec::with_capacity(4096);
    while !list.is_empty() {
        state = 12341u32.wrapping_add(state.wrapping_mul(5));
        out.push(list.remove(state as usize % list.len()));
    }
    out
}

/// Spiral of BlockCoil cells (0x16DCE8): from the top-left cell clockwise,
/// shrinking the remaining rectangle after each side.
fn coil(cols: i64, rows: i64) -> Vec<(i64, i64)> {
    let (mut l, mut t, mut r, mut b) = (0, 0, cols, rows);
    let mut out = Vec::with_capacity((cols * rows) as usize);
    while l < r && t < b {
        for x in l..r {
            out.push((x, t));
        }
        t += 1;
        for y in t..b {
            out.push((r - 1, y));
        }
        r -= 1;
        if t < b {
            for x in (l..r).rev() {
                out.push((x, b - 1));
            }
            b -= 1;
        }
        if l < r {
            for y in (t..b).rev() {
                out.push((l, y));
            }
            l += 1;
        }
    }
    out
}

/// The angle of a pixel around the canvas centre (y down).
fn angle(size: [u32; 2], x: u32, y: u32) -> f64 {
    let (cx, cy) = (f64::from(size[0] / 2), f64::from(size[1] / 2));
    (f64::from(y) + 0.5 - cy).atan2(f64::from(x) + 0.5 - cx)
}
fn wrap(a: f64) -> f64 {
    let a = a.rem_euclid(TAU);
    if a > PI { a - TAU } else { a }
}

/// The static rule of a mask wipe.
pub fn rule(wipe: u8, size: [u32; 2], p1: i32, p2: i32, reverse: bool, seed: u32) -> Result<Rule> {
    ensure!(size[0] > 0 && size[1] > 0 && size[0] <= 8192 && size[1] <= 8192, "wipe size {size:?}");
    let [w, h] = size;
    let n2 = p1.max(2) as u32;
    let soft = f64::from(p2.max(1));
    Ok(match wipe {
        // BlindH/V (0x166608/0x166740): d = 2·(x mod N), soft-edged.
        2 | 3 => {
            let d = field(size, |x, y| {
                let k = if wipe == 2 { x } else { y } % n2;
                2.0 * f64::from(if reverse { n2 - 1 - k } else { k })
            });
            quantize(&d, 2.0 * f64::from(n2 - 1), size, soft)
        }
        // CurtainH/V (0x1668B4/0x1669F4): d = 16·(k mod N + k / N).
        4 | 5 => {
            let n = p1.max(1) as u32;
            let len = if wipe == 4 { w } else { h };
            let d = field(size, |x, y| {
                let k = if wipe == 4 { x } else { y };
                let k = if reverse { len - 1 - k } else { k };
                16.0 * f64::from(k % n + k / n)
            });
            quantize(&d, 16.0 * f64::from(n - 1 + len.div_ceil(n) - 1), size, soft)
        }
        // Dither (0x1670E8/0x16719C): a 64×64 tile whose 4096 positions
        // switch on in the order of `dither_order` (hard edge).
        11 => {
            let mut rank = vec![0usize; 4096];
            for (i, p) in dither_order().into_iter().enumerate() {
                rank[p] = i;
            }
            let d = field(size, |x, y| rank[((y % 64) * 64 + x % 64) as usize] as f64);
            quantize(&d, 4095.0, size, 1.0)
        }
        // Clockhand (0x16CFAC/0x16D018): a hand from p1° (0 = up) sweeps
        // one turn, clockwise (counter-clockwise when reversed).
        31 => {
            let a0 = f64::from(p1).to_radians() - FRAC_PI_2;
            let d = field(size, |x, y| {
                let a = angle(size, x, y);
                if reverse { (a0 - a).rem_euclid(TAU) } else { (a - a0).rem_euclid(TAU) }
            });
            quantize(&d, TAU, size, 0.0)
        }
        // Fan (0x16D35C/0x16D3BC): a pie of ±π·t around p1°.
        34 => {
            let a0 = f64::from(p1).to_radians() - FRAC_PI_2;
            let d = field(size, |x, y| wrap(angle(size, x, y) - a0).abs());
            quantize(&d, PI, size, 0.0)
        }
        // WFan (0x16D670/0x16D6D0): two opposite pies of ±π/2·t.
        35 => {
            let a0 = f64::from(p1).to_radians() - FRAC_PI_2;
            let d = field(size, |x, y| {
                let a = angle(size, x, y);
                wrap(a - a0).abs().min(wrap(a - a0 - PI).abs())
            });
            quantize(&d, FRAC_PI_2, size, 0.0)
        }
        // Circle (0x16DB28): radius hypot(w/2, h/2)·t from the centre;
        // reversed, the outgoing scene shrinks in a circle.
        36 => {
            let r = (f64::from(w / 2)).hypot(f64::from(h / 2));
            let d = field(size, |x, y| {
                let v = (f64::from(x) - f64::from(w / 2)).hypot(f64::from(y) - f64::from(h / 2));
                if reverse { r - v } else { v }
            });
            quantize(&d, r, size, 0.0)
        }
        // BlockCoil/BlockRandom (0x16DCE8/0x16DFD0): cells of
        // min(w, h, max(10, p1)) px revealed in spiral or shuffled order.
        37 | 38 => {
            let cell = p1.max(10).min(w as i32).min(h as i32).max(1) as u32;
            let (cols, rows) = (w.div_ceil(cell), h.div_ceil(cell));
            let count = (cols * rows) as usize;
            let mut rank = vec![0usize; count];
            if wipe == 37 {
                for (i, (x, y)) in coil(i64::from(cols), i64::from(rows)).into_iter().enumerate() {
                    let k = i64::from(cols) * y + x;
                    rank[k as usize] = if reverse { count - 1 - i } else { i };
                }
            } else {
                for (i, k) in random_cells(count, seed).into_iter().enumerate() {
                    rank[k] = i;
                }
            }
            let d = field(size, |x, y| rank[((y / cell) * cols + x / cell) as usize] as f64);
            quantize(&d, count.saturating_sub(1).max(1) as f64, size, 0.0)
        }
        other => bail!("Flip wipe {other} is not a mask wipe"),
    })
}

fn smear(src: Src, size: [u32; 2], pos: u32, width: u32, vertical: bool, reverse: bool) -> Vec<Piece> {
    // Sudare/Rubber (0x167B2C/0x167EDC): source strip [pos−width+1, pos]
    // stretched over [0, pos], the rest drawn in place; mirrored when
    // reversed.
    let len = if vertical { size[1] } else { size[0] } as f32;
    let other = if vertical { size[0] } else { size[1] } as f32;
    let p = pos as f32;
    let wdt = width.max(1) as f32;
    let (s0, s1) = ((p + 1.0 - wdt).max(0.0), p + 1.0);
    let (stretch, rest_from) = ([0.0, p + 1.0], p + 1.0);
    let mut out = Vec::new();
    let mut piece = |a: f32, b: f32, u0: f32, u1: f32| {
        if b <= a || u1 <= u0 {
            return;
        }
        let (a, b, u0, u1) = if reverse { (len - b, len - a, len - u1, len - u0) } else { (a, b, u0, u1) };
        let (rect, uv) = if vertical {
            ([0.0, a, other, b - a], [0.0, u0 / len, 1.0, u1 / len])
        } else {
            ([a, 0.0, b - a, other], [u0 / len, 0.0, u1 / len, 1.0])
        };
        out.push(Piece { src, rect, uv: Some(uv), opacity: 255, filter: None, transform: None, blend: None, mask: None });
    };
    piece(stretch[0], stretch[1], s0, s1);
    piece(rest_from, len, rest_from, len);
    out
}

/// A layer program filter with its std140 block of vec4 parameters.
fn program(glsl: &str, params: &[f32]) -> Json {
    json!({"program":{"glsl":glsl,"params":params.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),"nearest":true}})
}

/// Ripple (0x16AB4C) over the incoming scene. Params: w, h, v, n | p1.
/// The native computes one quadrant (x < w/2, y < h/2) and mirrors it: per
/// pixel r = Round(hypot), θ = ArcTan2(y−cy, x−cx), cos/sin as
/// Round(·65536); k = r + (n−1) − v. k > n−1: the outgoing pixel; k < 0:
/// the incoming one; otherwise the incoming pixel at radius
/// r + p1·(k mod (n/4))/(n/4) along θ (in place when that leaves the
/// screen). n = 2·min(w/2, h/2)/3; v = (n + Round(hypot(w/2, h/2)))·t.
/// `rnd` is Delphi `Round` (ties to even); `mulshr` is trunc(r·c/65536)
/// split into 8-bit halves of c so that every f32 step stays exact.
const RIPPLE: &str = concat!("varying vec2 vTextureCoord; uniform sampler2D uSampler; uniform vec4 uA; uniform vec4 uB;", "
float rnd(float v) { float f = floor(v); float d = v - f; if (d > 0.5) { return f + 1.0; } if (d < 0.5) { return f; } if (mod(f, 2.0) == 0.0) { return f; } return f + 1.0; }
float tdiv(float a, float b) { float q = a / b; if (q < 0.0) { return ceil(q); } return floor(q); }
float mulshr(float r, float c) {
    float sg = sign(r) * sign(c); float ar = abs(r); float ac = abs(c);
    float ch = floor(ac / 256.0); float cl = ac - ch * 256.0;
    float a = ar * ch; float a1 = floor(a / 256.0); float ra = a - a1 * 256.0;
    return sg * (a1 + floor((ra * 256.0 + ar * cl) / 65536.0));
}
void main() {
    float w = uA.x; float h = uA.y; float v = uA.z; float n = uA.w;
    float px = floor(vTextureCoord.x * w); float py = floor(vTextureCoord.y * h);
    float cx = floor(w / 2.0); float cy = floor(h / 2.0);
    float fx = 0.0; float fy = 0.0; float x = px; float y = py;
    if (px >= w - cx) { fx = 1.0; x = w - 1.0 - px; }
    if (py >= h - cy) { fy = 1.0; y = h - 1.0 - py; }
    float dx = x - cx; float dy = y - cy;
    float r = rnd(sqrt(dx * dx + dy * dy));
    float k = r + (n - 1.0) - v;
    if (k > n - 1.0) { gl_FragColor = vec4(0.0); return; }
    vec2 here = vec2((px + 0.5) / w, (py + 0.5) / h);
    if (k < 0.0) { gl_FragColor = texture2D(uSampler, here); return; }
    float q = floor(n / 4.0);
    float rr = r;
    if (q > 0.0) { rr = r + tdiv(uB.x * mod(k, q), q); }
    float th = atan(dy, dx);
    float tx = cx + mulshr(rr, rnd(cos(th) * 65536.0));
    float ty = cy + mulshr(rr, rnd(sin(th) * 65536.0));
    if (tx < 0.0 || tx >= w || ty < 0.0 || ty >= h) { gl_FragColor = texture2D(uSampler, here); return; }
    if (fx > 0.5) { tx = w - 1.0 - tx; }
    if (fy > 0.5) { ty = h - 1.0 - ty; }
    gl_FragColor = texture2D(uSampler, vec2((tx + 0.5) / w, (ty + 0.5) / h));
}");

/// TwistH/TwistV (0x16C008/0x16C424) over one scene. Params: w, h, phase,
/// which (0 outgoing, 1 incoming) | vertical, reverse. Line i (row, or
/// column when vertical; counted from the far side when reversed) has
/// φ = i/lines·(−π/2) + phase: φ < 0 keeps the outgoing line, φ ≥ π shows
/// the incoming one, otherwise c = Round(cos φ·span) gives the outgoing
/// (c > 0) or incoming (c < 0) line stretched to |c| px, centred at
/// (span − |c|)/2, over black. The stretch samples the nearest source
/// pixel (inferred: the stretch-draw method has not been traced); TwistV
/// leaves one line undrawn when span − |c| is odd, drawn here as black.
const TWIST: &str = concat!("varying vec2 vTextureCoord; uniform sampler2D uSampler; uniform vec4 uA; uniform vec4 uB;", "
float rnd(float v) { float f = floor(v); float d = v - f; if (d > 0.5) { return f + 1.0; } if (d < 0.5) { return f; } if (mod(f, 2.0) == 0.0) { return f; } return f + 1.0; }
void main() {
    float w = uA.x; float h = uA.y; float which = uA.w;
    float px = floor(vTextureCoord.x * w); float py = floor(vTextureCoord.y * h);
    float lines = h; float line = py; float span = w; float pos = px;
    if (uB.x > 0.5) { lines = w; line = px; span = h; pos = py; }
    float i = line;
    if (uB.y > 0.5) { i = lines - 1.0 - line; }
    float phi = i / lines * -1.5707963267948966 + uA.z;
    vec2 here = vec2((px + 0.5) / w, (py + 0.5) / h);
    if (phi < 0.0) { if (which < 0.5) { gl_FragColor = texture2D(uSampler, here); } else { gl_FragColor = vec4(0.0); } return; }
    if (phi >= 3.141592653589793) { if (which > 0.5) { gl_FragColor = texture2D(uSampler, here); } else { gl_FragColor = vec4(0.0); } return; }
    float c = rnd(cos(phi) * span);
    if ((which < 0.5 && c <= 0.0) || (which > 0.5 && c >= 0.0)) { gl_FragColor = vec4(0.0); return; }
    float a = abs(c); float o = floor((span - a) / 2.0);
    if (pos < o || pos >= o + a) { gl_FragColor = vec4(0.0); return; }
    float src = floor((pos - o) * span / a);
    if (uB.x > 0.5) { gl_FragColor = texture2D(uSampler, vec2(here.x, (src + 0.5) / h)); } else { gl_FragColor = texture2D(uSampler, vec2((src + 0.5) / w, here.y)); }
}");

/// The pieces of a moving or recolouring wipe at `elapsed` of `time` ms,
/// drawn in order.
/// `seed` is the RTL generator state when the wipe started (Crack).
pub fn pieces(wipe: u8, size: [u32; 2], elapsed: u64, time: u64, p1: i32, p2: i32, reverse: bool, seed: u32) -> Result<Vec<Piece>> {
    let time = time.max(1);
    let e = elapsed.min(time);
    let [w, h] = size;
    let (wf, hf) = (w as f32, h as f32);
    let old = || Piece::full(Src::Old, size);
    let new = || Piece::full(Src::New, size);
    Ok(match wipe {
        0 => vec![new()],
        // Fade (0x165D88): the incoming scene at alpha t, offset by
        // (p1, p2)·(1 − t).
        1 => {
            let k = (time - 1).saturating_sub(e) as f64 / time as f64;
            let (dx, dy) = ((f64::from(p1) * k).round() as f32, (f64::from(p2) * k).round() as f32);
            vec![old(), new().at(dx, dy).alpha(((e << 8) / time).min(255) as u8)]
        }
        // ScrollH/V (0x166B94/0x166CCC): the incoming scene pushes the
        // outgoing one out; reversed from the other side.
        6 | 7 => {
            let len = if wipe == 6 { w } else { h } as u64;
            let v = (e * len / time) as f32;
            let (o, n) = if reverse { (v, v - len as f32) } else { (-v, len as f32 - v) };
            if wipe == 6 { vec![old().at(o, 0.0), new().at(n, 0.0)] } else { vec![old().at(0.0, o), new().at(0.0, n)] }
        }
        // White/Black (0x1672C0/0x1673C4): v = 511·elapsed/time; below 256
        // the outgoing scene with v added to (White, bitmap +0x78) or
        // subtracted from (Black, +0x7C) every channel, saturating; from
        // 256 the incoming scene with 511 − v. Flash (0x1674C8): the
        // incoming scene with 255 − 255·elapsed/time added.
        12..=14 => {
            let sign = if wipe == 13 { -1.0 } else { 1.0 };
            let (mut piece, level) = if wipe == 14 {
                (new(), 255 - (255 * e / time) as i64)
            } else {
                let v = (511 * e / time) as i64;
                if v < 256 { (old(), v) } else { (new(), 511 - v) }
            };
            let k = sign * level.clamp(0, 255) as f32 / 255.0;
            if k != 0.0 {
                piece.filter = Some(json!({"add":[k, k, k]}));
            }
            vec![piece]
        }
        // Mosaic (0x167628): 1023 steps; cells grow over the outgoing scene,
        // the incoming one blends in from 256, then its cells shrink.
        15 => {
            let p = (1023 * e / time) as i64;
            let v = if p < 512 { 255 - (15 * (p / 2) / 16 - 8) } else { 15 * ((p - 512) / 2) / 16 + 24 };
            let cells = |len: u32| (((v * i64::from(len >> 2)) >> 8).max(1)) as f32;
            let (cw, ch) = (cells(w), cells(h));
            let filter = json!({"distortion":{"kind":"mosaic","cut":1.0 / cw,"aspect":cw / ch}});
            let alpha = match p {
                ..256 => 0,
                256..512 => (p - 256) / 4,
                512..768 => (p - 256) / 2,
                _ => 255,
            }
            .clamp(0, 255) as u8;
            let mut o = old();
            o.filter = Some(filter.clone());
            let mut n = new().alpha(alpha);
            n.filter = Some(filter);
            vec![o, n]
        }
        // SudareH/V (0x167B2C/0x167D0C) and RubberH/V (0x167EDC/0x16814C):
        // a line sweeps out over the outgoing scene and back over the
        // incoming one; Sudare smears one line, Rubber stretches a strip
        // whose width follows |elapsed − time/2|.
        16 | 17 | 32 | 33 => {
            let vertical = matches!(wipe, 17 | 33);
            let len = if vertical { h } else { w };
            let mut v = (e * (2 * u64::from(len) - 1) / time) as u32;
            let src = if len > v {
                Src::Old
            } else {
                v = 2 * len - 1 - v;
                Src::New
            };
            let width = if matches!(wipe, 32 | 33) {
                let half = time as f64 / 2.0;
                ((e as f64 - half).abs() * (f64::from(v) / 2.0) / half).round().max(1.0) as u32
            } else {
                1
            };
            smear(src, size, v, width, vertical, reverse)
        }
        // Per-frame masks (`frame_mask`): the incoming scene through red,
        // then the additive (Spot, ShadowWhite) or subtractive (ShadowBlack)
        // level through green.
        8..=10 | 19 => vec![old(), new().masked(Channel::Red)],
        18 | 20 | 21 => {
            let (c, blend) = if wipe == 21 { ([255; 3], "subtract") } else { ([255; 3], "add") };
            vec![old(), new().masked(Channel::Red), Piece::full(Src::Color(c), size).masked(Channel::Green).blended(blend)]
        }
        // Small (0x16A288): over the incoming scene, the outgoing one at
        // scale and alpha s = (time−1−elapsed)/time about the centre, turned
        // by t·p1·2π/256 (−p1 reversed). Big (0x16A57C): the incoming scene
        // over the outgoing one at scale and alpha elapsed/time, turned by
        // ((time−1−elapsed)/time)·p1·2π/256.
        22 | 23 => {
            let k = if wipe == 22 { (time - 1).saturating_sub(e) as f64 / time as f64 } else { e as f64 / time as f64 };
            let turn = if wipe == 22 { e as f64 / time as f64 } else { (time - 1).saturating_sub(e) as f64 / time as f64 };
            let p = if reverse { -f64::from(p1) } else { f64::from(p1) };
            let angle = turn * p / 256.0 * 2.0 * PI;
            let mut top = if wipe == 22 { old() } else { new() };
            top.opacity = (k * 255.0).round().clamp(0.0, 255.0) as u8;
            top.transform = Some(json!({"pivot_x":wf / 2.0,"pivot_y":hf / 2.0,"scale_x":k,"scale_y":k,"rotate":angle}));
            vec![if wipe == 22 { new() } else { old() }, top]
        }
        // Zoomin (0x16CD7C): u = 2·elapsed/time. First half: the outgoing
        // scene cropped to (1−u) of the screen, the crop centre moving from
        // the screen centre toward (p1, p2) by u, stretched to the screen;
        // second half: the incoming scene, size (u−1), centre factor 2−u.
        30 => {
            let u = 2.0 * e as f64 / time as f64;
            let (src, size_k, toward) = if u > 1.0 { (Src::New, u - 1.0, 2.0 - u) } else { (Src::Old, 1.0 - u, u) };
            let cw = ((f64::from(w) * size_k).round() as i64).max(1);
            let ch = ((f64::from(h) * size_k).round() as i64).max(1);
            let cx = i64::from(w / 2) + ((f64::from(p1) - f64::from(w) / 2.0) * toward).round() as i64 - cw / 2;
            let cy = i64::from(h / 2) + ((f64::from(p2) - f64::from(h) / 2.0) * toward).round() as i64 - ch / 2;
            let cx = cx.clamp(0, (i64::from(w) - cw).max(0));
            let cy = cy.clamp(0, (i64::from(h) - ch).max(0));
            let uv = [cx as f32 / wf, cy as f32 / hf, (cx + cw) as f32 / wf, (cy + ch) as f32 / hf];
            vec![Piece { src, rect: [0.0, 0.0, wf, hf], uv: Some(uv), opacity: 255, filter: None, transform: None, blend: None, mask: None }]
        }
        // Ripple (0x16A7E8/0x16AB4C): the incoming scene inside a ring
        // front, the outgoing one beyond it (`RIPPLE`).
        24 => {
            let (cx, cy) = (i64::from(w / 2), i64::from(h / 2));
            let n = 2 * cx.min(cy) / 3;
            let top = n + round((cx as f64).hypot(cy as f64));
            let v = top * e as i64 / time as i64;
            let mut n_ = new();
            n_.filter = Some(program(RIPPLE, &[w as f32, h as f32, v as f32, n as f32, p1 as f32, 0.0, 0.0, 0.0]));
            vec![old(), n_]
        }
        // BlurWhite/BlurBlack (0x16BDD8), v = 639·elapsed/time: below 256
        // the blurred outgoing scene over the outgoing one at alpha v; to
        // 319 the blurred outgoing scene plus (White) or minus (Black)
        // 4·(v − 256); to 383 the blurred incoming scene ± 4·(383 − v);
        // then the blurred incoming scene at alpha 639 − v over the
        // incoming one. The blend weight of the alpha draw (0x98) is taken
        // as alpha/255 (inferred).
        25 | 26 => {
            let v = 639 * e as i64 / time as i64;
            let blend = if wipe == 25 { "add" } else { "subtract" };
            match v {
                ..256 => vec![old(), Piece::full(Src::OldBlur, size).alpha(v.max(0) as u8)],
                256..320 => vec![Piece::full(Src::OldBlur, size), Piece::full(Src::Color([(4 * (v - 256)) as u8; 3]), size).blended(blend)],
                320..384 => vec![Piece::full(Src::NewBlur, size), Piece::full(Src::Color([(4 * (383 - v)) as u8; 3]), size).blended(blend)],
                _ => vec![new(), Piece::full(Src::NewBlur, size).alpha((639 - v).clamp(0, 255) as u8)],
            }
        }
        // TwistH/V (0x16C008/0x16C424): each row (column) turns about the
        // screen's centre line with phase φ = (3π/2)·elapsed/time −
        // (π/2)·line/lines, lines counted from the far side when reversed
        // (`TWIST`), over black.
        27 | 28 => {
            let phase = e as f64 * (3.0 * PI / 2.0) / time as f64;
            let p = |which: f32| program(TWIST, &[w as f32, h as f32, phase as f32, which, f32::from(u8::from(wipe == 28)), f32::from(u8::from(reverse)), 0.0, 0.0]);
            let mut o = old();
            o.filter = Some(p(0.0));
            let mut n = new();
            n.filter = Some(p(1.0));
            vec![Piece::full(Src::Color([0; 3]), size), o, n]
        }
        29 => crack(size, e, time, p1, p2, seed),
        other if is_mask(other) => bail!("Flip wipe {other} is a mask wipe"),
        other => bail!("Flip wipe {other} is not defined (0..=38)"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blind_rule_matches_native_soft_threshold() -> Result<()> {
        // N = 4, soft = 2: d = 0, 2, 4, 6; Dmax = 6.
        let r = rule(2, [8, 1], 4, 2, false, 0)?;
        assert_eq!(r.levels, vec![0, 85, 170, 255, 0, 85, 170, 255]);
        assert_eq!(r.vague, 85);
        // Native mask at T = (2 + 6)·t; at t = 1/2, d = 2 → 255·(4−2)/2.
        // Rule: phase = t·(255+85) = 170; weight = (170 − 85)/85 = 1.
        let phase = 0.5 * (255.0 + 85.0);
        assert_eq!(((phase - 85.0) / 85.0_f64).clamp(0.0, 1.0), 1.0);
        let rev = rule(2, [4, 1], 4, 2, true, 0)?;
        assert_eq!(rev.levels, vec![255, 170, 85, 0]);
        Ok(())
    }

    #[test]
    fn pie_and_block_orders() -> Result<()> {
        let c = rule(36, [100, 100], 0, 0, false, 0)?;
        assert!(c.levels[50 * 100 + 50] < c.levels[0]);
        let coil = coil(3, 3);
        assert_eq!(coil, vec![(0, 0), (1, 0), (2, 0), (2, 1), (2, 2), (1, 2), (0, 2), (0, 1), (1, 1)]);
        let hand = rule(31, [100, 100], 0, 0, false, 0)?;
        // Straight up is first, straight down after half a turn.
        assert!(hand.levels[10 * 100 + 50] < 10);
        assert!((120..136).contains(&hand.levels[90 * 100 + 50]));
        assert!(rule(19, [2, 2], 0, 0, false, 0).is_err());
        Ok(())
    }

    #[test]
    fn frame_masks_follow_native_draws() -> Result<()> {
        let red = |m: &[u8], w: u32, x: u32, y: u32| m[((y * w + x) * 4) as usize];
        let green = |m: &[u8], w: u32, x: u32, y: u32| m[((y * w + x) * 4 + 1) as usize];
        // GridH, N = 4, soft = 1: T = (1 + 4·1)·50/100 = 2; cell 0 is a
        // full 255 square, cell 1 (4·1 > 2) still empty.
        let g = frame_mask(9, [8, 4], 50, 100, 4, 1, false, None)?;
        assert!((0..4).all(|x| red(&g, 8, x, 0) == 255 && red(&g, 8, x, 3) == 255));
        assert!((4..8).all(|x| red(&g, 8, x, 2) == 0));
        // Soft 8, T = (8 + 4)·25/100 = 3: cell 0 has a centred square of
        // 4·3/8 = 1 px at level 255·3/8 = 95.
        let g = frame_mask(9, [8, 4], 25, 100, 4, 8, false, None)?;
        assert_eq!((red(&g, 8, 1, 1), red(&g, 8, 0, 0), red(&g, 8, 2, 2)), (95, 0, 0));
        // ShadowWhite without a source: gray 255, u = 768·e/time + 255.
        let plane = source_gray([2, 1], None, false)?;
        let m = |e| frame_mask(20, [2, 1], e, 768, 0, 0, false, Some(&plane));
        assert_eq!((red(&m(0)?, 2, 0, 0), green(&m(0)?, 2, 0, 0)), (0, 0));
        assert_eq!((red(&m(256)?, 2, 0, 0), green(&m(256)?, 2, 0, 0)), (0, 255));
        assert_eq!((red(&m(257)?, 2, 0, 0), green(&m(257)?, 2, 0, 0)), (255, 255));
        assert_eq!((red(&m(768)?, 2, 0, 0), green(&m(768)?, 2, 0, 0)), (255, 0));
        // Shadow tiles its source at 1:1 and inverts it when reversed.
        let tiled = source_gray([3, 1], Some((2, 1, &[10, 20])), true)?;
        assert_eq!(tiled, vec![245, 235, 245]);
        let s = frame_mask(19, [3, 1], 50, 100, 0, 0, false, Some(&tiled))?;
        assert_eq!(red(&s, 3, 0, 0), 245);
        // Spot, R = Round(hypot(5, 5)) = 7: v = 519·30/100 = 155 at the
        // centre (d = 0) is the white front before the switch at 256.
        let sp = frame_mask(18, [10, 10], 30, 100, 0, 0, false, None)?;
        assert_eq!((red(&sp, 10, 5, 5), green(&sp, 10, 5, 5)), (0, 155));
        let sp = frame_mask(18, [10, 10], 60, 100, 0, 0, false, None)?;
        assert_eq!((red(&sp, 10, 5, 5), green(&sp, 10, 5, 5)), (255, 200)); // v = 311: 255 − (311 − 256)
        Ok(())
    }

    #[test]
    fn moving_wipes_follow_native_clocks() -> Result<()> {
        let s = pieces(6, [100, 50], 25, 100, 0, 0, false, 0)?;
        assert_eq!(s[0].rect[0], -25.0);
        assert_eq!(s[1].rect[0], 75.0);
        // White at half time: v = 255, the outgoing scene fully whitened.
        let w = pieces(12, [10, 10], 50, 100, 0, 0, false, 0)?;
        assert_eq!(w[0].src, Src::Old);
        assert_eq!(w[0].filter, Some(json!({"add":[1.0, 1.0, 1.0]})));
        let b = pieces(13, [10, 10], 100, 100, 0, 0, false, 0)?;
        assert_eq!((b[0].src, b[0].filter.is_none()), (Src::New, true));
        let f = pieces(1, [10, 10], 0, 100, 20, 0, false, 0)?;
        assert_eq!(f[1].rect[0], 20.0);
        let sud = pieces(16, [10, 4], 0, 100, 0, 0, false, 0)?;
        assert_eq!(sud[0].rect, [0.0, 0.0, 1.0, 4.0]);
        assert!(pieces(40, [10, 10], 0, 100, 0, 0, false, 0).is_err());
        Ok(())
    }

    #[test]
    fn crack_and_blur_schedules() -> Result<()> {
        // h = 32: F is the first step with (5F² − 1500F)/1000 ≥ 32, 320.
        let mut f = 0i64;
        while (5 * f * f - 1500 * f) / 1000 < 32 {
            f += 1;
        }
        assert_eq!(f, 320);
        // At the start every cell is in place over the incoming scene.
        let c = pieces(29, [64, 32], 0, 100, 16, 0, false, 7)?;
        assert_eq!(c.len(), 1 + 8);
        assert!(c[1..].iter().all(|p| p.src == Src::OldImage && p.rect[0] % 16.0 == 0.0 && p.rect[1] % 16.0 == 0.0));
        // Half way (dt = 160): every cell has risen by (5·160² − 1500·160)/1000.
        let c = pieces(29, [64, 32], 50, 100, 16, 0, false, 7)?;
        let rise = (5 * 160 * 160 - 1500 * 160) / 1000;
        assert!(c[1..].iter().all(|p| p.rect[1] == (p.uv.unwrap()[1] * 32.0) + rise as f32));
        // Blur phases: v = 639·e/time.
        let b = pieces(25, [10, 10], 300, 639, 0, 0, false, 0)?;
        assert_eq!((b[0].src, b[1].src, b[1].src == Src::Color([176; 3]), b[1].blend), (Src::OldBlur, Src::Color([176; 3]), true, Some("add")));
        let b = pieces(26, [10, 10], 500, 639, 0, 0, false, 0)?;
        assert_eq!((b[0].src, b[1].src, b[1].opacity), (Src::New, Src::NewBlur, 139));
        Ok(())
    }

    #[test]
    fn wipe_programs_translate() -> Result<()> {
        for glsl in [RIPPLE, TWIST] {
            let p = crysirror_shaders::glsl_filter::translate(glsl)?;
            assert_eq!(p.block_size, 32);
        }
        Ok(())
    }
}
