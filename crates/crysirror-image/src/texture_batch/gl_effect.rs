// SPDX-License-Identifier: MPL-2.0
//! Post-effect stages evaluated with the arithmetic of the wamsoft/krkrgles
//! 84b98bf21d8be6899c8a8abc4f4acd17f5688463 GLEffect.cpp shaders: highp
//! float fragment math, RGBA8 targets between passes, clamp-to-edge texel
//! fetches and the bottom-left fragment origin used by the noise hash.
use anyhow::{Context, Result, ensure};

/// Pointwise operations per fused pass (GLEFFECT_MAX_OPS).
pub const MAX_OPS: usize = 32;
/// Largest separable blur radius (GLEFFECT_MAX_BLUR).
pub const MAX_BLUR: usize = 64;
/// Operation codes at or above this value select an overcolor fill whose
/// mode is the code minus this base (GLEFFECT_OVERCOLOR_BASE).
pub const OVERCOLOR_BASE: i32 = 100;
pub const GRAYSCALE: i32 = 1;
pub const COLORIZE: i32 = 2;
pub const MODULATE: i32 = 3;
pub const NOISE: i32 = 4;
pub const WHITE_NOISE: i32 = 5;

pub enum Stage {
    /// Per-channel tables, already composed in command order.
    Lookup(Box<[[u8; 256]; 3]>),
    /// Up to [`MAX_OPS`] operation codes with their four parameters.
    Pointwise(Vec<(i32, [f32; 4])>),
    /// Horizontal then vertical weighted passes, repeated `iterations` times.
    Blur {
        weights: Vec<f32>,
        iterations: usize,
    },
}

/// TVPInitGammaAdjustTempData for one channel.
pub fn gamma_table(gamma: f64, floor: i32, ceil: i32) -> [u8; 256] {
    let gamma = if gamma <= 0. { 1. } else { gamma };
    let amp = f64::from(ceil) - f64::from(floor);
    let g = 1. / gamma;
    std::array::from_fn(|i| {
        let n = if i == 0 {
            (0. * amp + 0.5 + f64::from(floor)) as i32
        } else {
            (((i as f64 / 255.).ln() * g).exp() * amp + 0.5 + f64::from(floor)) as i32
        };
        n.clamp(0, 255) as u8
    })
}

/// LayerExImage::light brightness and contrast table.
pub fn light_table(brightness: i32, contrast: i32) -> [u8; 256] {
    let c = (100i32.wrapping_add(contrast)) as f32 / 100.;
    let b = brightness.wrapping_add(128);
    std::array::from_fn(|i| {
        let v = ((i as i32 - 128) as f32 * c + b as f32) as i32;
        v.clamp(0, 255) as u8
    })
}

/// Box weights for `radius`, clamped to `0..=MAX_BLUR`.
pub fn box_weights(radius: i32) -> Vec<f32> {
    let r = radius.clamp(0, MAX_BLUR as i32) as usize;
    vec![1. / (2 * r + 1) as f32; 2 * r + 1]
}

/// gen_convolve_matrix, trimmed to the centre `2 * MAX_BLUR + 1` taps and
/// renormalised when larger.
pub fn gaussian_weights(radius: f32) -> Result<Vec<f32>> {
    ensure!(radius.is_finite(), "non-finite blur radius");
    let std_dev = ((0.5 * f64::from(radius)).abs() as f32) + 0.25;
    let radius = std_dev * 2.;
    let length = (2. * (f64::from(radius) - 0.5).ceil() + 1.) as i64;
    let length = length.max(1);
    ensure!(length <= 1 << 24, "blur radius");
    let length = length as usize;
    let half = length / 2;
    let taps = half.min(MAX_BLUR);
    let variance = f64::from(2. * std_dev * std_dev);
    let edge = |i: usize| {
        let base = i as f32 - (half as f32).floor() - 0.5;
        let mut sum = 0f32;
        for j in 1..=50 {
            let x = f64::from(base) + 0.02 * f64::from(j);
            if x <= f64::from(radius) {
                sum += (-(x * x) / variance).exp() as f32;
            }
        }
        sum / 50.
    };
    let mut centre = 0f32;
    for j in 0..=50 {
        let x = 0.5 + 0.02 * f64::from(j);
        centre += (-(x * x) / variance).exp() as f32;
    }
    let centre = centre / 51.;
    let value = |i: usize| match i.cmp(&half) {
        std::cmp::Ordering::Equal => centre,
        std::cmp::Ordering::Greater => edge(i),
        std::cmp::Ordering::Less => edge(length - 1 - i),
    };
    let normalise = |m: &mut [f32]| {
        let mut sum = 0f32;
        for v in m.iter() {
            sum += *v;
        }
        for v in m.iter_mut() {
            *v /= sum;
        }
    };
    if half <= MAX_BLUR {
        let mut m: Vec<f32> = (0..length).map(value).collect();
        normalise(&mut m);
        return Ok(m);
    }
    // The plug-in normalises the whole matrix before trimming. Only the
    // centre taps are materialised; the second normalisation removes the
    // common scale.
    let start = half - taps;
    let mut m: Vec<f32> = (start..start + 2 * taps + 1).map(value).collect();
    normalise(&mut m);
    Ok(m)
}

fn fract(v: f32) -> f32 {
    v - v.floor()
}
fn hash12(p: [f32; 2]) -> f32 {
    let mut p3 = [fract(p[0] * 0.1031), fract(p[1] * 0.1031), fract(p[0] * 0.1031)];
    let d = p3[0] * (p3[1] + 33.33) + p3[1] * (p3[2] + 33.33) + p3[2] * (p3[0] + 33.33);
    for v in &mut p3 {
        *v += d;
    }
    fract((p3[0] + p3[1]) * p3[2])
}
fn hue2rgb(m1: f32, m2: f32, mut h: f32) -> f32 {
    if h < 0. {
        h += 1.
    }
    if h > 1. {
        h -= 1.
    }
    if h < 1. / 6. {
        return m1 + (m2 - m1) * 6. * h;
    }
    if h < 1. / 2. {
        return m2;
    }
    if h < 2. / 3. {
        return m1 + (m2 - m1) * (2. / 3. - h) * 6.;
    }
    m1
}
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 0. {
        return [l; 3];
    }
    let m2 = if l <= 0.5 { l * (1. + s) } else { l + s - l * s };
    let m1 = 2. * l - m2;
    [
        hue2rgb(m1, m2, h + 1. / 3.),
        hue2rgb(m1, m2, h),
        hue2rgb(m1, m2, h - 1. / 3.),
    ]
}
fn rgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let add = max + min;
    let l = add * 0.5;
    let (mut h, mut s) = (0., 0.);
    if delta > 0. {
        s = if l < 0.5 { delta / add } else { delta / (2. - add) };
        h = if r == max {
            (g - b) / delta
        } else if g == max {
            2. + (b - r) / delta
        } else {
            4. + (r - g) / delta
        };
        h /= 6.;
        if h < 0. {
            h += 1.
        }
    }
    [h, s, l]
}
fn mix(d: f32, s: f32, a: f32) -> f32 {
    d * (1. - a) + s * a
}
fn over(d: [f32; 3], s: [f32; 3], a: f32, mode: i32) -> [f32; 3] {
    let screen = |d: f32, s: f32| 1. - (1. - d) * (1. - s);
    let overlay = |a: f32, b: f32| {
        if a < 0.5 {
            a * b * 2.
        } else {
            1. - (1. - a) * (1. - b) * 2.
        }
    };
    let hard = |a: f32, b: f32| overlay(b, a);
    let soft = |a: f32, b: f32| {
        if b < 0.5 {
            2. * a * b + a * a * (1. - 2. * b)
        } else {
            a.sqrt() * (2. * b - 1.) + 2. * a * (1. - b)
        }
    };
    std::array::from_fn(|i| {
        let (d, s) = (d[i], s[i]);
        match mode {
            1 => s * a,
            3 => (d + s).min(1.),
            4 => (d + s - 1.).max(0.),
            5 => d * s,
            8 => (d / (1. - s)).min(1.),
            9 => d.min(s),
            10 => d.max(s),
            11 => screen(d, s),
            12 => (d * (1. - a) + s).min(1.),
            14 => mix(d, (d + s).min(1.), a),
            15 => mix(d, (d + s - 1.).max(0.), a),
            16 => mix(d, d * s, a),
            17 => mix(d, screen(d, s), a),
            18 => mix(d, overlay(d, s), a),
            19 => mix(d, hard(d, s), a),
            20 => mix(d, soft(d, s), a),
            21 => mix(d, (d / (1. - s)).min(1.), a),
            22 => (d / (1. - s * a)).min(1.),
            23 => mix(d, (1. - (1. - d) / s).max(0.), a),
            24 => mix(d, d.max(s), a),
            25 => mix(d, d.min(s), a),
            26 => mix(d, (d - s).abs(), a),
            27 => (d - s * a).abs(),
            28 => mix(d, d + s - 2. * s * d, a),
            _ => mix(d, s, a),
        }
    })
}
/// Float to UNORM8 conversion of a colour attachment write.
pub(super) fn unorm(v: f32) -> u8 {
    if v.is_nan() {
        return 0;
    }
    (v.clamp(0., 1.) * 255.).round() as u8
}
fn pointwise(c: &mut [f32; 4], ops: &[(i32, [f32; 4])], px: [f32; 2], seed: f32) {
    for &(op, p) in ops {
        let rgb = [c[0], c[1], c[2]];
        let next = if op >= OVERCOLOR_BASE {
            over(rgb, [p[0], p[1], p[2]], p[3], op - OVERCOLOR_BASE)
        } else {
            match op {
                GRAYSCALE => {
                    let s = rgb.map(|v| v * 255.);
                    let y = ((s[2] * 19. + s[1] * 183. + s[0] * 54.) / 256.).floor();
                    [y / 255.; 3]
                }
                COLORIZE => {
                    let hsl = rgb_to_hsl(rgb);
                    let t = hsl_to_rgb(p[0], p[1], hsl[2]);
                    std::array::from_fn(|i| mix(rgb[i], t[i], p[2]))
                }
                MODULATE => {
                    let [h, mut s, mut l] = rgb_to_hsl(rgb);
                    let h = fract(h + p[0]);
                    s += if p[1] > 0. { (1. - s) * p[1] } else { s * p[1] };
                    l += if p[2] > 0. { (1. - l) * p[2] } else { l * p[2] };
                    hsl_to_rgb(h, s, l)
                }
                NOISE => {
                    let lv = p[0] / 255.;
                    let at = |o: [f32; 2]| (hash12([px[0] + o[0], px[1] + o[1]]) - 0.5) * lv;
                    let n = [at([seed, 1.]), at([7., seed]), at([seed, seed + 3.])];
                    std::array::from_fn(|i| (rgb[i] + n[i]).clamp(0., 1.))
                }
                WHITE_NOISE => [(hash12([px[0] + seed, px[1] + seed]) * 255.).floor() / 255.; 3],
                _ => rgb,
            }
        };
        c[..3].copy_from_slice(&next);
    }
}

/// Run `stages` over an RGBA8 target with top-to-bottom rows. `seed` is the
/// adaptor's effect counter, `budget` counts written pixels.
pub fn apply(
    stages: &[Stage],
    [w, h]: [u32; 2],
    rgba: &mut Vec<u8>,
    seed: f32,
    budget: &mut u64,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let (wu, hu) = (w as usize, h as usize);
    ensure!(rgba.len() == wu * hu * 4, "effect target size");
    let mut spend = |passes: u64| -> Result<()> {
        *budget = budget
            .checked_sub(passes * (wu * hu) as u64)
            .context("effect pixel limit")?;
        Ok(())
    };
    for stage in stages {
        match stage {
            Stage::Lookup(t) => {
                spend(1)?;
                for row in rgba.chunks_exact_mut(wu * 4) {
                    check()?;
                    for p in row.chunks_exact_mut(4) {
                        for c in 0..3 {
                            p[c] = t[c][p[c] as usize];
                        }
                    }
                }
            }
            Stage::Pointwise(ops) => {
                ensure!(ops.len() <= MAX_OPS, "pointwise operation limit");
                spend(1)?;
                let (fw, fh) = (w as f32, h as f32);
                for (y, row) in rgba.chunks_exact_mut(wu * 4).enumerate() {
                    check()?;
                    // The capture texture's first row is the bottom fragment row.
                    let gy = (hu - 1 - y) as f32;
                    for (x, p) in row.chunks_exact_mut(4).enumerate() {
                        let px = [(x as f32 + 0.5) / fw * fw, (gy + 0.5) / fh * fh];
                        let mut c: [f32; 4] = std::array::from_fn(|i| f32::from(p[i]) / 255.);
                        pointwise(&mut c, ops, px, seed);
                        for i in 0..4 {
                            p[i] = unorm(c[i]);
                        }
                    }
                }
            }
            Stage::Blur {
                weights,
                iterations,
            } => {
                ensure!(
                    weights.len() % 2 == 1 && weights.len() <= 2 * MAX_BLUR + 1,
                    "blur weights"
                );
                let r = (weights.len() / 2) as isize;
                let iterations = (*iterations).max(1);
                let mut tmp = vec![0u8; rgba.len()];
                for _ in 0..iterations {
                    spend(2)?;
                    pass(rgba, &mut tmp, wu, hu, weights, r, true, check)?;
                    pass(&tmp, rgba, wu, hu, weights, r, false, check)?;
                }
            }
        }
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn pass(
    src: &[u8],
    dst: &mut [u8],
    w: usize,
    h: usize,
    weights: &[f32],
    r: isize,
    horizontal: bool,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    for y in 0..h {
        check()?;
        for x in 0..w {
            let mut sum = [0f32; 4];
            for i in -r..=r {
                let (sx, sy) = if horizontal {
                    ((x as isize + i).clamp(0, w as isize - 1) as usize, y)
                } else {
                    (x, (y as isize + i).clamp(0, h as isize - 1) as usize)
                };
                let at = (sy * w + sx) * 4;
                let k = weights[(i + r) as usize];
                for c in 0..4 {
                    sum[c] += f32::from(src[at + c]) / 255. * k;
                }
            }
            let at = (y * w + x) * 4;
            for c in 0..4 {
                dst[at + c] = unorm(sum[c]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tables_and_weights() -> Result<()> {
        let id = gamma_table(1., 0, 255);
        assert!(id.iter().enumerate().all(|(i, v)| usize::from(*v) == i));
        assert_eq!(light_table(0, 0)[200], 200);
        let g = gaussian_weights(1.)?;
        assert_eq!(g.len() % 2, 1);
        assert!((g.iter().sum::<f32>() - 1.).abs() < 1e-5);
        assert_eq!(gaussian_weights(1000.)?.len(), 2 * MAX_BLUR + 1);
        Ok(())
    }
    #[test]
    fn premultiplied_content_is_filtered_as_stored() -> Result<()> {
        let mut px = vec![128, 0, 0, 128];
        let stages = [Stage::Pointwise(vec![(GRAYSCALE, [0.; 4])])];
        apply(&stages, [1, 1], &mut px, 1., &mut 16, &|| Ok(()))?;
        // floor(128 * 54 / 256) = 27, alpha untouched.
        assert_eq!(px, [27, 27, 27, 128]);
        Ok(())
    }
    #[test]
    fn blur_clamps_to_edge() -> Result<()> {
        let mut px = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let stages = [Stage::Blur {
            weights: box_weights(1),
            iterations: 1,
        }];
        apply(&stages, [2, 1], &mut px, 0., &mut 16, &|| Ok(()))?;
        assert_eq!(px, [85, 85, 85, 255, 170, 170, 170, 255]);
        Ok(())
    }
}
