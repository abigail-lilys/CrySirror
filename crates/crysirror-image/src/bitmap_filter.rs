// SPDX-License-Identifier: MPL-2.0
//! Integer bitmap filters attested in a commercial YU-RIS 0.555 program
//! (`CGACT` pixel operations). Each filter works on one straight-RGBA
//! surface over an inclusive region; no VM state is involved.
use crate::ImageSurface;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "filter", rename_all = "snake_case", deny_unknown_fields)]
pub enum BitmapFilter {
    /// Luma-based sepia tone; alpha is kept.
    Sepia,
    /// 2×2 block RGB shuffles, `passes` forward/backward sweeps, driven by
    /// an MSVC `rand()` sequence from `seed`.
    Diffusion { passes: u32, seed: u32 },
    /// Alpha ramp (kernel 0x42e694): mode 1 across columns `from..to`
    /// for the region's rows, mode 2 across rows for the region's
    /// columns. The region here is the raw X/Y/X2/Y2 (`raw` bounds).
    Gradation { mode: u8, from: i32, to: i32 },
    /// Region-local sine displacement (kernel 0x42def4): mode 1 shifts
    /// columns by sin(y + phase)·amplitude, mode 2 rows by
    /// cos(x + phase)·amplitude, mode 3 both (degrees, truncated).
    Raster { mode: u8, amplitude: i32, phase: i32 },
    /// Region-local swirl (kernel 0x434120): rotation by `strength`/10
    /// degrees at the centre, falling linearly to zero at the corners.
    Whirlpool { strength: i32 },
    /// Saturation about the integer channel mean, neutral 128 (kernel
    /// 0x406b28): above 128 the gain is capped so no channel leaves 0..255.
    Saturation { value: i32 },
    /// Per-channel lightness `0xRRGGBB`, neutral 0x80 each (kernel
    /// 0x406848): above 0x80 toward 255, below toward 0, in 1/128 steps.
    Lightness { color: u32 },
    /// Two-level tone: white where the integer mean of R, G and B is at
    /// least `threshold`, else black; alpha is kept (YU-RIS 2003 MONO,
    /// `sub_4613C4`).
    MeanThreshold { threshold: i32 },
    /// Block averages of `size`×`size` cells swept from `origin` in each
    /// `sweeps` direction in turn (`[dx, dy]`, each ±1). A sweep's cells
    /// start on the origin row/column and extend `size` pixels in its
    /// direction, so later sweeps re-average the shared row and column.
    /// Per-channel integer means over the in-bounds pixels; alpha is kept
    /// (YU-RIS 2003 MOZA, `sub_4617B0`). Whole surface only.
    Mosaic { size: u32, origin: [i32; 2], sweeps: Vec<[i8; 2]> },
    /// Per pass `p < passes`, a forward then a backward sweep of 2×2 RGB
    /// shuffles: forward over block rows from `p` (step 2) and columns from
    /// `p`, backward from the far corner inset by `p`. Each block draws one
    /// MSVC `rand()` from `seed` and takes permutation `perm[rand % 24]`
    /// (slot i receives old pixel `perm[i]`; slots 0,1 are the first row
    /// of the block in sweep order, 2,3 the next). `bottom_up` sweeps rows
    /// from the last image row, as on a bottom-up DIB (YU-RIS 2003 KAKU,
    /// `sub_463FC8` mode 0). Whole surface only.
    BlockShuffle { passes: u32, seed: u32, perm: Vec<[u8; 4]>, bottom_up: bool },
}

/// `rand()` draws of a `BlockShuffle` over a `w`×`h` surface.
pub fn block_shuffle_draws(w: u32, h: u32, passes: u32) -> u64 {
    let steps = |n: u32, p: u32| if p + 1 < n { u64::from((n - 1 - p).div_ceil(2)) } else { 0 };
    (0..passes).map(|p| 2 * steps(w, p) * steps(h, p)).sum()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapFilterSpec {
    pub filter: BitmapFilter,
    /// Inclusive region `[x, y, x2, y2]`; None is the whole surface.
    #[serde(default)]
    pub region: Option<[i32; 4]>,
}

impl BitmapFilterSpec {
    pub fn validate(&self) -> Result<()> {
        match &self.filter {
            BitmapFilter::Diffusion { passes, .. } => ensure!(*passes <= 4096, "diffusion pass count"),
            BitmapFilter::BlockShuffle { passes, perm, .. } => {
                ensure!(*passes <= 4096 && perm.len() == 24 && perm.iter().flatten().all(|i| *i < 4), "block shuffle spec");
                ensure!(self.region.is_none(), "block shuffle covers the whole surface");
            }
            BitmapFilter::Mosaic { size, sweeps, .. } => {
                ensure!((1..=4096).contains(size) && sweeps.len() <= 8, "mosaic spec");
                ensure!(sweeps.iter().all(|d| d.iter().all(|v| v.abs() == 1)), "mosaic sweep direction");
                ensure!(self.region.is_none(), "mosaic covers the whole surface");
            }
            _ => {}
        }
        Ok(())
    }

    fn bounds(&self, w: u32, h: u32) -> Option<[usize; 4]> {
        let [x, y, x2, y2] = self.region.unwrap_or([0, 0, w as i32 - 1, h as i32 - 1]);
        let clamp = |v: i32, n: u32| v.clamp(0, n as i32 - 1) as usize;
        if w == 0 || h == 0 || x2 < x || y2 < y {
            return None;
        }
        Some([clamp(x, w), clamp(y, h), clamp(x2, w), clamp(y2, h)])
    }

    pub fn apply(&self, image: &ImageSurface, check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        let mut out = image.clone();
        let (w, h) = (image.width, image.height);
        let Some([x0, y0, x1, y1]) = self.bounds(w, h) else { return Ok(out) };
        let stride = w as usize * 4;
        match &self.filter {
            BitmapFilter::MeanThreshold { threshold } => {
                for y in y0..=y1 {
                    check()?;
                    for x in x0..=x1 {
                        let p = y * stride + x * 4;
                        let mean = (i32::from(out.rgba[p]) + i32::from(out.rgba[p + 1]) + i32::from(out.rgba[p + 2])) / 3;
                        let v = if mean < *threshold { 0 } else { 255 };
                        out.rgba[p..p + 3].fill(v);
                    }
                }
                return Ok(out);
            }
            BitmapFilter::Mosaic { size, origin, sweeps } => {
                mosaic(&mut out.rgba, w as i64, h as i64, i64::from(*size), *origin, sweeps, check)?;
                return Ok(out);
            }
            BitmapFilter::BlockShuffle { passes, seed, perm, bottom_up } => {
                block_shuffle(&mut out.rgba, w as usize, h as usize, *passes, *seed, perm, *bottom_up, check)?;
                return Ok(out);
            }
            _ => {}
        }
        match self.filter {
            BitmapFilter::MeanThreshold { .. } | BitmapFilter::Mosaic { .. } | BitmapFilter::BlockShuffle { .. } => {}
            BitmapFilter::Sepia => {
                // Release kernel 0x433f84 (BGRA order there).
                for y in y0..=y1 {
                    check()?;
                    for x in x0..=x1 {
                        let p = y * stride + x * 4;
                        let [r, g, b] = [image.rgba[p], image.rgba[p + 1], image.rgba[p + 2]].map(i64::from);
                        let l = (306 * r + 601 * g + 117 * b) << 10;
                        let ch = |bias: i64| ((l + bias) / (1 << 20)).clamp(0, 255) as u8;
                        out.rgba[p] = ch(18_748_416);
                        out.rgba[p + 1] = ch(-287_585);
                        out.rgba[p + 2] = ch(-46_347_025);
                    }
                }
            }
            BitmapFilter::Gradation { mode, from, to } => {
                let [rx0, ry0, rx1, ry1] = self.region.unwrap_or([0, 0, w as i32 - 1, h as i32 - 1]);
                gradation(&mut out.rgba, w as i32, h as i32, mode, from, to, [rx0, ry0, rx1, ry1]);
            }
            BitmapFilter::Saturation { value } => {
                for y in y0..=y1 {
                    check()?;
                    for x in x0..=x1 {
                        let p = y * stride + x * 4;
                        let px = &mut out.rgba[p..p + 3];
                        saturate(px, value);
                    }
                }
            }
            BitmapFilter::Lightness { color } => {
                let tables: [[u8; 256]; 3] = [16, 8, 0].map(|shift| lightness_table(((color >> shift) & 0xff) as i32));
                for y in y0..=y1 {
                    check()?;
                    for x in x0..=x1 {
                        let p = y * stride + x * 4;
                        for c in 0..3 {
                            out.rgba[p + c] = tables[c][usize::from(out.rgba[p + c])];
                        }
                    }
                }
            }
            BitmapFilter::Raster { mode, amplitude, phase } => {
                let (rw, rh) = ((x1 - x0 + 1) as i32, (y1 - y0 + 1) as i32);
                let (ax, ay) = match mode {
                    1 => (amplitude, 0),
                    2 => (0, amplitude),
                    3 => (amplitude, amplitude),
                    _ => (0, 0),
                };
                for ly in 0..rh {
                    check()?;
                    let shift = (f64::from(ly + phase) * 0.017453292).sin() * f64::from(ax);
                    let shift = shift as i32;
                    for lx in 0..rw {
                        let mut sx = shift + lx;
                        if sx < 0 {
                            sx = 0;
                        }
                        if sx > rw - 1 {
                            sx = rw - 2;
                        }
                        let sy = (ly + ((f64::from(lx + phase) * 0.017453292).cos() * f64::from(ay)) as i32).clamp(0, rh - 1);
                        let sx = sx.max(0);
                        let p = (y0 + sy as usize) * stride + (x0 + sx as usize) * 4;
                        let d = (y0 + ly as usize) * stride + (x0 + lx as usize) * 4;
                        out.rgba[d..d + 4].copy_from_slice(&image.rgba[p..p + 4]);
                    }
                }
            }
            BitmapFilter::Whirlpool { strength } => {
                let (rw, rh) = ((x1 - x0 + 1) as i32, (y1 - y0 + 1) as i32);
                let (cx, cy) = (rw / 2, rh / 2);
                let n = ((f64::from(rw).hypot(f64::from(rh)) + 1.0) * 0.5 + 1.0) as usize;
                let (mut cos, mut sin) = (Vec::with_capacity(n), Vec::with_capacity(n));
                let mut angle = f64::from(strength) / 10.0;
                for _ in 0..n {
                    cos.push((angle * 0.01745329251944444).cos() * 256.0);
                    sin.push((angle * 0.01745329251944444).sin() * 256.0);
                    angle += f64::from(-strength) / (10.0 * n as f64);
                }
                let (cos, sin): (Vec<i32>, Vec<i32>) = (cos.into_iter().map(|v| v as i32).collect(), sin.into_iter().map(|v| v as i32).collect());
                for ly in 0..rh {
                    check()?;
                    for lx in 0..rw {
                        let dist = f64::from((lx - cx).abs()).hypot(f64::from((ly - cy).abs())) as i32 as i16;
                        let k = (dist as usize).min(n - 1);
                        let (c, s) = (cos[k], sin[k]);
                        let sx = (cx + ((c * (lx - cx) + s * (cy - ly)) >> 8)).clamp(0, rw - 1);
                        let sy = (cy + (((ly - cy) * c + s * (lx - cx)) >> 8)).clamp(0, rh - 1);
                        let p = (y0 + sy as usize) * stride + (x0 + sx as usize) * 4;
                        let d = (y0 + ly as usize) * stride + (x0 + lx as usize) * 4;
                        out.rgba[d..d + 4].copy_from_slice(&image.rgba[p..p + 4]);
                    }
                }
            }
            BitmapFilter::Diffusion { passes, seed } => {
                // Release kernel 0x432e70: per pass a forward sweep from the
                // region's top-left and a backward sweep from its bottom,
                // each over 2×2 blocks; the region start shifts by one
                // pixel per pass.
                const PERM: [[u8; 4]; 24] = [
                    [3, 2, 1, 0], [2, 3, 1, 0], [3, 1, 2, 0], [1, 3, 2, 0], [2, 1, 3, 0], [1, 2, 3, 0],
                    [3, 2, 0, 1], [2, 3, 0, 1], [3, 0, 2, 1], [0, 3, 2, 1], [2, 0, 3, 1], [0, 2, 3, 1],
                    [3, 1, 0, 2], [1, 3, 0, 2], [3, 0, 1, 2], [0, 3, 1, 2], [1, 0, 3, 2], [0, 1, 3, 2],
                    [2, 1, 0, 3], [1, 2, 0, 3], [2, 0, 1, 3], [0, 2, 1, 3], [1, 0, 2, 3], [0, 1, 2, 3],
                ];
                let mut state = seed;
                let mut rand = || {
                    state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
                    ((state >> 16) & 0x7fff) as usize
                };
                let (w, h) = (w as usize, h as usize);
                let mut shuffle = |rgba: &mut [u8], x: usize, y: usize, r: usize| {
                    if x + 1 >= w || y + 1 >= h {
                        return;
                    }
                    let at = [y * stride + x * 4, y * stride + x * 4 + 4, (y + 1) * stride + x * 4, (y + 1) * stride + x * 4 + 4];
                    let old: [[u8; 3]; 4] = at.map(|p| [rgba[p], rgba[p + 1], rgba[p + 2]]);
                    for (i, p) in at.iter().enumerate() {
                        rgba[*p..*p + 3].copy_from_slice(&old[usize::from(PERM[r][i])]);
                    }
                };
                let (mut top, xs, x_end, y_end) = (y0, x0, x1 + 1, y1 + 1);
                for pass in 0..passes as usize / 2 {
                    check()?;
                    let mut y = top;
                    while y < y_end {
                        let mut x = pass + xs;
                        while x < x_end {
                            let r = rand() % 24;
                            shuffle(&mut out.rgba, x, y, r);
                            x += 2;
                        }
                        y += 2;
                    }
                    let mut y = y_end as isize - 1;
                    while y >= top as isize {
                        let mut count = pass + xs;
                        let mut x = x_end as isize - pass as isize - 1;
                        while count < x_end {
                            let r = rand() % 24;
                            if x >= 0 {
                                shuffle(&mut out.rgba, x as usize, y as usize, r);
                            }
                            x -= 2;
                            count += 2;
                        }
                        y -= 2;
                    }
                    top += 1;
                }
            }
        }
        Ok(out)
    }
}

fn mosaic(rgba: &mut [u8], w: i64, h: i64, n: i64, [ox, oy]: [i32; 2], sweeps: &[[i8; 2]], check: &dyn Fn() -> Result<()>) -> Result<()> {
    let (ox, oy) = (i64::from(ox), i64::from(oy));
    for &[dx, dy] in sweeps {
        let (dx, dy) = (i64::from(dx), i64::from(dy));
        let mut by = oy;
        while (0..h).contains(&by) {
            check()?;
            let mut bx = ox;
            while (0..w).contains(&bx) {
                // The in-bounds cell: n steps from (bx, by) in (dx, dy).
                let span = |o: i64, d: i64, len: i64| {
                    let far = (o + (n - 1) * d).clamp(0, len - 1);
                    if d > 0 { o..=far } else { far..=o }
                };
                let (xs, ys) = (span(bx, dx, w), span(by, dy, h));
                let (mut sum, mut count) = ([0i64; 3], 0i64);
                for y in ys.clone() {
                    for x in xs.clone() {
                        let p = ((y * w + x) * 4) as usize;
                        for c in 0..3 {
                            sum[c] += i64::from(rgba[p + c]);
                        }
                        count += 1;
                    }
                }
                let mean = sum.map(|v| (v / count) as u8);
                for y in ys.clone() {
                    for x in xs.clone() {
                        let p = ((y * w + x) * 4) as usize;
                        rgba[p..p + 3].copy_from_slice(&mean);
                    }
                }
                bx += n * dx;
            }
            by += n * dy;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn block_shuffle(rgba: &mut [u8], w: usize, h: usize, passes: u32, seed: u32, perm: &[[u8; 4]], bottom_up: bool, check: &dyn Fn() -> Result<()>) -> Result<()> {
    let mut state = seed;
    let mut rand = || {
        state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
        ((state >> 16) & 0x7fff) as usize
    };
    // Row `m` in sweep order (memory order of the original surface).
    let row = |m: usize| if bottom_up { h - 1 - m } else { m };
    let shuffle = |rgba: &mut [u8], x: usize, m: usize, r: usize| {
        let at = [(row(m), x), (row(m), x + 1), (row(m + 1), x), (row(m + 1), x + 1)].map(|(y, x)| (y * w + x) * 4);
        let old: [[u8; 3]; 4] = at.map(|p| [rgba[p], rgba[p + 1], rgba[p + 2]]);
        for (i, p) in at.iter().enumerate() {
            rgba[*p..*p + 3].copy_from_slice(&old[usize::from(perm[r][i])]);
        }
    };
    for p in 0..passes as usize {
        check()?;
        // Forward: block rows p, p+2, … < h-1, columns p, p+2, … < w-1.
        let mut m = p;
        while m + 1 < h {
            let mut x = p;
            while x + 1 < w {
                let r = rand() % 24;
                shuffle(rgba, x, m, r);
                x += 2;
            }
            m += 2;
        }
        // Backward: from the far corner inset by p, rows (h-2-k, h-1-k).
        let mut k = p;
        while k + 2 <= h {
            let mut c = p;
            while c + 2 <= w {
                let r = rand() % 24;
                shuffle(rgba, w - 2 - c, h - 2 - k, r);
                c += 2;
            }
            k += 2;
        }
    }
    Ok(())
}

/// Literal port of the release alpha-ramp kernel. `q` uses C division
/// (truncation toward zero); "255 - q" is the kernel's `-(char)q - 1`.
fn gradation(rgba: &mut [u8], w: i32, h: i32, mode: u8, a: i32, b: i32, [x0, y0, x1, y1]: [i32; 4]) {
    let (lo, hi, desc) = if a <= b { (a, b, false) } else { (b, a, true) };
    let mut set = |x: i32, y: i32, f: &dyn Fn(u8) -> u8| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            let p = ((y * w + x) * 4 + 3) as usize;
            rgba[p] = f(rgba[p]);
        }
    };
    let scale = |q: i32, alpha: u8| ((q as u8) as u32 * u32::from(alpha) / 255) as u8;
    let inv = |q: i32| 255 - (q & 0xff);
    match mode {
        1 => {
            if lo == hi {
                let s0 = lo.max(0);
                if s0 <= w - 1 {
                    let e = hi.clamp(-1, w - 1);
                    for y in y0..=y1 {
                        for x in e + 1..w {
                            set(x, y, &|_| 0);
                        }
                    }
                }
            } else if desc {
                let s0 = lo.clamp(0, w);
                if hi >= 0 {
                    let e = hi.min(w - 1);
                    for y in y0..=y1 {
                        for x in 0..s0 {
                            set(x, y, &|_| 0);
                        }
                        for x in s0..=e {
                            let q = (255 * x - 255 * lo) / (hi - lo);
                            set(x, y, &|a| scale(q, a));
                        }
                    }
                }
            } else {
                let s0 = lo.max(0);
                if s0 <= w - 1 {
                    let e = hi.clamp(-1, w - 1);
                    for y in y0..=y1 {
                        for x in s0..=e {
                            let q = (255 * x - 255 * lo) / (hi - lo);
                            set(x, y, &|a| scale(inv(q), a));
                        }
                        for x in e + 1..w {
                            set(x, y, &|_| 0);
                        }
                    }
                }
            }
        }
        2 => {
            if lo == hi {
                let c0 = x0.max(0);
                if c0 <= w - 1 {
                    let c1 = x1.clamp(-1, w - 1);
                    for y in lo..=hi {
                        for x in c1 + 1..w {
                            set(x, y, &|_| 0);
                        }
                    }
                }
            } else if desc {
                let c0 = x0.clamp(0, w);
                if x1 >= 0 {
                    let c1 = x1.min(w - 1);
                    for (i, y) in (lo..=hi).enumerate() {
                        let q = 255 * i as i32 / (hi - lo);
                        for x in 0..c0 {
                            set(x, y, &|_| 0);
                        }
                        for x in c0..=c1 {
                            set(x, y, &|a| scale(inv(q), a));
                        }
                    }
                }
            } else {
                let c0 = x0.max(0);
                if c0 <= w - 1 {
                    let c1 = x1.clamp(-1, w - 1);
                    for (i, y) in (lo..=hi).enumerate() {
                        let q = 255 * i as i32 / (hi - lo);
                        for x in c0..=c1 {
                            set(x, y, &|a| scale(q, a));
                        }
                        for x in c1 + 1..w {
                            set(x, y, &|_| 0);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    let _ = (y0, y1);
}


/// Trim rectangle of a straight-RGBA bitmap (YU-RIS 0.555 `0x43a395`):
/// the bounds of pixels whose alpha exceeds `threshold`, applied per side
/// selected by `sides` (8 top, 4 bottom, 2 left, 1 right); unselected sides
/// keep the full extent. Returns inclusive `[x0, y0, x1, y1]`; with no
/// pixel above the threshold the selected sides collapse to -1.
pub fn alpha_trim_bounds(rgba: &[u8], width: u32, height: u32, threshold: u8, sides: u8) -> [i32; 4] {
    let (w, h) = (width as i32, height as i32);
    let mut found: Option<[i32; 4]> = None;
    for y in 0..h {
        for x in 0..w {
            if rgba[((y * w + x) * 4 + 3) as usize] > threshold {
                let b = found.get_or_insert([x, y, x, y]);
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x);
                b[3] = b[3].max(y);
            }
        }
    }
    let [mut x0, mut y0, mut x1, mut y1] = found.unwrap_or([-1; 4]);
    if sides & 8 == 0 {
        y0 = 0;
    }
    if sides & 4 == 0 {
        y1 = h - 1;
    }
    if sides & 2 == 0 {
        x0 = 0;
    }
    if sides & 1 == 0 {
        x1 = w - 1;
    }
    [x0, y0, x1, y1]
}

/// Sampling of [`rotate_centered`], after YU-RIS 0.555 `CGACT ROTATION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CenteredRotation {
    /// `ROTATION=1` (`0x436cb8`): nearest, positions floored (`>> 16`);
    /// pixels outside the source become transparent zero.
    NearestClear,
    /// `ROTATION=2` (`0x435e74`): nearest, positions truncated toward zero;
    /// pixels outside the source keep the destination.
    NearestKeep,
    /// `ROTATION2` (`0x43801c`): bilinear between the sample and the
    /// samples one destination step further along |cos| and |sin|, with
    /// 8-bit weights; quarter turns stay nearest.
    Bilinear,
}

/// Rotate a straight-RGBA bitmap about its centre by whole degrees into a
/// destination of the same size, with the release program's 16.16 fixed
/// point inverse mapping. `out` holds the destination's previous pixels.
pub fn rotate_centered(src: &[u8], width: u32, height: u32, degrees: i32, mode: CenteredRotation, out: &mut [u8]) {
    let (w, h) = (width as i32, height as i32);
    let stride = w as usize * 4;
    let angle = degrees % 360;
    if angle == 0 {
        out.copy_from_slice(src);
        return;
    }
    if angle == 180 || angle == -180 {
        for (i, px) in out.chunks_exact_mut(4).enumerate() {
            let j = (w * h) as usize - 1 - i;
            px.copy_from_slice(&src[j * 4..j * 4 + 4]);
        }
        return;
    }
    let rad = f64::from(angle) * 3.1415926535 / 180.0;
    let s = (65536.0 * rad.sin()) as i32;
    let c = (65536.0 * rad.cos()) as i32;
    let (hw, hh) = (w / 2, h / 2);
    let mut row_x = (hh.wrapping_mul(s)).wrapping_add(hw << 16).wrapping_sub(hw.wrapping_mul(c));
    let mut row_y = (hh << 16).wrapping_sub(s.wrapping_mul(hw)).wrapping_sub(c.wrapping_mul(hh));
    let quarter = angle.abs() == 90 || angle.abs() == 270;
    let at = |x: i32, y: i32| y as usize * stride + x as usize * 4;
    let inside = |x: i32, y: i32| (0..w).contains(&x) && (0..h).contains(&y);
    for y in 0..h {
        let (mut fx, mut fy) = (row_x, row_y);
        for x in 0..w {
            let d = at(x, y);
            let (sx, sy) = match mode {
                CenteredRotation::NearestKeep => (fx / 0x10000, fy / 0x10000),
                _ => (fx >> 16, fy >> 16),
            };
            match mode {
                _ if !inside(sx, sy) => {
                    if mode != CenteredRotation::NearestKeep {
                        out[d..d + 4].fill(0);
                    }
                }
                CenteredRotation::Bilinear if !quarter => {
                    let (x1, y1) = (fx.wrapping_add(c.abs()) >> 16, fy.wrapping_add(s.abs()) >> 16);
                    if inside(x1, y1) {
                        let (wx, wy) = ((fx >> 8) & 0xff, (fy >> 8) & 0xff);
                        let [p00, p10, p01, p11] = [at(sx, sy), at(x1, sy), at(sx, y1), at(x1, y1)];
                        for ch in 0..4 {
                            let g = |p: usize| i32::from(src[p + ch]);
                            let top = ((wx * (g(p10) - g(p00))) >> 8) + g(p00);
                            let bottom = ((wx * (g(p11) - g(p01))) >> 8) + g(p01);
                            out[d + ch] = ((((wy * (bottom - top)) & 0xffff) >> 8) + top) as u8;
                        }
                    }
                }
                _ => {
                    let p = at(sx, sy);
                    out[d..d + 4].copy_from_slice(&src[p..p + 4]);
                }
            }
            fx = fx.wrapping_add(c);
            fy = fy.wrapping_add(s);
        }
        row_x = row_x.wrapping_sub(s);
        row_y = row_y.wrapping_add(c);
    }
}

/// One channel table of the lightness kernel: x + (up·(255 - x) >> 7) -
/// (x·down >> 7), wrapped to a byte as the original stores it.
fn lightness_table(p: i32) -> [u8; 256] {
    let (up, down) = ((p - 128).max(0), (128 - p).max(0));
    std::array::from_fn(|x| {
        let x = x as i32;
        (x + ((255 * up - up * x) >> 7) - ((x * down) >> 7)) as u8
    })
}

/// Saturation of one RGB pixel (channel order is irrelevant: the kernel
/// treats all three alike).
fn saturate(px: &mut [u8], value: i32) {
    let c = [px[0], px[1], px[2]].map(i32::from);
    let mean = (c[0] + c[1] + c[2]) / 3;
    if value >= 128 {
        let k0 = value - 128;
        let mut k = k0;
        for i in 0..3 {
            let d = c[i] - mean;
            if c[i] + ((d * k0) >> 7) > 255 && k > ((255 - c[i]) << 7) / d {
                k = ((255 - c[i]) << 7) / d;
            }
        }
        for i in 0..3 {
            let d = c[i] - mean;
            if c[i] + ((d * k0) >> 7) < 0 && k > -128 * c[i] / d {
                k = -128 * c[i] / d;
            }
        }
        for i in 0..3 {
            px[i] = (((k * (c[i] - mean)) >> 7) + c[i]) as u8;
        }
    } else {
        let k = 128 - value;
        for i in 0..3 {
            px[i] = (((k * (mean - c[i])) >> 7) + c[i]) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(w: u32, h: u32, rgba: Vec<u8>) -> ImageSurface {
        ImageSurface { width: w, height: h, rgba }
    }

    #[test]
    fn sepia_matches_the_fixed_point_kernel() {
        let img = surface(1, 1, vec![100, 150, 200, 77]);
        let out = BitmapFilterSpec { filter: BitmapFilter::Sepia, region: None }.apply(&img, &|| Ok(())).unwrap();
        // l = (306·100 + 601·150 + 117·200) << 10 = 147_864_576.
        assert_eq!(out.rgba, vec![158, 140, 96, 77]);
    }

    #[test]
    fn trim_bounds_follow_the_selected_sides() {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        rgba[(1 * 4 + 2) * 4 + 3] = 9;
        assert_eq!(alpha_trim_bounds(&rgba, 4, 4, 0, 15), [2, 1, 2, 1]);
        assert_eq!(alpha_trim_bounds(&rgba, 4, 4, 0, 8 | 2), [2, 1, 3, 3]);
        assert_eq!(alpha_trim_bounds(&rgba, 4, 4, 9, 15), [-1, -1, -1, -1]);
    }

    #[test]
    fn mean_threshold_and_mosaic_follow_the_2003_kernels() {
        let img = surface(2, 1, vec![10, 20, 30, 7, 200, 210, 220, 9]);
        let spec = BitmapFilterSpec { filter: BitmapFilter::MeanThreshold { threshold: 20 }, region: None };
        assert_eq!(spec.apply(&img, &|| Ok(())).unwrap().rgba, vec![255, 255, 255, 7, 255, 255, 255, 9]);
        let spec = BitmapFilterSpec { filter: BitmapFilter::MeanThreshold { threshold: 21 }, region: None };
        assert_eq!(spec.apply(&img, &|| Ok(())).unwrap().rgba[..4], [0, 0, 0, 7]);
        // 3×1, size 2 from x = 1: +x averages columns 1..2, then −x
        // re-averages column 1 with column 0.
        let img = surface(3, 1, vec![0, 0, 0, 1, 10, 10, 10, 1, 21, 21, 21, 1]);
        let spec = BitmapFilterSpec { filter: BitmapFilter::Mosaic { size: 2, origin: [1, 0], sweeps: vec![[1, 1], [-1, 1]] }, region: None };
        let out = spec.apply(&img, &|| Ok(())).unwrap().rgba;
        assert_eq!(out.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), [7, 7, 15]);
    }

    #[test]
    fn block_shuffle_draw_count_matches_its_sweeps() {
        let img = surface(5, 4, (0..80).collect());
        let ident = vec![[0, 1, 2, 3]; 24];
        let spec = BitmapFilterSpec { filter: BitmapFilter::BlockShuffle { passes: 2, seed: 1, perm: ident, bottom_up: true }, region: None };
        assert_eq!(spec.apply(&img, &|| Ok(())).unwrap().rgba, img.rgba);
        // Pass 0: 2×2 blocks forward and back; pass 1: 2×1 each.
        assert_eq!(block_shuffle_draws(5, 4, 2), 2 * 4 + 2 * 2);
        let swap = vec![[1, 0, 2, 3]; 24];
        let spec = BitmapFilterSpec { filter: BitmapFilter::BlockShuffle { passes: 1, seed: 1, perm: swap, bottom_up: false }, region: None };
        let out = spec.apply(&surface(2, 2, (0..16).collect()), &|| Ok(())).unwrap().rgba;
        // Forward and backward both swap the first row's pair: unchanged.
        assert_eq!(out, (0..16).collect::<Vec<u8>>());
    }

    #[test]
    fn half_turn_reverses_pixels() {
        let src: Vec<u8> = (0..16).collect();
        let mut out = vec![0; 16];
        rotate_centered(&src, 2, 2, 180, CenteredRotation::NearestClear, &mut out);
        assert_eq!(out, vec![12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3]);
    }

    #[test]
    fn gradation_ramps_alpha_across_columns() {
        let img = surface(3, 1, vec![9, 9, 9, 255].repeat(3));
        let spec = BitmapFilterSpec { filter: BitmapFilter::Gradation { mode: 1, from: 0, to: 2 }, region: None };
        let out = spec.apply(&img, &|| Ok(())).unwrap();
        assert_eq!([out.rgba[3], out.rgba[7], out.rgba[11]], [255, 128, 0]);
    }
}
