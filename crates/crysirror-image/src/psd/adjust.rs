// SPDX-License-Identifier: MPL-2.0
//! RGB composite fallback for PSDs without a merged preview. Adjustment
//! records are the 8BIM additional layer data used by libpsd (a2b1f666).
use super::*;
mod color;
mod fill;
mod lookup;
pub(super) mod style;

#[derive(Clone, Debug)]
pub(super) enum Adjustment {
    Invert,
    Lookup(std::sync::Arc<lookup::Cube>),
    Solid([u8; 3]),
    Pattern(pattern::Pattern),
    GradientFill(fill::Gradient),
    Selective(bool, [[i16; 4]; 9]),
    Gradient(Box<[[u8; 3]; 256]>, bool),
    Monochrome([f32; 6], Option<[u8; 3]>),
    Vibrance(f32, f32),
    Mixer([[i16; 5]; 3]),
    Hue {
        colorize: bool,
        settings: [i16; 3],
        bands: Box<[[i16; 7]; 6]>,
    },
    Balance(Box<[[u8; 256]; 3]>, bool),
    Threshold(u8),
    Posterize(u16),
    Levels(Box<[[u8; 256]; 3]>),
    Brightness(i16, i16),
}
impl Adjustment {
    pub(super) fn parse(key: &[u8; 4], body: &[u8]) -> Result<Option<Self>> {
        let mut c = Cursor::new(body, 0);
        Ok(Some(match key {
            b"GdFl" => {
                ensure!(c.u32()? == 16, "PSD gradient descriptor");
                Self::GradientFill(fill::Gradient::read(&descriptor(&mut c)?)?)
            }
            b"CgEd" => {
                if c.u32()? != 16 {
                    return Ok(None);
                }
                let d = descriptor(&mut c)?;
                let (Some(b), Some(k)) = (
                    d.get("Brgh").and_then(Item::int),
                    d.get("Cntr").and_then(Item::int),
                ) else {
                    return Ok(None);
                };
                if d.get("useLegacy").and_then(Item::boolean) == Some(true) {
                    Self::Brightness(b.clamp(-100, 100) as i16, k.clamp(-100, 100) as i16)
                } else {
                    // Bounded midtone S-curve, retaining black and white.
                    let gamma = 2f64.powf(-f64::from(b.clamp(-150, 150)) / 100.);
                    let slope = 2f64.powf(f64::from(k.clamp(-100, 100)) / 100.);
                    let lut = std::array::from_fn(|i| {
                        let x = (i as f64 / 255.).powf(gamma);
                        let y = x.powf(slope);
                        (255. * y / (y + (1. - x).powf(slope))).round() as u8
                    });
                    Self::Levels(Box::new([lut; 3]))
                }
            }
            b"PtFl" => {
                ensure!(c.u32()? == 16, "PSD pattern descriptor");
                Self::Pattern(pattern::Pattern::read(&descriptor(&mut c)?)?)
            }
            b"phfl" => return lookup::photo(&mut c),
            b"clrL" => return lookup::lookup(&mut c),
            b"expA" => return color::exposure(&mut c),
            b"blwh" | b"vibA" | b"SoCo" => return color::described(key, &mut c),
            b"selc" => return color::selective(&mut c),
            b"grdm" => return color::gradient(&mut c),
            b"nvrt" => Self::Invert,
            b"thrs" => Self::Threshold(u8::try_from(c.u16()?)?),
            b"post" => {
                let n = c.u16()?;
                ensure!((2..=255).contains(&n), "PSD posterize levels");
                Self::Posterize(n)
            }
            b"brit" => Self::Brightness(c.i16()?, c.i16()?),
            b"mixr" => {
                if c.u16()? != 1 {
                    return Ok(None);
                }
                let mono = c.u16()? != 0;
                let mut matrix = [[0i16; 5]; 3];
                for chan in matrix.iter_mut().take(if mono { 1 } else { 3 }) {
                    for n in chan {
                        *n = c.i16()?
                    }
                }
                if mono {
                    matrix = [matrix[0]; 3]
                }
                Self::Mixer(matrix)
            }
            b"curv" => {
                let mapped = c.u8()?;
                if mapped > 1 || !matches!(c.u16()?, 1 | 4) {
                    return Ok(None);
                }
                let mask = c.u32()?;
                if mask & !15 != 0 {
                    return Ok(None);
                }
                let mut curves = [std::array::from_fn::<_, 256, _>(|i| i as u8); 4];
                for (i, lut) in curves.iter_mut().enumerate() {
                    if mask & (1 << i) == 0 {
                        continue;
                    }
                    if mapped == 1 {
                        lut.copy_from_slice(c.take(256)?);
                        continue;
                    }
                    let n = c.u16()?;
                    if !(2..=256).contains(&n) {
                        return Ok(None);
                    }
                    let mut points = Vec::new();
                    for _ in 0..n {
                        let (y, x) = (c.u16()?, c.u16()?);
                        if x > 255 || y > 255 || points.last().is_some_and(|&(p, _)| p >= x) {
                            return Ok(None);
                        }
                        points.push((x, y));
                    }
                    *lut = curve_lut(&points);
                }
                let [master, r, g, b] = curves;
                Self::Levels(Box::new(
                    [r, g, b].map(|channel| channel.map(|v| master[v as usize])),
                ))
            }
            b"blnc" => {
                let mut shifts = [[0i16; 3]; 3];
                for v in shifts.iter_mut().flatten() {
                    *v = c.i16()?;
                }
                let keep = c.take(c.rest().min(2))?.iter().any(|v| *v != 0);
                let lut = std::array::from_fn(|i| {
                    std::array::from_fn(|x| {
                        let mut v = x as f32;
                        for (band, row) in shifts.iter().enumerate() {
                            let shift = row[i] as f32;
                            let mid = 0.667 * (1. - ((v - 127.) / 127.).powi(2));
                            let gain = match band {
                                0 if shift < 0. => 1.075 - 16. / (271. - v),
                                2 if shift > 0. => 1.075 - 16. / (16. + v),
                                _ => mid,
                            };
                            v = (v + (gain * shift).trunc()).clamp(0., 255.);
                        }
                        v as u8
                    })
                });
                Self::Balance(Box::new(lut), keep)
            }
            b"hue2" | b"hue " => {
                if c.u16()? != 2 {
                    return Ok(None);
                }
                let colorize = c.u8()? != 0;
                c.skip(1)?;
                let color = [c.i16()?, c.i16()?, c.i16()?];
                let master = [c.i16()?, c.i16()?, c.i16()?];
                let mut bands = [[0i16; 7]; 6];
                for band in &mut bands {
                    if c.rest() == 0 {
                        break;
                    }
                    for v in band {
                        *v = c.i16()?
                    }
                }
                Self::Hue {
                    colorize,
                    settings: if colorize { color } else { master },
                    bands: Box::new(bands),
                }
            }
            b"levl" => {
                ensure!(c.u16()? == 2, "PSD levels version");
                let mut curve = || -> Result<[u8; 256]> {
                    let (lo, hi, out_lo, out_hi, gamma) =
                        (c.u16()?, c.u16()?, c.u16()?, c.u16()?, c.u16()?);
                    ensure!(
                        lo < hi && hi <= 255 && out_lo <= 255 && out_hi <= 255 && gamma > 0,
                        "PSD levels parameters"
                    );
                    Ok(std::array::from_fn(|i| {
                        let t = ((i as f64 - lo as f64) / (hi - lo) as f64)
                            .clamp(0., 1.)
                            .powf(100. / gamma as f64);
                        (out_lo as f64 + t * (out_hi as f64 - out_lo as f64)).round() as u8
                    }))
                };
                let master = curve()?;
                let channels = [curve()?, curve()?, curve()?];
                Self::Levels(Box::new(
                    channels.map(|table| table.map(|i| master[i as usize])),
                ))
            }
            _ => return Ok(None),
        }))
    }
    fn apply(&self, rgb: [u8; 3]) -> [u8; 3] {
        match self {
            Self::Pattern(_) | Self::GradientFill(_) => unreachable!("spatial fill"),
            Self::Solid(rgb) => *rgb,
            Self::Lookup(cube) => cube.apply(rgb),
            Self::Monochrome(weights, tint) => color::monochrome(rgb, *weights, *tint),
            Self::Vibrance(v, s) => color::vibrance(rgb, *v, *s),
            Self::Selective(abs, plates) => color::correct(rgb, *abs, plates),
            Self::Gradient(table, _) => {
                let [r, g, b] = rgb.map(usize::from);
                table[(77 * r + 151 * g + 28 * b) >> 8]
            }
            Self::Mixer(rows) => rows.map(|row| {
                let sum = row
                    .iter()
                    .zip(rgb)
                    .map(|(&scale, v)| i32::from(scale) * i32::from(v))
                    .sum::<i32>();
                ((sum + i32::from(row[4]) * 255) / 100).clamp(0, 255) as u8
            }),
            Self::Balance(t, keep) => {
                let v = std::array::from_fn(|i| t[i][rgb[i] as usize]);
                if *keep {
                    crate::layer_blend::color(BlendMode::Color, rgb, v)
                } else {
                    v
                }
            }
            Self::Hue {
                colorize,
                settings,
                bands,
            } => {
                let (h, s, l) = crate::cximage::rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
                let angle = h as f32 * 360. / 255.;
                let [mut hue, mut saturation, mut lightness] = settings.map(f32::from);
                if !*colorize {
                    for band in bands.iter() {
                        let [lo, start, end, hi, dh, ds, dl] = band.map(f32::from);
                        let rel = |x: f32| (x - lo).rem_euclid(360.);
                        let (x, a, b, c) = (rel(angle), rel(start), rel(end), rel(hi));
                        if c == 0. || x > c {
                            continue;
                        }
                        let weight = if x < a {
                            x / a
                        } else if x <= b {
                            1.
                        } else {
                            (c - x) / (c - b)
                        };
                        hue += dh * weight;
                        saturation += ds * weight;
                        lightness += dl * weight;
                    }
                    hue += angle;
                    saturation = (s as f32 / 255.) * (100. + saturation);
                }
                let l = l as f32;
                let l = l + lightness * (if lightness < 0. { l } else { 255. - l }) / 100.;
                let (r, g, b) = crate::cximage::hsl_to_rgb(
                    (hue.rem_euclid(360.) * 255. / 360.).round() as u8,
                    (saturation * 2.55).round() as u8,
                    l.round() as u8,
                );
                [r, g, b]
            }
            Self::Invert => rgb.map(|v| 255 - v),
            Self::Threshold(n) => {
                let [r, g, b] = rgb.map(u32::from);
                [if (299 * r + 587 * g + 114 * b + 500) / 1000 >= u32::from(*n) {
                    255
                } else {
                    0
                }; 3]
            }
            Self::Posterize(n) => rgb.map(|v| {
                let steps = u32::from(n - 1);
                (((u32::from(v) * steps + 127) / 255 * 255 + steps / 2) / steps) as u8
            }),
            Self::Levels(t) => std::array::from_fn(|i| t[i][rgb[i] as usize]),
            Self::Brightness(b, c) => {
                let slope = ((1. + f64::from(*c).clamp(-100., 99.99) / 100.)
                    * std::f64::consts::FRAC_PI_4)
                    .tan();
                rgb.map(|v| {
                    let value = f64::from(v) / 255.;
                    let offset = if *b < 0 { value } else { 1. - value } * f64::from(*b) / 100.;
                    (((value + offset - 0.5) * slope + 0.5) * 255.).round() as u8
                })
            }
        }
    }
}
impl Document {
    /// Crop the author's composite, or render a nested RGB layer stack when
    /// no preview was saved. Never apply an adjustment to the preview twice.
    pub fn composite_region(&self, [x, y, w, h]: [u32; 4]) -> Result<Option<Vec<u8>>> {
        self.composite_with_budget([x, y, w, h], &mut { MAX_PIXELS })
    }

    pub(super) fn composite_with_budget(
        &self,
        [x, y, w, h]: [u32; 4],
        budget: &mut u64,
    ) -> Result<Option<Vec<u8>>> {
        ensure!(
            w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|v| v <= self.width)
                && y.checked_add(h).is_some_and(|v| v <= self.height),
            "PSD composite region"
        );
        if let Some(all) = self.merged_rgba()? {
            if [w, h] == [self.width, self.height] {
                return Ok(Some(all));
            }
            let mut dst = Vec::with_capacity((w * h * 4) as usize);
            for row in y..y + h {
                let start = ((row * self.width + x) * 4) as usize;
                dst.extend_from_slice(&all[start..start + w as usize * 4]);
            }
            return Ok(Some(dst));
        }
        if self.layers.is_empty() {
            return Ok(None);
        }
        ensure!(self.color_mode == MODE_RGB, "PSD fallback requires RGB");
        check_size(w, h)?;
        let mut dst = vec![0u8; (w * h * 4) as usize];
        let mut children = vec![vec![]; self.layers.len() + 1];
        let root = self.layers.len();
        for (i, l) in self.layers.iter().enumerate() {
            if l.layer_type != LayerType::Hidden {
                children[l.parent.unwrap_or(root)].push(i)
            }
        }
        self.render_stack(&children, root, [x, y, w, h], &mut dst, budget, 0)?;
        Ok(Some(dst))
    }
    fn render_stack(
        &self,
        children: &[Vec<usize>],
        parent: usize,
        area: [u32; 4],
        dst: &mut [u8],
        budget: &mut u64,
        depth: u32,
    ) -> Result<()> {
        use crate::layer_blend;
        ensure!(depth <= 64, "PSD nesting limit");
        let [x, y, w, h] = area;
        let ids = &children[parent];
        let mut base = Vec::<u8>::new();
        for (j, &index) in ids.iter().enumerate() {
            let l = &self.layers[index];
            if l.clipping == 0 {
                base.clear()
            }
            if !l.visible() || l.opacity == 0 || (l.clipping != 0 && base.is_empty()) {
                continue;
            }
            let capture = l.clipping == 0
                && ids
                    .get(j + 1)
                    .is_some_and(|&k| self.layers[k].clipping != 0);
            let dissolve = l.blend_mode == BlendMode::Dissolve;
            let mode = if dissolve {
                BlendMode::Normal
            } else {
                l.blend_mode
            };
            let pass = mode == BlendMode::PassThrough;
            ensure!(
                mode != BlendMode::Invalid && (!pass || l.layer_type == LayerType::Folder),
                "unsupported PSD blend"
            );
            let mut opacity = (u32::from(l.opacity) * u32::from(l.fill_opacity) + 127) / 255;
            let mask_enabled = l.mask.present && !l.mask.disabled() && l.has_mask_channel();
            if pass && opacity == 255 && !mask_enabled && l.clipping == 0 && !capture {
                self.render_stack(children, index, area, dst, budget, depth + 1)?;
                continue;
            }
            ensure!(
                !capture || (!pass && l.layer_type != LayerType::Adjust),
                "unsupported PSD clipping base"
            );
            let pixels = u64::from(w) * u64::from(h);
            let cost = if l.layer_type == LayerType::Normal {
                l.rect.width() as u64 * l.rect.height() as u64
            } else {
                pixels
            };
            *budget = budget.checked_sub(cost).context("PSD composite budget")?;
            let mask = if mask_enabled && l.layer_type != LayerType::Normal {
                let r = &l.mask.rect;
                *budget = budget
                    .checked_sub(r.width() as u64 * r.height() as u64)
                    .context("PSD mask budget")?;
                Some(self.layer_rgba(index, ImageMode::Mask)?)
            } else {
                None
            };
            let (rect, mut source) = match l.layer_type {
                LayerType::Normal => self.layer_pixels(index, ImageMode::MaskedImage, budget)?,
                LayerType::Folder | LayerType::Adjust | LayerType::Fill => {
                    let mut data = vec![];
                    if l.layer_type == LayerType::Fill {
                        match l.adjustment.as_ref() {
                            Some(Adjustment::Solid([r, g, b])) => {
                                data = [*r, *g, *b, 255].repeat(pixels as usize)
                            }
                            Some(Adjustment::GradientFill(g)) => data = g.paint(self, l, area),
                            Some(Adjustment::Pattern(pattern)) => {
                                let tile = pattern.resolve(self, &l.rect, budget)?;
                                data.reserve_exact(pixels as usize * 4);
                                for row in y..y + h {
                                    for col in x..x + w {
                                        data.extend(tile.sample(i64::from(col), i64::from(row)));
                                    }
                                }
                            }
                            _ => bail!("unsupported PSD fill"),
                        }
                    } else if l.layer_type == LayerType::Folder {
                        data = if pass {
                            dst.to_vec()
                        } else {
                            vec![0; dst.len()]
                        };
                        self.render_stack(children, index, area, &mut data, budget, depth + 1)?;
                    }
                    (
                        Rect {
                            left: x as i32,
                            top: y as i32,
                            right: (x + w) as i32,
                            bottom: (y + h) as i32,
                        },
                        data,
                    )
                }
                _ => bail!("unsupported PSD fallback layer type"),
            };
            if l.layer_type == LayerType::Normal && l.styles.enabled() {
                l.styles
                    .paint(&rect, &mut source, area, dst, l, &base, self, budget)?;
                opacity = u32::from(l.opacity);
            }
            if capture {
                *budget = budget.checked_sub(pixels).context("PSD clipping budget")?;
                base.resize(pixels as usize, 0);
            }
            let adjustment = if l.layer_type == LayerType::Adjust {
                Some(
                    l.adjustment
                        .as_ref()
                        .context("unsupported PSD adjustment")?,
                )
            } else {
                None
            };
            for row in rect.top.max(y as i32)..rect.bottom.min((y + h) as i32) {
                let start = rect.left.max(x as i32);
                // libpsd blend.c creates one document-wide rand() plane
                // seeded with zero. Reconstruct only the requested span.
                let mut rng = crate::temporal_pattern::PatternRng::msvc(0);
                if dissolve {
                    rng.advance(row as u64 * u64::from(self.width) + start as u64)?;
                }
                for col in start..rect.right.min((x + w) as i32) {
                    let threshold = if dissolve {
                        Some(rng.next_draw()? & 255)
                    } else {
                        None
                    };
                    let i = ((row as u32 - y) * w + col as u32 - x) as usize;
                    let px = &mut dst[i * 4..i * 4 + 4];
                    let mut weight = opacity;
                    if let Some((r, data)) = &mask {
                        let m = if col >= r.left && col < r.right && row >= r.top && row < r.bottom
                        {
                            data[(((row - r.top) * r.width() + col - r.left) * 4) as usize]
                        } else {
                            l.mask.default_color
                        };
                        weight = (weight * u32::from(m) + 127) / 255;
                    }
                    if l.clipping != 0 {
                        weight = (weight * u32::from(base[i]) + 127) / 255;
                    }
                    if let Some(op) = adjustment {
                        if px[3] == 0 {
                            continue;
                        }
                        if let Some(t) = threshold {
                            weight = dissolve_weight(weight, px[3], t);
                        }
                        let rgb = [px[0], px[1], px[2]];
                        let adjusted = if let Adjustment::Gradient(table, true) = op {
                            let [r, g, b] = rgb.map(f64::from);
                            table[fill::dither(
                                (77. * r + 151. * g + 28. * b) / 256.,
                                col as u32,
                                row as u32,
                            )]
                        } else {
                            op.apply(rgb)
                        };
                        let color = layer_blend::color(mode, rgb, adjusted);
                        for (d, v) in px.iter_mut().zip(color) {
                            *d = ((u32::from(*d) * (255 - weight) + u32::from(v) * weight + 127)
                                / 255) as u8;
                        }
                    } else {
                        let s =
                            (((row - rect.top) * rect.width() + (col - rect.left)) * 4) as usize;
                        let src = &source[s..s + 4];
                        if pass {
                            layer_blend::pass(px, src, weight)
                        } else {
                            let alpha = (weight * u32::from(src[3]) + 127) / 255;
                            let alpha =
                                threshold.map_or(alpha, |t| dissolve_weight(alpha, px[3], t));
                            if capture {
                                base[i] = alpha as u8;
                            }
                            layer_blend::over(px, src, alpha, mode);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn dissolve_weight(alpha: u32, dst: u8, noise: u32) -> u32 {
    if alpha == 0 || alpha == 255 {
        return alpha;
    }
    let mix = (alpha << 8) / (alpha + (((256 - alpha) * u32::from(dst)) >> 8));
    if noise <= mix { 255 } else { 0 }
}
// Natural cubic spline through the authored input/output pairs.
pub(super) fn curve_lut(points: &[(u16, u16)]) -> [u8; 256] {
    let n = points.len();
    let mut second = vec![0.; n];
    let mut rhs = vec![0.; n];
    let x = |i: usize| f64::from(points[i].0);
    let y = |i: usize| f64::from(points[i].1);
    for i in 1..n - 1 {
        let a = x(i) - x(i - 1);
        let b = x(i + 1) - x(i);
        let factor = a / (a + b);
        let pivot = 2. + factor * second[i - 1];
        second[i] = (factor - 1.) / pivot;
        let slope = (y(i + 1) - y(i)) / b - (y(i) - y(i - 1)) / a;
        rhs[i] = (6. * slope / (a + b) - factor * rhs[i - 1]) / pivot;
    }
    for i in (0..n - 1).rev() {
        second[i] = rhs[i] + second[i] * second[i + 1];
    }
    std::array::from_fn(|v| {
        let i = points.partition_point(|p| p.0 < v as u16);
        if i == 0 {
            return points[0].1 as u8;
        }
        if i == n {
            return points[n - 1].1 as u8;
        }
        let dx = x(i) - x(i - 1);
        let t = (v as f64 - x(i - 1)) / dx;
        let u = 1. - t;
        (u * y(i - 1)
            + t * y(i)
            + ((u * u * u - u) * second[i - 1] + (t * t * t - t) * second[i]) * dx * dx / 6.)
            .round() as u8
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rgb_curves_and_mixer() {
        let points = [0, 0, 1, 0, 0, 0, 1, 0, 2, 0, 255, 0, 0, 0, 0, 0, 255];
        let curve = Adjustment::parse(b"curv", &points).unwrap().unwrap();
        assert_eq!(curve.apply([12, 80, 255]), [243, 175, 0]);
        let mono = [0, 1, 0, 1, 0, 0, 0, 100, 0, 0, 0, 0, 0, 0];
        let mixer = Adjustment::parse(b"mixr", &mono).unwrap().unwrap();
        assert_eq!(mixer.apply([250, 63, 0]), [63; 3]);
        assert!(Adjustment::parse(b"mixr", &mono[..7]).is_err());
        assert_eq!(curve_lut(&[(0, 0), (100, 235), (255, 255)])[100], 235);
    }
    #[test]
    fn adjustment_tables() {
        for (key, data, expected) in [
            (b"nvrt", &[][..], [245, 105, 5]),
            (b"thrs", &[0, 90][..], [255; 3]),
            (b"post", &[0, 2][..], [0, 255, 255]),
            (b"brit", &[0, 0, 0, 0][..], [10, 150, 250]),
        ] {
            assert_eq!(
                Adjustment::parse(key, data)
                    .unwrap()
                    .unwrap()
                    .apply([10, 150, 250]),
                expected
            );
        }
        let mut levels = vec![0, 2];
        for _ in 0..4 {
            levels.extend_from_slice(&[0, 0, 0, 255, 0, 0, 0, 255, 0, 100]);
        }
        assert_eq!(
            Adjustment::parse(b"levl", &levels)
                .unwrap()
                .unwrap()
                .apply([10, 150, 250]),
            [10, 150, 250]
        );
    }
}
