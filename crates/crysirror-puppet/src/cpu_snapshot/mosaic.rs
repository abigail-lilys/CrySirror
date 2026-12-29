// SPDX-License-Identifier: MPL-2.0
//! Screen-space mosaic sampling, following the masked and unmasked variants
//! in wtnbgo/CubismNativeFramework 263811d3, CubismShader_OpenGLES2.cpp.
//! Grid coordinates start at the lower left of the entire render target.
use super::*;
use crate::BackdropRegion;

#[derive(Clone)]
pub(super) struct Mosaic {
    pub ids: Arc<std::collections::BTreeSet<String>>,
    pub cell: [f32; 2],
}

struct Axis {
    indices: Vec<usize>,
    taps: Vec<(u32, u32, f32)>,
}
impl Axis {
    fn new(origin: u32, len: u32, total: u32, cell: f32, flip: bool) -> Self {
        let mut indices = Vec::with_capacity(len as usize);
        let mut taps = vec![];
        let mut last = None;
        for i in origin..origin + len {
            let point = if flip { total - 1 - i } else { i };
            let index = ((point as f32 + 0.5) / cell).ceil();
            if last != Some(index) {
                let center = (index - 0.5) * cell;
                let coord = (if flip { total as f32 - center } else { center } - 0.5)
                    .clamp(0., (total - 1) as f32);
                let a = coord.floor() as u32;
                taps.push((a, (a + 1).min(total - 1), coord.fract()));
                last = Some(index);
            }
            indices.push(taps.len() - 1);
        }
        Self { indices, taps }
    }
}

/// Gather all required texels before the first triangle mutates the canvas.
pub(super) struct Grid {
    origin: [u32; 2],
    x: Axis,
    y: Axis,
    rgb: Vec<[f32; 3]>,
}
impl Grid {
    pub fn capture(
        target: &[[f32; 4]],
        background: Option<&[u8]>,
        size: [u32; 2],
        region: BackdropRegion,
        cell: [f32; 2],
        work: &mut u64,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let axis =
            |i: usize| Axis::new(region.origin[i], region.extent[i], size[i], cell[i], i == 1);
        let (x, y) = (axis(0), axis(1));
        let n = x.taps.len() * y.taps.len();
        *work = work.saturating_add(n as u64 * 4);
        ensure!(
            *work <= 128 * 1024 * 1024,
            "snapshot backdrop sampling budget"
        );
        let mut rgb = Vec::with_capacity(n);
        let pixel = |x: u32, y: u32, k: usize| {
            let i = (y * size[0] + x) as usize;
            let fg = target[i];
            let bg = background.map_or(0., |v| v[4 * i + k] as f32 / 255.);
            (fg[k] + bg * (1. - fg[3])).clamp(0., 1.)
        };
        for &(a, b, v) in &y.taps {
            check()?;
            for &(l, r, u) in &x.taps {
                rgb.push(std::array::from_fn(|k| {
                    let line = |row| pixel(l, row, k) * (1. - u) + pixel(r, row, k) * u;
                    line(a) * (1. - v) + line(b) * v
                }));
            }
        }
        Ok(Self {
            origin: region.origin,
            x,
            y,
            rgb,
        })
    }
    pub fn get(&self, x: u32, y: u32) -> [f32; 3] {
        let row = self.y.indices[(y - self.origin[1]) as usize];
        let col = self.x.indices[(x - self.origin[0]) as usize];
        self.rgb[row * self.x.taps.len() + col]
    }
}
