// SPDX-License-Identifier: MPL-2.0
//! RGB fallback for libpsd selective_color.c, gradient_map.c and color.c
//! (krkr2_extra_plugin a2b1f666). Descriptor layouts and the exposure and
//! black-and-white transfer functions follow psd-tools fe4cf82a, modules
//! psd.adjustments, api.adjustments and composite.adjustments.
use super::*;

pub(super) fn exposure(c: &mut Cursor<'_>) -> Result<Option<Adjustment>> {
    if c.u16()? > 1 {
        return Ok(None);
    }
    let [ev, offset, gamma] = [c.u32()?, c.u32()?, c.u32()?].map(f32::from_bits);
    ensure!(
        ev.is_finite() && offset.is_finite() && gamma.is_finite(),
        "PSD exposure parameters"
    );
    let gain = ev.clamp(-20., 20.).exp2();
    let power = 1. / (2.2 * gamma.clamp(0.01, 9.99));
    let table = std::array::from_fn(|v| {
        let linear = (v as f32 / 255.).powf(2.2) * gain + offset;
        (255. * linear.clamp(0., 1.).powf(power)).round() as u8
    });
    Ok(Some(Adjustment::Levels(Box::new([table; 3]))))
}

pub(super) fn rgb_field(d: &Descriptor, name: &str) -> Option<[u8; 3]> {
    let Item::Object(color) = d.get(name)? else {
        return None;
    };
    let component = |key: &str| color.get(key)?.int().map(|v| v.clamp(0, 255) as u8);
    Some([component("Rd  ")?, component("Grn ")?, component("Bl  ")?])
}

pub(super) fn described(key: &[u8; 4], c: &mut Cursor<'_>) -> Result<Option<Adjustment>> {
    if c.u32()? != 16 {
        return Ok(None);
    }
    // A newer action descriptor can carry value types this reader cannot
    // skip. Keep the authored merged preview usable in that case.
    let Ok(d) = descriptor(c) else {
        return Ok(None);
    };
    let slider =
        |key: &str, default: i32| d.get(key).and_then(Item::int).unwrap_or(default) as f32 / 100.;
    Ok(match key {
        b"SoCo" => rgb_field(&d, "Clr ").map(Adjustment::Solid),
        b"blwh" => {
            let tint = if d.get("useTint").and_then(Item::boolean) == Some(true) {
                let Some(color) = rgb_field(&d, "tintColor") else {
                    return Ok(None);
                };
                Some(color)
            } else {
                None
            };
            Some(Adjustment::Monochrome(
                [
                    slider("Rd  ", 40),
                    slider("Yllw", 60),
                    slider("Grn ", 40),
                    slider("Cyn ", 60),
                    slider("Bl  ", 20),
                    slider("Mgnt", 80),
                ],
                tint,
            ))
        }
        b"vibA" => Some(Adjustment::Vibrance(
            slider("vibrance", 0).clamp(-1., 1.),
            slider("Strt", 0).clamp(-1., 1.),
        )),
        _ => None,
    })
}

pub(super) fn monochrome(rgb: [u8; 3], weights: [f32; 6], tint: Option<[u8; 3]>) -> [u8; 3] {
    let [r, g, b] = rgb.map(f32::from);
    let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
    let span = hi - lo;
    let hue = if span == 0. {
        0.
    } else if hi == r {
        ((g - b) / span).rem_euclid(6.)
    } else if hi == g {
        2. + (b - r) / span
    } else {
        4. + (r - g) / span
    };
    let k = hue as usize % 6;
    let mix = weights[k] + (weights[(k + 1) % 6] - weights[k]) * hue.fract();
    let gray = [(lo + span * mix).round() as u8; 3];
    tint.map_or(gray, |color| {
        crate::layer_blend::color(BlendMode::Color, gray, color)
    })
}

// Approximate the adaptive saturation gain using the available RGB chroma.
// The luminance axis is unchanged, including completely neutral pixels.
pub(super) fn vibrance(rgb: [u8; 3], amount: f32, saturation: f32) -> [u8; 3] {
    let [r, g, b] = rgb.map(f32::from);
    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    let chroma = (r.max(g).max(b) - r.min(g).min(b)) / 255.;
    let gain = (1. + saturation) * (1. + amount * (1. - chroma));
    [r, g, b].map(|v| (lum + (v - lum) * gain).round() as u8)
}

pub(super) fn selective(c: &mut Cursor<'_>) -> Result<Option<Adjustment>> {
    if c.u16()? != 1 {
        return Ok(None);
    }
    let absolute = match c.u16()? {
        0 => false,
        1 => true,
        _ => return Ok(None),
    };
    c.skip(8)?;
    let mut plates = [[0i16; 4]; 9];
    for v in plates.iter_mut().flatten() {
        *v = c.i16()?;
        ensure!((-100..=100).contains(v), "PSD plate correction");
    }
    Ok(Some(Adjustment::Selective(absolute, plates)))
}

pub(super) fn correct(rgb: [u8; 3], absolute: bool, plates: &[[i16; 4]; 9]) -> [u8; 3] {
    let [r, g, b] = rgb.map(i32::from);
    let max = r.max(g).max(b);
    let range = max - r.min(g).min(b);
    let hue = if range == 0 {
        0
    } else if max == r {
        ((g - b) * 60 / range).rem_euclid(360)
    } else if max == g {
        120 + (b - r) * 60 / range
    } else {
        240 + (r - g) * 60 / range
    };
    let ink = |v| if max == 0 { 0 } else { (max - v) * 255 / max };
    let src = [ink(r), ink(g), ink(b), 255 - max];
    let mut dst = src;
    let mut apply = |index: usize, opacity: i32| {
        for j in 0..4 {
            let base = if absolute { 255 } else { src[j] };
            dst[j] += base * i32::from(plates[index][j]) * opacity / 25500;
        }
    };
    for i in 0..6 {
        let arc = (hue - i * 60).abs();
        // Neutral pixels have no hue. Weight chromatic plates by the
        // available chroma, with red straddling the 360-degree seam.
        let distance = arc.min(360 - arc);
        let opacity = (45 - distance).clamp(0, 30) * range / 30;
        if opacity > 0 {
            apply(i as usize, opacity);
        }
    }
    apply(
        match max {
            255 => 6,
            0 => 8,
            _ => 7,
        },
        255,
    );
    let [c, m, y, k] = dst.map(|v| v.clamp(0, 255));
    [c, m, y].map(|v| ((65535 - v * (255 - k) - (k << 8)) >> 8) as u8)
}

pub(super) fn space_color(c: &mut Cursor<'_>) -> Result<Option<[u8; 3]>> {
    let space = c.u16()?;
    let [r, g, b, _] = [c.u16()?, c.u16()?, c.u16()?, c.u16()?];
    Ok(match space {
        0 => Some([r, g, b].map(|v| (v >> 8) as u8)),
        8 => Some([((u32::from(r.min(10000)) * 255 + 5000) / 10000) as u8; 3]),
        _ => None,
    })
}

pub(super) fn gradient(c: &mut Cursor<'_>) -> Result<Option<Adjustment>> {
    let version = c.u16()?;
    if !matches!(version, 1 | 3) {
        return Ok(None);
    }
    let reverse = c.u8()? != 0;
    let dither = c.u8()? != 0;
    if version == 3 && c.key()? != *b"Gcls" {
        return Ok(None);
    }
    let len = c.u32()? as usize;
    c.skip(len.checked_mul(2).context("PSD gradient name")?)?;
    let count = c.u16()?;
    if count == 0 {
        return Ok(None);
    }
    ensure!(count <= 4096, "PSD gradient stop count");
    let mut table = Box::new([[0u8; 3]; 256]);
    let mut previous = None::<(usize, usize, [u8; 3])>;
    for _ in 0..count {
        let loc = c.u32()? as usize;
        let mid = c.u32()? as usize;
        ensure!(loc <= 4096 && mid <= 100, "PSD gradient position");
        let pos = loc / 16;
        let Some(color) = space_color(c)? else {
            return Ok(None);
        };
        c.skip(2)?;
        if let Some((start, midpoint, first)) = previous {
            ensure!(start <= pos, "PSD unordered gradient stops");
            let at = start + (pos - start) * midpoint / 100;
            let average =
                std::array::from_fn(|k| ((u16::from(first[k]) + u16::from(color[k])) / 2) as u8);
            for (lo, hi, a, b) in [(start, at, first, average), (at, pos, average, color)] {
                for (j, entry) in table[lo..hi].iter_mut().enumerate() {
                    *entry = std::array::from_fn(|k| {
                        let (a, b) = (i32::from(a[k]), i32::from(b[k]));
                        (a + (b - a) * j as i32 / (hi - lo) as i32) as u8
                    });
                }
            }
        } else {
            table[..pos].fill(color);
        }
        previous = Some((pos, mid, color));
    }
    let (end, _, last) = previous.context("PSD empty gradient")?;
    table[end..].fill(last);
    let transparency = c.u16()?;
    c.skip(usize::from(transparency) * 10)?;
    if c.rest() >= 8 {
        c.skip(6)?;
        if c.u16()? != 0 {
            return Ok(None);
        } // noise gradient
    }
    if reverse {
        table.reverse();
    }
    Ok(Some(Adjustment::Gradient(table, dither)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dissolve_crops_reuse_the_same_random_plane() -> Result<()> {
        use crate::temporal_pattern::PatternRng;
        let mut row = PatternRng::msvc(0);
        let mut crop = row.clone();
        for _ in 0..1919 {
            row.next_draw()?;
        }
        crop.advance(1919)?;
        assert_eq!(row, crop);
        assert_eq!(dissolve_weight(0, 0, 0), 0);
        assert_eq!(dissolve_weight(1, 0, 255), 255);
        assert_eq!(dissolve_weight(128, 255, 200), 0);
        assert_eq!(dissolve_weight(128, 255, 30), 255);
        Ok(())
    }

    #[test]
    fn linear_exposure_and_hue_sliders() -> Result<()> {
        let mut data = vec![0, 1];
        for f in [1.0f32, 0., 1.] {
            data.extend(f.to_be_bytes());
        }
        let op = Adjustment::parse(b"expA", &data)?.unwrap();
        assert_eq!(op.apply([0, 128, 255]), [0, 175, 255]);
        assert!(Adjustment::parse(b"expA", &data[..13]).is_err());
        let bw = Adjustment::Monochrome([0.4, 0.6, 0.4, 0.6, 0.2, 0.8], None);
        assert_eq!(bw.apply([255, 0, 0]), [102; 3]);
        assert_eq!(bw.apply([0, 0, 255]), [51; 3]);
        assert_eq!(bw.apply([72; 3]), [72; 3]);
        Ok(())
    }

    #[test]
    fn selective_plates_and_reversed_gradient() -> Result<()> {
        let mut plates = [0; 84];
        plates[1] = 1;
        plates[3] = 1;
        plates[13] = 100; // cyan in reds
        let op = Adjustment::parse(b"selc", &plates)?.unwrap();
        assert!(op.apply([255, 0, 0])[0] < 2);
        assert_eq!(op.apply([255; 3]), [255; 3]);
        let mut g = vec![0, 1, 1, 0, 0, 0, 0, 0, 0, 2];
        for (pos, color) in [(0u32, [255u8, 0, 0]), (4096, [0, 0, 255])] {
            g.extend(pos.to_be_bytes());
            g.extend(50u32.to_be_bytes());
            g.extend([0; 2]);
            for v in color {
                g.extend([v, v]);
            }
            g.extend([0; 4]);
        }
        g.extend([0; 2]);
        let op = Adjustment::parse(b"grdm", &g)?.unwrap();
        assert_eq!(op.apply([255; 3]), [255, 0, 0]);
        assert_eq!(op.apply([127; 3]), [127, 0, 127]);
        assert!(Adjustment::parse(b"grdm", &g[..g.len() - 1]).is_err());
        Ok(())
    }
}
