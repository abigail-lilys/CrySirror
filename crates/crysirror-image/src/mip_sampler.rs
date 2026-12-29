// SPDX-License-Identifier: MPL-2.0
//! Sample an authored mip chain using texture gradients at a pixel center.
use crate::{ImageSurface, color::srgb8_to_linear};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    Repeat,
    Clamp,
    Mirror,
    MirrorOnce,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Filter {
    Point,
    Bilinear,
    Trilinear,
}

pub struct Sampler<'a> {
    levels: &'a [ImageSurface],
    pub wrap: [Wrap; 2],
    /// Optional clamp-to-border texel in the same linear space as the result.
    /// Filtering mixes edge and border taps independently.
    pub border: Option<[f32; 4]>,
    pub filter: Filter,
    pub bias: f32,
    pub srgb: bool,
    /// Stored row zero corresponds to texture coordinate V=0.
    pub bottom_up: bool,
}
impl<'a> Sampler<'a> {
    pub fn new(levels: &'a [ImageSurface]) -> anyhow::Result<Self> {
        anyhow::ensure!(!levels.is_empty(), "empty mip chain");
        for level in levels {
            level.validate()?;
        }
        Ok(Self {
            levels,
            wrap: [Wrap::Repeat; 2],
            border: None,
            filter: Filter::Bilinear,
            bias: 0.,
            srgb: false,
            bottom_up: false,
        })
    }

    pub fn sample(&self, uv: [f32; 2], dx: [f32; 2], dy: [f32; 2]) -> [f32; 4] {
        let base = &self.levels[0];
        let footprint =
            |d: [f32; 2]| (d[0] * base.width as f32).powi(2) + (d[1] * base.height as f32).powi(2);
        let lod = (0.5 * footprint(dx).max(footprint(dy)).log2() + self.bias)
            .clamp(0., (self.levels.len() - 1) as f32);
        match self.filter {
            Filter::Point | Filter::Bilinear => self.at(lod.round() as usize, uv),
            Filter::Trilinear => {
                let lo = lod.floor() as usize;
                let a = self.at(lo, uv);
                if lod.fract() == 0. || lo + 1 == self.levels.len() {
                    return a;
                }
                let b = self.at(lo + 1, uv);
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * lod.fract())
            }
        }
    }

    fn at(&self, level: usize, uv: [f32; 2]) -> [f32; 4] {
        let image = &self.levels[level];
        let texel = |x: i32, y: i32| {
            if let Some(border) = self.border
                && (x < 0 || y < 0 || x as u32 >= image.width || y as u32 >= image.height)
            {
                return border;
            }
            let x = wrapped_index(x, image.width, self.wrap[0]);
            let y = wrapped_index(y, image.height, self.wrap[1]);
            let y = if self.bottom_up {
                y
            } else {
                image.height as usize - 1 - y
            };
            let off = (y * image.width as usize + x) * 4;
            std::array::from_fn::<_, 4, _>(|i| {
                let v = image.rgba[off + i];
                if self.srgb && i < 3 {
                    srgb8_to_linear(v)
                } else {
                    v as f32 / 255.
                }
            })
        };
        let x = uv[0] * image.width as f32;
        let y = uv[1] * image.height as f32;
        if self.filter == Filter::Point {
            return texel(x.floor() as i32, y.floor() as i32);
        }
        bilinear_at(x - 0.5, y - 0.5, texel)
    }
}

/// Resolve a signed texel coordinate on a nonempty axis.
pub fn wrapped_index(n: i32, size: u32, wrap: Wrap) -> usize {
    let size = size as i32;
    let i = match wrap {
        Wrap::Clamp => n.clamp(0, size - 1),
        Wrap::Repeat => n.rem_euclid(size),
        Wrap::Mirror => {
            let i = n.rem_euclid(2 * size);
            i.min(2 * size - 1 - i)
        }
        Wrap::MirrorOnce => if n < 0 {
            n.saturating_neg().saturating_sub(1)
        } else {
            n
        }
        .min(size - 1),
    };
    i as usize
}

/// Four-sample interpolation in texel space, where integer positions are centers.
pub fn bilinear_at(u: f32, v: f32, texel: impl Fn(i32, i32) -> [f32; 4]) -> [f32; 4] {
    let (i, j) = (u.floor() as i32, v.floor() as i32);
    let (s, t) = (u - u.floor(), v - v.floor());
    let (a, b, c, d) = (
        texel(i, j),
        texel(i.saturating_add(1), j),
        texel(i, j.saturating_add(1)),
        texel(i.saturating_add(1), j.saturating_add(1)),
    );
    std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * s;
        let bottom = c[i] + (d[i] - c[i]) * s;
        top + (bottom - top) * t
    })
}

/// Area-average stored RGBA8 channels into the next mip, including odd edges.
pub fn reduce_rgba8(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        rgba.len() == crate::rgba_len(w, h)? && w > 0 && h > 0,
        "invalid mip source"
    );
    let (dw, dh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Vec::with_capacity(crate::rgba_len(dw, dh)?);
    for y in 0..dh {
        for x in 0..dw {
            let (x0, x1) = (u64::from(x) * u64::from(w), u64::from(x + 1) * u64::from(w));
            let (y0, y1) = (u64::from(y) * u64::from(h), u64::from(y + 1) * u64::from(h));
            let mut sum = [0u64; 4];
            let (dw, dh) = (u64::from(dw), u64::from(dh));
            for sy in y0 / dh..y1.div_ceil(dh) {
                let wy = y1.min((sy + 1) * dh) - y0.max(sy * dh);
                for sx in x0 / dw..x1.div_ceil(dw) {
                    let wx = x1.min((sx + 1) * dw) - x0.max(sx * dw);
                    let at = ((sy * u64::from(w) + sx) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += u64::from(rgba[at + c]) * wx * wy;
                    }
                }
            }
            let weight = u64::from(w) * u64::from(h);
            out.extend(sum.map(|n| ((n + weight / 2) / weight) as u8));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn border_contributes_only_to_outside_taps() {
        let levels = [ImageSurface {
            width: 1,
            height: 1,
            rgba: vec![0, 255, 0, 255],
        }];
        let mut sampler = Sampler::new(&levels).unwrap();
        let red = [1., 0., 0., 1.];
        sampler.border = Some(red);
        let at = |uv| sampler.sample(uv, [0.; 2], [0.; 2]);
        assert_eq!(at([0.5, 0.5]), [0., 1., 0., 1.]);
        assert_eq!(at([0., 0.5]), [0.5, 0.5, 0., 1.]);
        assert_eq!(at([1., 1.]), [0.75, 0.25, 0., 1.]);
        assert_eq!(at([-1., 0.5]), red);
        sampler.filter = Filter::Point;
        assert_eq!(sampler.sample([1., 0.5], [0.; 2], [0.; 2]), red);
    }

    #[test]
    fn gradients_select_the_authored_level_and_filter_in_linear_light() {
        let levels = [
            ImageSurface {
                width: 2,
                height: 2,
                rgba: vec![
                    0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255,
                ],
            },
            ImageSurface {
                width: 1,
                height: 1,
                rgba: vec![32, 0, 0, 255],
            },
        ];
        let sampler = Sampler {
            levels: &levels,
            wrap: [Wrap::Repeat, Wrap::Clamp],
            border: None,
            filter: Filter::Bilinear,
            bias: 0.,
            srgb: true,
            bottom_up: true,
        };
        assert_eq!(
            sampler.sample([0.5, 0.5], [0.; 2], [0.; 2]),
            [0.5, 0.5, 0.5, 1.]
        );
        assert_eq!(
            sampler.sample([0.1, 0.1], [1., 0.], [0.; 2]),
            [srgb8_to_linear(32), 0., 0., 1.]
        );
    }
}
