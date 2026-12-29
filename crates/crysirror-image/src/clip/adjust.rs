// SPDX-License-Identifier: MPL-2.0
//! FilterLayerInfo and glow modes from the pinned clipparse clipcomposite.cpp.
use super::*;

pub(super) fn glow(dst: &mut [u8], src: &[u8], alpha: u32, dodge: bool) {
    let sa = alpha as f64 / 255.;
    let da = dst[3] as f64 / 255.;
    let out = sa + da * (1. - sa);
    if out == 0. {
        dst.fill(0);
        return;
    }
    for i in 0..3 {
        let b = dst[i] as f64 / 255.;
        let s = src[i] as f64 * sa / 255.;
        let g = if !dodge {
            (b + s).min(1.)
        } else if s >= 1. {
            1.
        } else {
            (b / (1. - s)).min(1.)
        };
        dst[i] = (((1. - da) * s + da * g) * 255. / out).round() as u8;
    }
    dst[3] = (out * 255.).round() as u8;
}

fn hue(p: &mut [u8], degrees: i32) {
    let [r, g, b] = [p[0], p[1], p[2]].map(f64::from);
    let min = r.min(g).min(b);
    let max = r.max(g).max(b);
    let delta = max - min;
    if delta == 0. {
        return;
    }
    let sector = if max == r {
        (g - b) / delta
    } else if max == g {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    };
    let h = (sector + f64::from(degrees) / 60.).rem_euclid(6.);
    let x = min + delta * (1. - (h.rem_euclid(2.) - 1.).abs());
    let rgb = match h as u8 {
        0 => [max, x, min],
        1 => [x, max, min],
        2 => [min, max, x],
        3 => [min, x, max],
        4 => [x, min, max],
        _ => [max, min, x],
    };
    p[..3].copy_from_slice(&rgb.map(|v| v.round() as u8));
}

// The points are Bezier controls, not samples. Walk the same increasing
// parameter grid as clipparse without retaining all 20,001 samples.
fn curve(payload: &[u8], check: &dyn Fn() -> Result<()>) -> Result<[u8; 256]> {
    let count = u16::from_be_bytes(slice(payload, 0, 2)?.try_into()?) as usize;
    ensure!((2..=64).contains(&count), "CLIP tone curve control count");
    let mut coeff = 1.;
    let mut points = Vec::with_capacity(count);
    for (i, p) in slice(payload, 2, count * 4)?.chunks_exact(4).enumerate() {
        if i > 0 {
            coeff *= (count - i) as f64 / i as f64;
        }
        points.push((
            coeff,
            f64::from(u16::from_be_bytes([p[0], p[1]])) / 257.,
            f64::from(u16::from_be_bytes([p[2], p[3]])) / 257.,
        ));
    }
    let mut lut = [0; 256];
    let (_, mut x0, mut y0) = points[0];
    let mut v = 0;
    for k in 1..=20000 {
        if k % 512 == 0 {
            check()?;
        }
        let t = k as f64 / 20000.;
        let (mut x, mut y) = (0., 0.);
        for (i, &(c, a, b)) in points.iter().enumerate() {
            let weight = c * (1. - t).powi((count - i - 1) as i32) * t.powi(i as i32);
            x += weight * a;
            y += weight * b;
        }
        while v < 256 && (v as f64 <= x || k == 20000) {
            let u = if x > x0 {
                ((v as f64 - x0) / (x - x0)).clamp(0., 1.)
            } else {
                0.
            };
            lut[v] = (y0 + u * (y - y0)).round() as u8;
            v += 1;
        }
        (x0, y0) = (x, y);
    }
    Ok(lut)
}

// Contrast, HSL, levels and tonal weights approximate CSP. Keep the
// measured hue rotation and channel threshold, including their rounding.
fn lightness(p: &mut [u8], saturation: i32, value: i32) {
    let s = f64::from(saturation.clamp(-100, 100)) / 100.;
    let v = f64::from(value.clamp(-100, 100)) / 100.;
    let lo = f64::from(*p[..3].iter().min().unwrap());
    let hi = f64::from(*p[..3].iter().max().unwrap());
    let mid = (lo + hi) / 2.;
    let scale = if hi == lo || s <= 0. {
        1. + s
    } else {
        1. + s * (2. * mid.min(255. - mid) / (hi - lo) - 1.)
    };
    for c in &mut p[..3] {
        let x = (f64::from(*c) - mid) * scale + mid;
        *c = (x * (1. - v.abs()) + 255. * v.max(0.)).round() as u8;
    }
}
fn luminance(p: &[u8]) -> f64 {
    (299. * f64::from(p[0]) + 587. * f64::from(p[1]) + 114. * f64::from(p[2])) / 1000.
}
fn levels(data: &[u8]) -> Result<[u8; 256]> {
    let param = |i| word(data, i).map(f64::from);
    let (black, mid, white, low, high) = (param(0)?, param(4)?, param(8)?, param(12)?, param(16)?);
    ensure!(
        black < white && white <= 65535. && low <= 65535. && high <= 65535.,
        "invalid CLIP levels"
    );
    let scale = if white.max(high) > 255. { 257. } else { 1. };
    let exponent = 0.5f64.ln() / ((mid - black) / (white - black)).clamp(0.001, 0.999).ln();
    Ok(std::array::from_fn(|i| {
        let x = ((i as f64 * scale - black) / (white - black)).clamp(0., 1.);
        ((low + (high - low) * x.powf(exponent)) / scale).round() as u8
    }))
}
fn gradient(data: &[u8]) -> Result<[[u8; 3]; 256]> {
    // Accept the sampled RGB lookup table or ordered integer stops.
    if data.len() == 768 {
        return Ok(std::array::from_fn(|i| {
            [data[i * 3], data[i * 3 + 1], data[i * 3 + 2]]
        }));
    }
    let count = word(data, 0)? as usize;
    ensure!(
        (2..=4096).contains(&count) && data.len() == 4 + 16 * count,
        "unsupported CLIP gradient stop layout"
    );
    let mut stops = Vec::with_capacity(count);
    for stop in data[4..].chunks_exact(16) {
        let x = word(stop, 0)?;
        ensure!(
            x <= 65535 && stops.last().is_none_or(|&(prev, _)| prev <= x),
            "CLIP stop position"
        );
        let rgb = [word(stop, 4)?, word(stop, 8)?, word(stop, 12)?];
        ensure!(rgb.iter().all(|&v| v <= 65535), "CLIP stop color");
        stops.push((x, rgb));
    }
    let xmax = match stops[count - 1].0 {
        0..=100 => 100,
        101..=255 => 255,
        _ => 65535,
    };
    let scale = if stops.iter().any(|s| s.1.iter().any(|&v| v > 255)) {
        257.
    } else {
        1.
    };
    Ok(std::array::from_fn(|i| {
        let x = i as f64 * f64::from(xmax) / 255.;
        let j = stops.partition_point(|s| f64::from(s.0) <= x);
        let (a, c) = stops[j.saturating_sub(1)];
        let (b, d) = stops[j.min(count - 1)];
        let t = if a == b {
            0.
        } else {
            (x - f64::from(a)) / f64::from(b - a)
        };
        std::array::from_fn(|k| {
            ((f64::from(c[k]) * (1. - t) + f64::from(d[k]) * t) / scale).round() as u8
        })
    }))
}
pub(super) fn apply(blob: &[u8], rgba: &mut [u8], check: &dyn Fn() -> Result<()>) -> Result<()> {
    let kind = word(blob, 0)?;
    let data = slice(blob, 8, word(blob, 4)? as usize)?;
    let param = |i| word(data, i).map(|v| v as i32);
    let mut visit = |f: &mut dyn FnMut(&mut [u8])| -> Result<()> {
        for row in rgba.chunks_mut(65536) {
            check()?;
            for p in row.chunks_exact_mut(4) {
                f(p);
            }
        }
        Ok(())
    };
    let table: [u8; 256] = match kind {
        1 => {
            let brightness = f64::from(param(0)?);
            let c = if data.len() >= 8 {
                f64::from(param(4)?.clamp(-100, 100)) / 100.
            } else {
                0.
            };
            let slope = if c > 0. {
                1. / (1. - c).max(0.001)
            } else {
                1. + c
            };
            std::array::from_fn(|i| ((i as f64 - 127.5) * slope + 127.5 + brightness).round() as u8)
        }
        2 | 3 => {
            let step = if kind == 2 { 20 } else { 130 };
            let lookup = |block: &[u8]| {
                if kind == 2 {
                    levels(block)
                } else {
                    curve(block, check)
                }
            };
            let master = lookup(data)?;
            let mut rgb = [master; 3];
            if data.len() >= 4 * step {
                for (i, tab) in rgb.iter_mut().enumerate() {
                    let block = &data[(i + 1) * step..(i + 2) * step];
                    if block.iter().any(|&b| b != 0) {
                        let channel = lookup(block)?;
                        *tab = channel.map(|v| master[v as usize]);
                    }
                }
            }
            return visit(&mut |p| {
                for i in 0..3 {
                    p[i] = rgb[i][p[i] as usize]
                }
            });
        }
        4 => {
            let (h, s, v) = (param(0)?, param(4)?, param(8)?);
            return visit(&mut |p| {
                hue(p, h);
                lightness(p, s, v);
            });
        }
        5 => {
            ensure!(data.len() >= 12, "truncated CLIP color balance");
            let mut shifts = [[0.; 3]; 3];
            for (i, v) in shifts.iter_mut().enumerate() {
                for (c, b) in v.iter_mut().enumerate() {
                    *b = f64::from(
                        param(if data.len() >= 36 {
                            i * 12 + c * 4
                        } else {
                            c * 4
                        })?
                        .clamp(-100, 100),
                    );
                }
            }
            let preserve = data.len() >= 40 && param(36)? != 0;
            return visit(&mut |p| {
                let y = luminance(p);
                let x = y / 127.5 - 1.;
                let weights = [(-x).max(0.), 1. - x.abs(), x.max(0.)];
                for c in 0..3 {
                    let d = (0..3).map(|i| weights[i] * shifts[i][c]).sum::<f64>();
                    p[c] = (f64::from(p[c]) + d).round() as u8;
                }
                if preserve {
                    let d = y - luminance(p);
                    for c in &mut p[..3] {
                        *c = (f64::from(*c) + d).round() as u8;
                    }
                }
            });
        }
        6 => std::array::from_fn(|i| 255 - i as u8),
        7 => {
            let n = param(0)?;
            ensure!((2..=256).contains(&n), "CLIP posterize levels");
            let steps = f64::from(n - 1);
            std::array::from_fn(|i| {
                ((i as f64 * steps / 255.).round() * 255. / steps).round() as u8
            })
        }
        8 => {
            let cutoff = param(0)?;
            std::array::from_fn(|i| if i as i32 >= cutoff { 255 } else { 0 })
        }
        9 => {
            let colors = gradient(data)?;
            return visit(&mut |p| {
                let i = luminance(p).round() as usize;
                p[..3].copy_from_slice(&colors[i]);
            });
        }
        _ => bail!("unsupported CLIP filter {kind}"),
    };
    visit(&mut |p| {
        for c in &mut p[..3] {
            *c = table[*c as usize];
        }
    })
}

#[test]
fn posterize_and_balance_preserve_coverage() -> Result<()> {
    let mut p = [127, 128, 4, 83];
    let blob = |values: &[u32]| {
        values
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<_>>()
    };
    apply(&blob(&[7, 4, 2]), &mut p, &|| Ok(()))?;
    assert_eq!(p, [0, 255, 0, 83]);
    apply(&blob(&[5, 12, 4, 0, 1]), &mut p, &|| Ok(()))?;
    assert_eq!(p, [4, 255, 1, 83]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glow_uses_premultiplied_source_and_filters_leave_alpha_intact() -> Result<()> {
        let mut p = [128, 32, 0, 255];
        glow(&mut p, &[255, 0, 0, 128], 128, false);
        assert_eq!(p, [255, 32, 0, 255]);
        glow(&mut p, &[0, 255, 0, 128], 128, true);
        assert_eq!(p, [255, 64, 0, 255]);
        let mut p = [255, 0, 0, 73];
        apply(
            &[
                0, 0, 0, 4, 0, 0, 0, 12, 0, 0, 0, 120, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            &mut p,
            &|| Ok(()),
        )?;
        assert_eq!(p, [0, 255, 0, 73]);
        apply(
            &[
                0, 0, 0, 3, 0, 0, 0, 10, 0, 2, 0, 0, 255, 255, 255, 255, 0, 0,
            ],
            &mut p,
            &|| Ok(()),
        )?;
        assert_eq!(p, [255, 0, 255, 73]);
        assert!(apply(&[0, 0, 0, 3, 0, 0, 0, 10], &mut p, &|| Ok(())).is_err());
        Ok(())
    }
}
