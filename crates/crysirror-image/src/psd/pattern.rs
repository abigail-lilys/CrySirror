// SPDX-License-Identifier: MPL-2.0
//! Photoshop virtual memory array tiles (psd-tools fe4cf82a psd.patterns).
//! Resolve only the tile selected by a fill, overlay or bevel texture.
use super::*;

pub(super) fn header(c: &mut Cursor<'_>) -> Result<(String, u32)> {
    ensure!(c.u32()? == 1, "PSD pattern version");
    let mode = c.u32()?;
    c.skip(4)?;
    let count = c.u32()? as usize;
    c.skip(count.checked_mul(2).context("PSD pattern name length")?)?;
    Ok((embedded::pascal(c)?, mode))
}

fn bounds(c: &mut Cursor<'_>) -> Result<[u32; 4]> {
    let (t, l, b, r) = (c.u32()?, c.u32()?, c.u32()?, c.u32()?);
    ensure!(r > l && b > t, "PSD empty pattern plane");
    Ok([l, t, r - l, b - t])
}

fn tile(bytes: &[u8], budget: &mut u64) -> Result<crate::ImageSurface> {
    let mut c = Cursor::new(bytes, 0);
    let (_, mode) = header(&mut c)?;
    let palette = if mode == 2 {
        let palette = c.take(768)?;
        c.skip(4)?;
        Some(palette)
    } else {
        None
    };
    ensure!(c.u32()? == 3, "PSD pattern array version");
    let size = c.u32()? as usize;
    let mut c = Cursor::new(c.take(size)?, 0);
    let rect = bounds(&mut c)?;
    let [_, _, w, h] = rect;
    let count = c.u32()?;
    let colors = match mode {
        0..=2 => 1,
        3 => 3,
        4 => 4,
        _ => bail!("PSD pattern color mode {mode}"),
    };
    let cost = u64::from(w) * u64::from(h);
    ensure!(
        count <= 56 && cost <= crate::effects::MAX_EFFECT_PIXELS,
        "PSD pattern dimensions"
    );
    let mut planes = Vec::new();
    for _ in 0..count + 2 {
        if c.u32()? == 0 {
            continue;
        }
        let len = c.u32()? as usize;
        if len == 0 {
            continue;
        }
        let mut channel = Cursor::new(c.take(len)?, 0);
        if planes.len() > colors {
            continue;
        }
        channel.skip(4)?;
        ensure!(
            bounds(&mut channel)? == rect,
            "PSD pattern plane dimensions"
        );
        let depth = channel.u16()?;
        let codec = channel.u8()?;
        ensure!(
            matches!(depth, 1 | 8 | 16 | 32) && codec <= 3,
            "PSD pattern encoding"
        );
        *budget = budget.checked_sub(cost).context("PSD pattern budget")?;
        planes.push(Document::decode_plane(
            &mut channel,
            u16::from(codec),
            w,
            h,
            depth,
            false,
        )?);
    }
    ensure!(planes.len() >= colors, "PSD pattern missing components");
    let mut rgba = Vec::with_capacity(cost as usize * 4);
    for i in 0..cost as usize {
        let k = planes[0][i];
        let rgb = if let Some(table) = palette {
            let n = usize::from(k) * 3;
            [table[n], table[n + 1], table[n + 2]]
        } else if mode == 4 {
            [k, planes[1][i], planes[2][i]]
                .map(|v| ((u16::from(v) * u16::from(planes[3][i]) + 127) / 255) as u8)
        } else if mode == 3 {
            [k, planes[1][i], planes[2][i]]
        } else {
            [k; 3]
        };
        rgba.extend(rgb);
        rgba.push(planes.get(colors).map_or(255, |p| p[i]));
    }
    Ok(crate::ImageSurface {
        width: w,
        height: h,
        rgba,
    })
}

#[derive(Clone, Debug)]
pub(super) struct Pattern {
    id: String,
    linked: bool,
    phase: [f64; 2],
    axis: [f64; 2],
}

pub(super) struct Tile {
    surface: crate::ImageSurface,
    origin: [f64; 2],
    axis: [f64; 2],
}

impl Pattern {
    pub(super) fn read(d: &Descriptor) -> Result<Self> {
        let Some(Item::Object(p)) = d.get("Ptrn") else {
            bail!("PSD pattern reference")
        };
        let id = p
            .get("Idnt")
            .and_then(Item::text)
            .context("PSD pattern ID")?;
        let linked = d
            .get("Algn")
            .or_else(|| d.get("Lnkd"))
            .and_then(Item::boolean)
            .unwrap_or(true);
        let phase = if let Some(Item::Object(pt)) = d.get("phase") {
            ["Hrzn", "Vrtc"].map(|k| pt.get(k).and_then(Item::number).unwrap_or(0.))
        } else {
            [0.; 2]
        };
        let scale = d
            .get("Scl ")
            .and_then(Item::number)
            .unwrap_or(100.)
            .clamp(1., 10000.)
            / 100.;
        let a = d
            .get("Angl")
            .and_then(Item::number)
            .unwrap_or(0.)
            .to_radians();
        Ok(Self {
            id,
            linked,
            phase,
            axis: [a.cos() / scale, a.sin() / scale],
        })
    }

    pub(super) fn resolve(&self, doc: &Document, rect: &Rect, budget: &mut u64) -> Result<Tile> {
        let range = doc
            .embedded
            .patterns
            .get(&self.id)
            .context("missing embedded PSD pattern")?;
        let surface = tile(&doc.bytes[range.clone()], budget)?;
        let mut origin = self.phase;
        if self.linked {
            origin[0] += f64::from(rect.left);
            origin[1] += f64::from(rect.top);
        }
        Ok(Tile {
            surface,
            origin,
            axis: self.axis,
        })
    }
}

impl Tile {
    pub(super) fn sample(&self, x: i64, y: i64) -> [u8; 4] {
        let (u, v) = (
            x as f64 + 0.5 - self.origin[0],
            y as f64 + 0.5 - self.origin[1],
        );
        let [c, s] = self.axis;
        let w = self.surface.width as usize;
        let col = (u * c - v * s).rem_euclid(w as f64) as usize % w;
        let h = self.surface.height as usize;
        let row = (u * s + v * c).rem_euclid(h as f64) as usize % h;
        let i = 4 * (row * w + col);
        self.surface.rgba[i..i + 4].try_into().unwrap()
    }
}
