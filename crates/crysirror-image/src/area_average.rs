// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Area-average reduction with alpha-weighted colour (layerExAreaAverage
//! `stretchCopyAA`, wamsoft/layerExAreaAverage
//! b04fbd29548e43d76293625e1d06a3141f0853d8 main.cpp:25-201).
//!
//! The arithmetic is the native's: 12-bit fixed point in 32-bit integers
//! (wrapping where the native overflows), the end column/row clamped to one
//! less than the image edge, colour weighted by alpha with fully transparent
//! pixels used only when nothing else covers the cell.
use crate::ImageSurface;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const DOT: i32 = 12;
const ONE: i32 = 1 << DOT;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StretchCopyAa {
    /// Destination left, top, width, height.
    pub destination: [i32; 4],
    /// Source left, top, width, height.
    pub source: [i32; 4],
}

impl StretchCopyAa {
    pub fn validate(&self) -> Result<()> {
        let [dl, dt, dw, dh] = self.destination;
        let [sl, st, sw, sh] = self.source;
        ensure!(dw <= sw && dh <= sh, "stretchCopyAA cannot enlarge");
        // The native addresses both buffers without lower-bound clipping.
        ensure!(dl >= 0 && dt >= 0 && sl >= 0 && st >= 0, "stretchCopyAA rectangle before the image origin");
        Ok(())
    }

    /// The rectangle actually written, after the native's clipping.
    pub fn written(&self, destination: [u32; 2], source: [u32; 2]) -> [i32; 4] {
        let (_, d, _) = self.clip(destination, source);
        d
    }

    fn clip(&self, destination: [u32; 2], source: [u32; 2]) -> ([i32; 4], [i32; 4], ()) {
        let [dl, dt, mut dw, mut dh] = self.destination;
        let [sl, st, mut sw, mut sh] = self.source;
        let (diw, dih) = (destination[0] as i32, destination[1] as i32);
        let (siw, sih) = (source[0] as i32, source[1] as i32);
        let scale = |a: i32, b: i32, c: i32| ((a as f64) * (b as f64 / c as f64)) as i32;
        if dl + dw > diw {
            let w = diw - dl;
            sw = scale(sw, w, dw);
            dw = w;
        }
        if sl + sw > siw {
            let w = siw - sl;
            dw = scale(dw, w, sw);
            sw = w;
        }
        if dt + dh > dih {
            let h = dih - dt;
            sh = scale(sh, h, dh);
            dh = h;
        }
        if st + sh > sih {
            let h = sih - st;
            dh = scale(dh, h, sh);
            sh = h;
        }
        ([sl, st, sw, sh], [dl, dt, dw, dh], ())
    }

    pub fn apply(&self, destination: &ImageSurface, source: &ImageSurface) -> Result<ImageSurface> {
        self.validate()?;
        destination.validate()?;
        source.validate()?;
        let mut out = destination.clone();
        let ([sl, st, sw, sh], [dl, dt, dw, dh], ()) =
            self.clip([destination.width, destination.height], [source.width, source.height]);
        if dw <= 0 || dh <= 0 || sw <= 0 || sh <= 0 {
            return Ok(out);
        }
        let (siw, sih) = (source.width as i32, source.height as i32);
        let fix = |r: f64| (r * f64::from(ONE)) as i32;
        let (sl, st) = (sl << DOT, st << DOT);
        let rw = fix(f64::from(sw) / f64::from(dw));
        let rh = fix(f64::from(sh) / f64::from(dh));
        let src = &source.rgba;
        let stride = source.width as usize * 4;
        for y in 0..dh {
            let row = ((y + dt) as usize * destination.width as usize + dl as usize) * 4;
            for x in 0..dw {
                let x1 = sl.wrapping_add(x.wrapping_mul(rw));
                let y1 = st.wrapping_add(y.wrapping_mul(rh));
                let x2 = x1.wrapping_add(rw);
                let y2 = y1.wrapping_add(rh);
                let sx = x1 >> DOT;
                let sy = y1 >> DOT;
                let ex = (x2.wrapping_add(ONE - 1) >> DOT).min(siw - 1);
                let ey = (y2.wrapping_add(ONE - 1) >> DOT).min(sih - 1);
                let (mut total_a, mut a) = (0i32, 0i32);
                let (mut total, mut c) = (0i32, [0i32; 3]);
                let (mut total_t, mut t) = (0i32, [0i32; 3]);
                for ay in sy.max(0)..ey {
                    let ah = ((ay + 1) << DOT).min(y2) - (ay << DOT).max(y1);
                    for ax in sx.max(0)..ex {
                        let aw = ((ax + 1) << DOT).min(x2) - (ax << DOT).max(x1);
                        let mut area = aw.wrapping_mul(ah) >> DOT;
                        total_a = total_a.wrapping_add(area);
                        let p = &src[ay as usize * stride + ax as usize * 4..][..4];
                        let alpha = i32::from(p[3]);
                        a = a.wrapping_add(alpha.wrapping_mul(area));
                        if alpha > 0 {
                            area = area.wrapping_mul(alpha) >> 8;
                            for k in 0..3 {
                                c[k] = c[k].wrapping_add(i32::from(p[k]).wrapping_mul(area));
                            }
                            total = total.wrapping_add(area);
                        } else {
                            for k in 0..3 {
                                t[k] = t[k].wrapping_add(i32::from(p[k]).wrapping_mul(area));
                            }
                            total_t = total_t.wrapping_add(area);
                        }
                    }
                }
                if total_a == 0 {
                    continue;
                }
                let a = a.wrapping_div(total_a);
                if total == 0 {
                    total = total_t;
                    c = t;
                }
                let c = if total == 0 { [0; 3] } else { c.map(|v| v.wrapping_div(total)) };
                let o = row + x as usize * 4;
                out.rgba[o..o + 4].copy_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, a as u8]);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn surface(w: u32, h: u32, px: impl Fn(u32, u32) -> [u8; 4]) -> ImageSurface {
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend(px(x, y));
            }
        }
        ImageSurface { width: w, height: h, rgba }
    }

    #[test]
    fn halves_with_alpha_weighted_colour_and_edge_clamp() {
        // 4x2 source: left half opaque red, right half transparent blue.
        let src = surface(4, 2, |x, _| if x < 2 { [200, 0, 0, 255] } else { [0, 0, 200, 0] });
        let dst = surface(2, 1, |_, _| [9, 9, 9, 9]);
        let spec = StretchCopyAa { destination: [0, 0, 2, 1], source: [0, 0, 4, 2] };
        let out = spec.apply(&dst, &src).unwrap();
        // Left cell: rows 0..ey where ey clamps to 1, so only row 0 is read.
        assert_eq!(&out.rgba[0..4], &[200, 0, 0, 255]);
        // Right cell: only transparent pixels and the last column clamped
        // away; colour falls back to the transparent average.
        assert_eq!(&out.rgba[4..8], &[0, 0, 200, 0]);
    }

    #[test]
    fn rejects_enlargement_and_negative_origins() {
        assert!(StretchCopyAa { destination: [0, 0, 5, 1], source: [0, 0, 4, 1] }.validate().is_err());
        assert!(StretchCopyAa { destination: [-1, 0, 1, 1], source: [0, 0, 4, 1] }.validate().is_err());
    }
}
