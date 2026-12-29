// SPDX-License-Identifier: MPL-2.0
//! CPU edits for bounded, straight-alpha RGBA images. Callers can batch
//! these without a renderer, window, script VM or native imaging library.
use super::*;
pub type Pixel = [u8; 4];
pub fn hsl([r, g, b]: [u8; 3]) -> [f64; 3] {
    let (h, s, l) = crate::cximage::rgb_to_hsl(r, g, b);
    [h, s, l].map(|x| f64::from(x) / 255.)
}
pub fn from_hsl([h, s, l]: [f64; 3]) -> [u8; 3] {
    let [h, s, l] = [h.rem_euclid(1.), s, l].map(|x| (x * 255.).round() as u8);
    crate::cximage::hsl_to_rgb(h, s, l).into()
}
pub fn yuv(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|n| f64::from(n) / 255.);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    [y, 0.492 * (b - y), 0.877 * (r - y)]
}
pub fn from_yuv([y, u, v]: [f64; 3]) -> [u8; 3] {
    let (b, r) = (y + u / 0.492, y + v / 0.877);
    [r, (y - 0.299 * r - 0.114 * b) / 0.587, b].map(|x| (x * 255.).round() as u8)
}
fn lum(p: &[u8]) -> u8 {
    ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2])) >> 8) as u8
}
fn get(s: &ImageSurface, x: i32, y: i32) -> Pixel {
    let x = x.clamp(0, s.width as i32 - 1) as usize;
    let y = y.clamp(0, s.height as i32 - 1) as usize;
    let at = (y * s.width as usize + x) * 4;
    s.rgba[at..at + 4].try_into().unwrap()
}
fn remap(
    s: &ImageSurface,
    [w, h]: [u32; 2],
    mut sample: impl FnMut(i32, i32) -> Pixel,
) -> Result<ImageSurface> {
    s.validate()?;
    let mut rgba = Vec::with_capacity(rgba_len(w, h)?);
    for y in 0..h {
        for x in 0..w {
            rgba.extend(sample(x as i32, y as i32));
        }
    }
    Ok(ImageSurface {
        width: w,
        height: h,
        rgba,
    })
}
pub fn extent(
    s: &ImageSurface,
    size: [u32; 2],
    [ox, oy]: [i32; 2],
    background: Pixel,
) -> Result<ImageSurface> {
    remap(s, size, |x, y| {
        let x = x.saturating_add(ox);
        let y = y.saturating_add(oy);
        if (0..s.width as i32).contains(&x) && (0..s.height as i32).contains(&y) {
            get(s, x, y)
        } else {
            background
        }
    })
}
pub fn chop(s: &ImageSurface, [x0, y0]: [u32; 2], [w, h]: [u32; 2]) -> Result<ImageSurface> {
    let w = w.min(s.width.saturating_sub(x0));
    let h = h.min(s.height.saturating_sub(y0));
    remap(s, [s.width - w, s.height - h], |x, y| {
        get(
            s,
            x + if x as u32 >= x0 { w as i32 } else { 0 },
            y + if y as u32 >= y0 { h as i32 } else { 0 },
        )
    })
}
pub fn tile(s: &ImageSurface, size: [u32; 2]) -> Result<ImageSurface> {
    remap(s, size, |x, y| {
        get(s, x % s.width as i32, y % s.height as i32)
    })
}
pub fn stereo(left: &ImageSurface, right: &ImageSurface) -> Result<ImageSurface> {
    right.validate()?;
    ensure!(
        (left.width, left.height) == (right.width, right.height),
        "stereo dimensions"
    );
    remap(left, [left.width, left.height], |x, y| {
        let a = get(left, x, y);
        let b = get(right, x, y);
        [lum(&a), lum(&b), lum(&b), a[3].max(b[3])]
    })
}
#[derive(Clone, Copy, Debug)]
pub enum Distort {
    Swirl(f32),
    Implode(f32),
    Wave(f32, f32),
    Shear(f32, f32),
    Spread(u32),
}
pub fn distort(s: &ImageSurface, mode: Distort, bg: Pixel) -> Result<ImageSurface> {
    use Distort::*;
    let (w, h) = (s.width as f32, s.height as f32);
    let (cx, cy) = ((w - 1.) / 2., (h - 1.) / 2.);
    let mut seed = 0x35ff42u32;
    let mut rnd = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f32 / u32::MAX as f32 - 0.5
    };
    if let Wave(_, l) = mode {
        ensure!(l.abs() > 1e-5, "zero wavelength");
    }
    let [ow, oh] = match mode {
        Wave(a, _) => [s.width, (h + 2. * a.abs().ceil()) as u32],
        Shear(a, b) => [
            (w + h * a.abs()).ceil() as u32,
            (h + w * b.abs()).ceil() as u32,
        ],
        _ => [s.width, s.height],
    };
    remap(s, [ow, oh], |x, y| {
        let dx = x as f32 - (ow as f32 - 1.) / 2.;
        let dy = y as f32 - (oh as f32 - 1.) / 2.;
        let r = (dx / w).hypot(dy / h) * 2.;
        let (u, v) = match mode {
            Swirl(d) if r < 1. => {
                let (sn, cs) = (d.to_radians() * (1. - r).powi(2)).sin_cos();
                (cs * dx + sn * dy * w / h, cs * dy - sn * dx * h / w)
            }
            Implode(f) if r > 0. && r < 1. => {
                let k = (r * std::f32::consts::FRAC_PI_2).sin().powf(-f);
                (dx * k, dy * k)
            }
            Wave(a, l) => (dx, dy - a * (x as f32 * std::f32::consts::TAU / l).sin()),
            Shear(a, b) => (dx - dy * a, dy - dx * b),
            Spread(n) => (dx + rnd() * 2. * n as f32, dy + rnd() * 2. * n as f32),
            _ => (dx, dy),
        };
        let (x, y) = ((u + cx).round() as i32, (v + cy).round() as i32);
        if (0..s.width as i32).contains(&x) && (0..s.height as i32).contains(&y)
            || matches!(mode, Spread(_))
        {
            get(s, x, y)
        } else {
            bg
        }
    })
}

#[derive(Clone, Copy, Debug)]
pub enum Local {
    Median,
    Oil,
    Threshold(f32),
    Edge,
    Emboss,
    Charcoal,
    Smooth,
    Shade(bool, f32, f32),
}
pub fn local(s: &ImageSurface, window: [u32; 2], mode: Local) -> Result<ImageSurface> {
    use Local::*;
    let [w, h] = window.map(|n| n.max(1));
    ensure!(
        w <= 127 && h <= 127 && (s.rgba.len() as u64 / 4) * u64::from(w * h) <= 256_000_000,
        "neighborhood limit"
    );
    let mut samples = Vec::new();
    remap(s, [s.width, s.height], |x, y| {
        let mut p = get(s, x, y);
        let light = |u, v| lum(&get(s, u, v)) as f32;
        match mode {
            Edge | Emboss | Charcoal | Shade(..) => {
                let rx = (w as i32 / 2).max(1);
                let ry = (h as i32 / 2).max(1);
                let dx = light(x + rx, y) - light(x - rx, y);
                let dy = light(x, y + ry) - light(x, y - ry);
                let gray = match mode {
                    Emboss => 128. + (dx + dy) / 2.,
                    Charcoal => 255. - dx.hypot(dy),
                    Shade(color, az, el) => {
                        let (sa, ca) = az.to_radians().sin_cos();
                        let (se, ce) = el.to_radians().sin_cos();
                        let z = 128.;
                        let k =
                            ((z * se - ce * (ca * dx + sa * dy)) / dx.hypot(dy).hypot(z)).max(0.);
                        if !color {
                            for v in &mut p[..3] {
                                *v = (*v as f32 * k).round() as u8;
                            }
                            return p;
                        }
                        k * 255.
                    }
                    _ => dx.hypot(dy),
                };
                p[..3].fill(gray.round() as u8);
            }
            _ => {
                samples.clear();
                let mut sum = [0u32; 3];
                let mut freq = [0u16; 32];
                let mut best = 0;
                for j in 0..h {
                    for i in 0..w {
                        let q = get(s, x + i as i32 - w as i32 / 2, y + j as i32 - h as i32 / 2);
                        match mode {
                            Median => samples.push(q),
                            Oil => {
                                let bin = (lum(&q) >> 3) as usize;
                                freq[bin] += 1;
                                if freq[bin] > best {
                                    best = freq[bin];
                                    p[..3].copy_from_slice(&q[..3]);
                                }
                            }
                            _ => {
                                for k in 0..3 {
                                    sum[k] += u32::from(q[k]);
                                }
                            }
                        }
                    }
                }
                for k in 0..3 {
                    let avg = sum[k] as f32 / (w * h) as f32;
                    p[k] = match mode {
                        Threshold(offset) => {
                            if p[k] as f32 > avg + offset {
                                255
                            } else {
                                0
                            }
                        }
                        Smooth => avg.round() as u8,
                        Median => {
                            let mid = samples.len() / 2;
                            samples.select_nth_unstable_by_key(mid, |q| q[k]).1[k]
                        }
                        _ => p[k],
                    };
                }
            }
        }
        p
    })
}

/// Apply a contrast curve to selected color planes using a precomputed LUT.
pub fn curve(s: &mut ImageSurface, channels: u8, f: impl Fn(f64) -> f64) {
    let table: [u8; 256] = std::array::from_fn(|i| (f(i as f64 / 255.) * 255.).round() as u8);
    for p in s.rgba.chunks_exact_mut(4) {
        for i in 0..4 {
            if channels & (1 << i) != 0 {
                p[i] = table[p[i] as usize]
            }
        }
    }
}
pub fn modulate(s: &mut ImageSurface, brightness: f64, saturation: f64, hue: f64) {
    for p in s.rgba.chunks_exact_mut(4) {
        let [h, s, l] = hsl([p[0], p[1], p[2]]);
        p[..3].copy_from_slice(&from_hsl([h + hue, s * saturation, l * brightness]));
    }
}
pub fn replace(s: &mut ImageSurface, key: Pixel, color: Pixel, tolerance: f32) {
    for p in s.rgba.chunks_exact_mut(4) {
        if distance(p, key) <= tolerance * tolerance {
            p.copy_from_slice(&color);
        }
    }
}
fn distance(a: &[u8], b: Pixel) -> f32 {
    (0..4).map(|i| (a[i] as f32 - b[i] as f32).powi(2)).sum()
}
pub fn flood_alpha(
    s: &mut ImageSurface,
    [x, y]: [u32; 2],
    key: Pixel,
    alpha: u8,
    invert: bool,
    tolerance: f32,
) -> Result<()> {
    s.validate()?;
    ensure!(x < s.width && y < s.height, "flood origin");
    let mut seen = vec![false; s.rgba.len() / 4];
    let width = s.width as usize;
    let mut stack = vec![(y * s.width + x) as usize];
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let p = &mut s.rgba[4 * i..4 * i + 4];
        if (distance(p, key) <= tolerance * tolerance) == invert {
            continue;
        }
        p[3] = alpha;
        if i % width != 0 {
            stack.push(i - 1);
        }
        if (i + 1) % width != 0 {
            stack.push(i + 1);
        }
        if i >= width {
            stack.push(i - width);
        }
        if i + width < seen.len() {
            stack.push(i + width);
        }
    }
    Ok(())
}
pub fn unsharp(s: &ImageSurface, radius: f32, amount: f32, threshold: f32) -> Result<ImageSurface> {
    let mut out = apply(s.clone(), Edit::Blur(radius))?;
    for (p, q) in out.rgba.iter_mut().zip(&s.rgba).enumerate() {
        let (blur, src) = q;
        let d = *src as f32 - *blur as f32;
        *blur = if p % 4 != 3 && d.abs() >= threshold {
            (*src as f32 + d * amount).round() as u8
        } else {
            *src
        };
    }
    Ok(out)
}
pub fn add_noise(s: &mut ImageSurface, kind: i64) -> Result<()> {
    ensure!((0..=6).contains(&kind), "noise distribution");
    let mut seed = 0x4970df2au32;
    let mut rnd = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed >> 8) as f64 + 1.) / 16777217.
    };
    for pixel in s.rgba.chunks_exact_mut(4) {
        for v in &mut pixel[..3] {
            let x = *v as f64;
            let u = rnd();
            let n = match kind {
                2 | 3 => {
                    let z = (-2. * u.ln()).sqrt() * (std::f64::consts::TAU * rnd()).cos();
                    x + z * if kind == 2 { 12. } else { x * 0.08 }
                }
                4 => {
                    if u < 0.025 {
                        0.
                    } else if u > 0.975 {
                        255.
                    } else {
                        x
                    }
                }
                5 => x - 8. * (u - 0.5).signum() * (1. - 2. * (u - 0.5).abs()).ln(),
                6 => {
                    let mut count = 0;
                    let mut prod = u;
                    let end = (-x / 8.).exp();
                    while prod > end && count < 128 {
                        count += 1;
                        prod *= rnd();
                    }
                    count as f64 * 8.
                }
                _ => x + 32. * (u - 0.5),
            };
            *v = n.round() as u8;
        }
    }
    Ok(())
}
/// Choose a palette from a bounded histogram, preserving opacity separately.
pub fn quantize(s: &mut ImageSurface, max: usize) -> Result<Vec<Pixel>> {
    ensure!((1..=65536).contains(&max), "palette limit");
    let mut bins = std::collections::BTreeMap::<u16, [u64; 4]>::new();
    for p in s.rgba.chunks_exact(4) {
        let k = (u16::from(p[0] >> 3) << 10) | (u16::from(p[1] >> 3) << 5) | u16::from(p[2] >> 3);
        let v = bins.entry(k).or_default();
        for i in 0..3 {
            v[i] += u64::from(p[i]);
        }
        v[3] += 1;
    }
    let mut entries = bins.into_values().collect::<Vec<_>>();
    entries.sort_unstable_by_key(|v| std::cmp::Reverse(v[3]));
    let palette = entries
        .into_iter()
        .take(max)
        .map(|v| {
            [
                (v[0] / v[3]) as u8,
                (v[1] / v[3]) as u8,
                (v[2] / v[3]) as u8,
                255,
            ]
        })
        .collect::<Vec<_>>();
    remap_palette(s, &palette)?;
    Ok(palette)
}
pub fn remap_palette(s: &mut ImageSurface, palette: &[Pixel]) -> Result<()> {
    ensure!(
        !palette.is_empty() && palette.len() <= 65536,
        "empty or oversized palette"
    );
    let mut budget = 64usize << 20;
    let mut cache = std::collections::BTreeMap::new();
    for p in s.rgba.chunks_exact_mut(4) {
        let key = [p[0], p[1], p[2]];
        if cache.len() >= 262144 {
            cache.clear();
        }
        if !cache.contains_key(&key) {
            budget = budget
                .checked_sub(palette.len())
                .ok_or_else(|| anyhow::anyhow!("palette comparison limit"))?;
        }
        let q = cache.entry(key).or_insert_with(|| {
            *palette
                .iter()
                .min_by_key(|q| {
                    (0..3)
                        .map(|i| (p[i] as i32 - q[i] as i32).pow(2))
                        .sum::<i32>()
                })
                .unwrap()
        });
        p[..3].copy_from_slice(&q[..3]);
    }
    Ok(())
}

pub fn bevel(s: &mut ImageSurface, [dx, dy]: [u32; 2], raised: bool) {
    for (i, p) in s.rgba.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32) % s.width, (i as u32) / s.width);
        let leading = x < dx || y < dy;
        if !leading && x < s.width.saturating_sub(dx) && y < s.height.saturating_sub(dy) {
            continue;
        }
        for c in &mut p[..3] {
            *c = if leading == raised {
                *c + (255 - *c) / 3
            } else {
                *c - *c / 3
            };
        }
    }
}
pub fn map_colors(s: &mut ImageSurface, from: &[Pixel], to: &[Pixel]) {
    let map = from
        .iter()
        .zip(to)
        .map(|(a, b)| (&a[..3], &b[..3]))
        .collect::<std::collections::BTreeMap<_, _>>();
    for p in s.rgba.chunks_exact_mut(4) {
        if let Some(color) = map.get(&p[..3]) {
            p[..3].copy_from_slice(color)
        }
    }
}

/// Apply a second image as a grayscale watermark. Cycle through RGB and
/// advance the destination bit plane on each wrap, preserving coverage.
pub fn watermark(dst: &mut ImageSurface, mark: &ImageSurface) -> Result<()> {
    dst.validate()?;
    mark.validate()?;
    ensure!(
        mark.rgba.len() <= dst.rgba.len(),
        "watermark exceeds image capacity"
    );
    let mut at = 0;
    let mut channel = 0;
    let mut plane = 0;
    for bit in (0..8).rev() {
        for p in mark.rgba.chunks_exact(4) {
            let sample = (lum(p) as u8 >> bit) & 1;
            let q = &mut dst.rgba[at + channel];
            *q = (*q & !(1 << plane)) | (sample << plane);
            at += 4;
            channel = (channel + 1) % 3;
            if at == dst.rgba.len() {
                at = 0;
                plane += 1;
            }
        }
    }
    Ok(())
}
