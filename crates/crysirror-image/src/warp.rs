// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Convex projective image mapping. Inverse homography, center sampling and
//! premultiplied bilinear filtering; outside the destination quad is transparent.
use crate::ImageSurface;
use anyhow::{Result, ensure};
fn solve<const N: usize>(mut a: Vec<Vec<f64>>) -> Result<Vec<f64>> {
    for c in 0..N {
        let pivot = (c..N)
            .max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))
            .unwrap();
        ensure!(
            a[pivot][c].abs() > 1e-12,
            "degenerate perspective transform"
        );
        a.swap(pivot, c);
        let d = a[c][c];
        for k in c..a[c].len() {
            a[c][k] /= d;
        }
        for i in 0..N {
            if i != c {
                let d = a[i][c];
                for k in c..a[i].len() {
                    a[i][k] -= d * a[c][k];
                }
            }
        }
    }
    Ok(a.into_iter().flat_map(|r| r.into_iter().skip(N)).collect())
}
pub fn validate_quad(quad: &[[f32; 2]; 4]) -> Result<()> {
    ensure!(
        quad.iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= 65536.),
        "perspective coordinate"
    );
    let mut signs = vec![];
    for i in 0..4 {
        let a = quad[i];
        let b = quad[(i + 1) % 4];
        let c = quad[(i + 2) % 4];
        let cross = f64::from(b[0] - a[0]) * f64::from(c[1] - b[1])
            - f64::from(b[1] - a[1]) * f64::from(c[0] - b[0]);
        ensure!(cross.abs() > 1e-6, "degenerate perspective quad");
        signs.push(cross > 0.);
    }
    ensure!(
        signs.iter().all(|v| *v == signs[0]),
        "perspective quad must be convex and ordered"
    );
    Ok(())
}
/// Inverse projective map from a convex destination quad to the unit square.
/// This constant-size geometry operation performs no pixel allocation or
/// resampling; retained input coverage can share it with image transforms.
pub fn inverse_quad_transform(quad: [[f32; 2]; 4]) -> Result<[f64; 9]> {
    ensure!(
        quad.iter()
            .flatten()
            .all(|value| value.is_finite() && value.abs() <= 1.0e12),
        "projective inverse coordinate bounds"
    );
    let mut rows = vec![];
    for ([s, t], [x, y]) in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
        .into_iter()
        .zip(quad.map(|p| p.map(f64::from)))
    {
        rows.push(vec![s, t, 1., 0., 0., 0., -x * s, -x * t, x]);
        rows.push(vec![0., 0., 0., s, t, 1., -y * s, -y * t, y]);
    }
    let h = solve::<8>(rows)?;
    let m = solve::<3>(vec![
        vec![h[0], h[1], h[2], 1., 0., 0.],
        vec![h[3], h[4], h[5], 0., 1., 0.],
        vec![h[6], h[7], 1., 0., 0., 1.],
    ])?;
    Ok(m.try_into().unwrap())
}
impl ImageSurface {
    pub fn perspective(&self, quad: [[f32; 2]; 4], check: &dyn Fn() -> Result<()>) -> Result<Self> {
        self.perspective_into(quad, [self.width, self.height], check)
    }

    pub(crate) fn perspective_into(
        &self,
        quad: [[f32; 2]; 4],
        [width, height]: [u32; 2],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        self.validate()?;
        validate_quad(&quad)?;
        ensure!(
            u64::from(width) * u64::from(height) <= crate::effects::MAX_EFFECT_PIXELS,
            "perspective pixel budget"
        );
        let m = inverse_quad_transform(quad)?;
        let mut out = Self::filled(width, height, [0; 4])?;
        for y in 0..height {
            check()?;
            for x in 0..width {
                let px = f64::from(x) + 0.5;
                let py = f64::from(y) + 0.5;
                let d = m[6] * px + m[7] * py + m[8];
                if d.abs() < 1e-12 {
                    continue;
                }
                let u = (m[0] * px + m[1] * py + m[2]) / d;
                let v = (m[3] * px + m[4] * py + m[5]) / d;
                if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                    continue;
                }
                let at = ((y * width + x) * 4) as usize;
                self.sample_projected(u,v,&mut out.rgba[at..at+4]);
            }
        }
        Ok(out)
    }
    /// Sample normalized coordinates in premultiplied space, clamping edges.
    pub(crate) fn sample_projected(&self, u: f64, v: f64, dst: &mut [u8]) {
        let sx = u * f64::from(self.width) - 0.5;
        let sy = v * f64::from(self.height) - 0.5;
        let x0 = sx.floor();
        let y0 = sy.floor();
        let tx = sx - x0;
        let ty = sy - y0;
        let mut sum = [0.; 4];
        for (dy, wy) in [(0, 1. - ty), (1, ty)] {
            for (dx, wx) in [(0, 1. - tx), (1, tx)] {
                let xx = (x0 as i64 + dx).clamp(0, i64::from(self.width) - 1) as u32;
                let yy = (y0 as i64 + dy).clamp(0, i64::from(self.height) - 1) as u32;
                let at = ((yy * self.width + xx) * 4) as usize;
                let p = &self.rgba[at..at + 4];
                let a = f64::from(p[3]) / 255.;
                for c in 0..3 {
                    sum[c] += f64::from(p[c]) * a * wx * wy;
                }
                sum[3] += f64::from(p[3]) * wx * wy;
            }
        }
        dst[3] = sum[3].round().clamp(0., 255.) as u8;
        for c in 0..3 {
            dst[c] = if sum[3] > 0. {
                (sum[c] * 255. / sum[3]).round().clamp(0., 255.) as u8
            } else {
                0
            };
        }
    }
}

/// Perspective copy of a source rectangle onto a destination quad, composited
/// over the destination (layerExPerspective `perspectiveCopy`). The model is
/// AGG 2.3's `trans_perspective` + `span_image_filter_rgba_2x2` with a Hermite
/// kernel over a `pixfmt_bgra32_pre` destination: the source bytes are
/// filtered as stored, colour is clamped to alpha after filtering, samples
/// outside the source image are transparent black, and the quad's coverage
/// scales the premultiplied-style blend `d = s·c + d·(1 − a·c)`. Coverage
/// comes from the shared antialiased rasterizer, not AGG's cell rasterizer.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerspectiveCopy {
    /// Source left, top, width, height.
    pub source: [f64; 4],
    /// Destination top-left, top-right, bottom-right, bottom-left.
    pub quad: [[f64; 2]; 4],
}
/// Rectangle-to-quad homography, row-major 3x3; None when degenerate.
pub(crate) fn rect_to_quad(rect: [f64; 4], quad: [[f64; 2]; 4]) -> Option<[f64; 9]> {
    let [x1, y1, x2, y2] = rect;
    let mut rows = vec![];
    for ([s, t], [x, y]) in [[x1, y1], [x2, y1], [x2, y2], [x1, y2]].into_iter().zip(quad) {
        rows.push(vec![s, t, 1., 0., 0., 0., -x * s, -x * t, x]);
        rows.push(vec![0., 0., 0., s, t, 1., -y * s, -y * t, y]);
    }
    let h = solve::<8>(rows).ok()?;
    let m = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], 1.];
    m.iter().all(|v| v.is_finite()).then_some(m)
}
fn invert3(m: [f64; 9]) -> Option<[f64; 9]> {
    let r = solve::<3>(vec![
        vec![m[0], m[1], m[2], 1., 0., 0.],
        vec![m[3], m[4], m[5], 0., 1., 0.],
        vec![m[6], m[7], m[8], 0., 0., 1.],
    ])
    .ok()?;
    r.try_into().ok()
}
/// AGG `image_filter_hermite` LUT for the 2x2 filter: 14-bit weights at
/// 1/256 subpixel steps, index 0..512 covering positions -1..1.
fn hermite_lut() -> [i32; 512] {
    let mut lut = [0; 512];
    for (i, w) in lut.iter_mut().enumerate() {
        let x = ((i as f64) - 256.).abs() / 256.;
        let v = (2. * x - 3.) * x * x + 1.;
        *w = (v * 16384.).round() as i32;
    }
    lut
}
impl PerspectiveCopy {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.source.iter().all(|v| v.is_finite() && v.abs() <= 1_000_000.)
                && self.quad.iter().flatten().all(|v| v.is_finite() && v.abs() <= 1_000_000.),
            "perspective copy coordinate"
        );
        Ok(())
    }
    pub fn apply(
        &self,
        destination: &ImageSurface,
        source: &ImageSurface,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<ImageSurface> {
        destination.validate()?;
        source.validate()?;
        self.validate()?;
        let mut out = destination.clone();
        let [l, t, w, h] = self.source;
        // An invalid transform draws nothing, as in the native.
        let Some(forward) = rect_to_quad([l, t, l + w, t + h], self.quad) else {
            return Ok(out);
        };
        let Some(inverse) = invert3(forward) else {
            return Ok(out);
        };
        let (dw, dh) = (destination.width, destination.height);
        let mut mask = tiny_skia::Mask::new(dw, dh).ok_or_else(|| anyhow::anyhow!("perspective mask"))?;
        let mut b = tiny_skia::PathBuilder::new();
        b.move_to(self.quad[0][0] as f32, self.quad[0][1] as f32);
        for p in &self.quad[1..] {
            b.line_to(p[0] as f32, p[1] as f32);
        }
        b.close();
        let Some(path) = b.finish() else { return Ok(out) };
        mask.fill_path(&path, tiny_skia::FillRule::Winding, true, tiny_skia::Transform::identity());
        let lut = hermite_lut();
        let (sw, sh) = (source.width as i64, source.height as i64);
        let pixel = |x: i64, y: i64| -> [i32; 4] {
            if x < 0 || y < 0 || x >= sw || y >= sh {
                return [0; 4];
            }
            let at = ((y * sw + x) * 4) as usize;
            [0, 1, 2, 3].map(|c| i32::from(source.rgba[at + c]))
        };
        for y in 0..dh {
            check()?;
            for x in 0..dw {
                let cover = i32::from(mask.data()[(y * dw + x) as usize]);
                if cover == 0 {
                    continue;
                }
                let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let d = inverse[6] * px + inverse[7] * py + inverse[8];
                if d.abs() < 1e-12 {
                    continue;
                }
                let sx = (inverse[0] * px + inverse[1] * py + inverse[2]) / d;
                let sy = (inverse[3] * px + inverse[4] * py + inverse[5]) / d;
                if !sx.is_finite() || !sy.is_finite() || sx.abs() > 1e9 || sy.abs() > 1e9 {
                    continue;
                }
                let ix = (sx * 256.).round() as i64 - 128;
                let iy = (sy * 256.).round() as i64 - 128;
                let (xl, yl) = (ix >> 8, iy >> 8);
                let (xh, yh) = ((ix & 255) as usize, (iy & 255) as usize);
                let mut fg = [8192i32; 4];
                for (dx, dy, wx, wy) in [
                    (0, 0, lut[xh + 256], lut[yh + 256]),
                    (1, 0, lut[xh], lut[yh + 256]),
                    (1, 1, lut[xh], lut[yh]),
                    (0, 1, lut[xh + 256], lut[yh]),
                ] {
                    let weight = (wx * wy + 8192) >> 14;
                    let p = pixel(xl + dx, yl + dy);
                    for c in 0..4 {
                        fg[c] += weight * p[c];
                    }
                }
                let mut s = fg.map(|v| (v >> 14).max(0));
                s[3] = s[3].min(255);
                for c in 0..3 {
                    s[c] = s[c].min(s[3]);
                }
                if s[3] == 0 {
                    continue;
                }
                let at = ((y * dw + x) * 4) as usize;
                let p = &mut out.rgba[at..at + 4];
                if s[3] == 255 && cover == 255 {
                    for c in 0..4 {
                        p[c] = s[c] as u8;
                    }
                    continue;
                }
                let alpha = (s[3] * (cover + 1)) >> 8;
                if alpha == 255 {
                    for c in 0..4 {
                        p[c] = s[c] as u8;
                    }
                    continue;
                }
                let inv = 255 - alpha;
                let k = cover + 1;
                for c in 0..3 {
                    p[c] = ((i32::from(p[c]) * inv + s[c] * k) >> 8).clamp(0, 255) as u8;
                }
                p[3] = (255 - ((inv * (255 - i32::from(p[3]))) >> 8)).clamp(0, 255) as u8;
            }
        }
        Ok(out)
    }
}
#[cfg(test)]
mod perspective_copy_tests {
    use super::*;
    #[test]
    fn identity_quad_copies_opaque_pixels_and_keeps_outside() {
        let src = ImageSurface {
            width: 4,
            height: 4,
            rgba: (0..16).flat_map(|i| [i as u8 * 10, 0, 0, 255]).collect(),
        };
        let dst = ImageSurface::filled(6, 6, [0, 0, 9, 255]).unwrap();
        let spec = PerspectiveCopy {
            source: [0., 0., 4., 4.],
            quad: [[1., 1.], [5., 1.], [5., 5.], [1., 5.]],
        };
        let out = spec.apply(&dst, &src, &|| Ok(())).unwrap();
        // Interior pixel (2,2) maps to source pixel (1,1) exactly.
        assert_eq!(&out.rgba[(2 * 6 + 2) * 4..][..4], &[50, 0, 0, 255]);
        assert_eq!(&out.rgba[..4], &[0, 0, 9, 255]);
        // Degenerate source rectangles draw nothing.
        let flat = PerspectiveCopy { source: [0., 0., 0., 4.], ..spec };
        assert_eq!(flat.apply(&dst, &src, &|| Ok(())).unwrap().rgba, dst.rgba);
    }
}
