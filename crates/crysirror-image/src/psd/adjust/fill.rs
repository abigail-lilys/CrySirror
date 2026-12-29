// SPDX-License-Identifier: MPL-2.0
//! Descriptor gradient fills. Build a ramp once and evaluate geometry in
//! document coordinates, so partial renders have the same phase as full ones.
use super::*;

#[derive(Debug, Clone)]
pub(in crate::psd) struct Gradient {
    ramp: Box<[[u8; 4]; 256]>,
    style: String,
    angle: f64,
    scale: f64,
    offset: [f64; 2],
    align: bool,
    dither: bool,
}

fn ramp<const N: usize>(
    items: &[Item],
    read: impl Fn(&Descriptor) -> Option<[u8; N]>,
) -> Result<[[u8; N]; 256]> {
    ensure!((1..=4096).contains(&items.len()), "PSD gradient stops");
    let mut colors = [[0; N]; 256];
    let mut prev: Option<(usize, f64, [u8; N])> = None;
    for value in items {
        let Item::Object(d) = value else {
            bail!("PSD gradient stop")
        };
        let value = read(d).context("PSD gradient stop color")?;
        let loc = d
            .get("Lctn")
            .and_then(Item::int)
            .context("PSD gradient position")?;
        ensure!((0..=4096).contains(&loc), "PSD gradient stop range");
        let index = (loc as usize * 255 + 2048) / 4096;
        if let Some((start, mid, old)) = prev {
            ensure!(index >= start, "PSD gradient stop order");
            for (j, pixel) in colors[start..index].iter_mut().enumerate() {
                let t = j as f64 / (index - start) as f64;
                let t = if t <= mid {
                    0.5 * t / mid
                } else {
                    0.5 + 0.5 * (t - mid) / (1. - mid)
                };
                *pixel = std::array::from_fn(|k| {
                    (f64::from(old[k]) * (1. - t) + f64::from(value[k]) * t).round() as u8
                });
            }
        } else {
            colors[..index].fill(value)
        }
        let mid = d
            .get("Mdpn")
            .and_then(Item::number)
            .unwrap_or(50.)
            .clamp(1., 99.)
            / 100.;
        prev = Some((index, mid, value));
    }
    let (end, _, last) = prev.context("PSD gradient end")?;
    colors[end..].fill(last);
    Ok(colors)
}
impl Gradient {
    pub(super) fn read(d: &Descriptor) -> Result<Self> {
        let Some(Item::Object(grad)) = d.get("Grad") else {
            bail!("PSD gradient")
        };
        let Some(Item::List(list)) = grad.get("Clrs") else {
            bail!("PSD gradient colors")
        };
        let rgb = ramp(list, |d| color::rgb_field(d, "Clr "))?;
        let alpha = match grad.get("Trns") {
            Some(Item::List(items)) if !items.is_empty() => ramp(items, |d| {
                Some([(d.get("Opct")?.number()? * 2.55).round() as u8])
            })?,
            _ => [[255]; 256],
        };
        let mut ramp = Box::new(std::array::from_fn(|i| {
            [rgb[i][0], rgb[i][1], rgb[i][2], alpha[i][0]]
        }));
        if d.get("Rvrs").and_then(Item::boolean) == Some(true) {
            ramp.reverse()
        }
        let offset = if let Some(Item::Object(pt)) = d.get("Ofst") {
            ["Hrzn", "Vrtc"].map(|key| pt.get(key).and_then(Item::number).unwrap_or(0.) / 100.)
        } else {
            [0.; 2]
        };
        Ok(Self {
            ramp,
            offset,
            style: match d.get("Type") {
                Some(Item::Enum(s)) => s.clone(),
                _ => "Lnr ".into(),
            },
            angle: d
                .get("Angl")
                .and_then(Item::number)
                .unwrap_or(0.)
                .to_radians(),
            scale: d
                .get("Scl ")
                .and_then(Item::number)
                .unwrap_or(100.)
                .clamp(1., 10000.)
                / 100.,
            dither: d.get("Dthr").and_then(Item::boolean).unwrap_or(false),
            align: d.get("Algn").and_then(Item::boolean).unwrap_or(true),
        })
    }

    pub(super) fn paint(&self, doc: &Document, layer: &Layer, [x, y, w, h]: [u32; 4]) -> Vec<u8> {
        let r = if layer.mask.present {
            &layer.mask.rect
        } else {
            &layer.rect
        };
        let (l, t, width, height) = if self.align && r.width() > 0 && r.height() > 0 {
            (
                f64::from(r.left),
                f64::from(r.top),
                f64::from(r.width()),
                f64::from(r.height()),
            )
        } else {
            (0., 0., f64::from(doc.width), f64::from(doc.height))
        };
        let (s, c) = self.angle.sin_cos();
        let length = (width / c.abs()).min(height / s.abs()) * self.scale;
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            for col in x..x + w {
                let dx = (f64::from(col) + 0.5 - l - width * (0.5 + self.offset[0])) / length;
                let dy = (f64::from(row) + 0.5 - t - height * (0.5 + self.offset[1])) / length;
                let (u, v) = (dx * c - dy * s, dx * s + dy * c);
                let f = match self.style.as_str() {
                    "Rdl " => 2. * u.hypot(v),
                    "Rflc" => 2. * u.abs(),
                    "Angl" => (-v.atan2(u) / std::f64::consts::TAU).rem_euclid(1.),
                    "Dmnd" => 2. * (u.abs() + v.abs()),
                    _ => 0.5 + u,
                };
                let t = f.clamp(0., 1.) * 255.;
                let index = if self.dither {
                    dither(t, col, row)
                } else {
                    t.round() as usize
                };
                out.extend(self.ramp[index]);
            }
        }
        out
    }
}

// Bayer thresholds are anchored to the document, including cropped renders.
pub(super) fn dither(t: f64, x: u32, y: u32) -> usize {
    const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let threshold = (f64::from(BAYER[((y % 4) * 4 + x % 4) as usize]) + 0.5) / 16.;
    ((t + threshold).floor() as usize).min(255)
}
