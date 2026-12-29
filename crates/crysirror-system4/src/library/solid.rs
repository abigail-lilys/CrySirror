//! Pictures of solid things, drawn in memory: textures, a depth plane and the
//! small part of matrix arithmetic that goes with them. Coverage and clipping
//! are the shared rasterizer's.
//!
//! A picture is drawn in bands, so that several workers can share it.
use super::Canvas;
use anyhow::Result;
pub(crate) use crysirror_image::clip_triangle::Cull;
use crysirror_image::clip_triangle::{Vertex, rasterize};
use std::sync::Arc;

/// Rows of a matrix that is multiplied with a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Matrix(pub(crate) [[f32; 4]; 4]);
impl Matrix {
    #[cfg(test)]
    pub(crate) const ONE: Self = Self([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ]);

    /// Three axes and an origin.
    pub(crate) fn axes([x, y, z]: [[f32; 3]; 3], at: [f32; 3]) -> Self {
        let row = |i: usize| [x[i], y[i], z[i], at[i]];
        Self([row(0), row(1), row(2), [0., 0., 0., 1.]])
    }
    pub(crate) fn moved(at: [f32; 3]) -> Self {
        Self::axes([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], at)
    }
    pub(crate) fn sized([x, y, z]: [f32; 3]) -> Self {
        Self::axes([[x, 0., 0.], [0., y, 0.], [0., 0., z]], [0.; 3])
    }
    pub(crate) fn turned_x(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self::axes([[1., 0., 0.], [0., c, s], [0., -s, c]], [0.; 3])
    }
    pub(crate) fn turned_y(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self::axes([[c, 0., -s], [0., 1., 0.], [s, 0., c]], [0.; 3])
    }
    pub(crate) fn turned_z(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self::axes([[c, s, 0.], [-s, c, 0.], [0., 0., 1.]], [0.; 3])
    }
    /// The view from `eye` to `target`, which looks along -z.
    pub(crate) fn look(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Self {
        let front = unit(sub(target, eye));
        let side = unit(cross(front, up));
        let top = cross(side, front);
        let row =
            |a: [f32; 3], sign: f32| [a[0] * sign, a[1] * sign, a[2] * sign, -sign * dot(a, eye)];
        Self([
            row(side, 1.),
            row(top, 1.),
            row(front, -1.),
            [0., 0., 0., 1.],
        ])
    }
    /// A lens; `angle` is the height of the view.
    pub(crate) fn lens(angle: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = (angle / 2.).tan().recip();
        let depth = (near - far).recip();
        Self([
            [f / aspect, 0., 0., 0.],
            [0., f, 0., 0.],
            [0., 0., (near + far) * depth, 2. * near * far * depth],
            [0., 0., -1., 0.],
        ])
    }
    pub(crate) fn times(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..4).map(|k| self.0[i][k] * other.0[k][j]).sum())
        }))
    }
    pub(crate) fn apply(&self, [x, y, z]: [f32; 3]) -> [f32; 4] {
        self.0
            .map(|row| row[0] * x + row[1] * y + row[2] * z + row[3])
    }
    pub(crate) fn point(&self, at: [f32; 3]) -> [f32; 3] {
        let [x, y, z, _] = self.apply(at);
        [x, y, z]
    }
    /// The same for a direction, which has no place.
    pub(crate) fn way(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.0[i][0] * x + self.0[i][1] * y + self.0[i][2] * z)
    }
    /// The turn back of a matrix that only turns.
    pub(crate) fn turn_back(&self) -> Self {
        Self::axes(
            std::array::from_fn(|i| [self.0[i][0], self.0[i][1], self.0[i][2]]),
            [0.; 3],
        )
    }
}
pub(crate) fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}
pub(crate) fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
pub(crate) fn scaled(a: [f32; 3], by: f32) -> [f32; 3] {
    a.map(|n| n * by)
}
pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn unit(a: [f32; 3]) -> [f32; 3] {
    let length = dot(a, a).sqrt();
    if length > 0. {
        scaled(a, length.recip())
    } else {
        a
    }
}

/// A picture on a surface, with smaller copies of itself.
#[derive(Debug)]
pub(crate) struct Texture {
    levels: Vec<Canvas>,
    pub(crate) opaque: bool,
}
impl Texture {
    pub(crate) fn new(picture: Canvas) -> Result<Self> {
        let mut texture = Self::plain(picture);
        while let Some(last) = texture.levels.last().filter(|c| c.size != [1, 1]) {
            let half = last.halved()?;
            texture.levels.push(half);
        }
        Ok(texture)
    }
    /// A picture without smaller copies.
    pub(crate) fn plain(picture: Canvas) -> Self {
        let opaque = picture.pixels.chunks_exact(4).all(|p| p[3] == 255);
        Self {
            levels: vec![picture],
            opaque,
        }
    }
    /// The colour at a place, between four pixels. `spread` is how far the
    /// neighbours on the screen lie from it.
    pub(crate) fn at(&self, uv: [f32; 2], spread: [[f32; 2]; 2], repeat: bool) -> [f32; 4] {
        let [w, h] = self.levels[0].size.map(|n| n as f32);
        let step = |d: [f32; 2]| (d[0] * w).powi(2) + (d[1] * h).powi(2);
        let level = 0.5 * step(spread[0]).max(step(spread[1])).max(1.).log2();
        let level = &self.levels[(level.round() as usize).min(self.levels.len() - 1)];
        level.between_pixels(uv, repeat)
    }
}
impl Canvas {
    /// The average of each two by two pixels, taken of the bytes as they are.
    fn halved(&self) -> Result<Self> {
        let mut half = Self::new(self.size.map(|n| (n / 2).max(1)), [0; 4])?;
        for (n, to) in half.pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = (
                (n as u32 % half.size[0]) as i32 * 2,
                (n as u32 / half.size[0]) as i32 * 2,
            );
            let near = |dx: i32, dy: i32| {
                self.pixel(
                    (x + dx).min(self.width() - 1),
                    (y + dy).min(self.height() - 1),
                )
                .unwrap_or_default()
                .map(u32::from)
            };
            let four = [near(0, 0), near(1, 0), near(0, 1), near(1, 1)];
            for (i, to) in to.iter_mut().enumerate() {
                *to = ((four.iter().map(|p| p[i]).sum::<u32>() + 2) / 4) as u8;
            }
        }
        Ok(half)
    }
    /// The colour between four pixels, at a place from 0 to 1.
    fn between_pixels(&self, [u, v]: [f32; 2], repeat: bool) -> [f32; 4] {
        let [w, h] = self.size.map(|n| n as i32);
        let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        let inside = |n: i32, size: i32| if repeat { n.rem_euclid(size) } else { n.clamp(0, size - 1) } as usize;
        let ([x0, x1], [y0, y1]) = (
            [x, x.saturating_add(1)].map(|n| inside(n, w)),
            [y, y.saturating_add(1)].map(|n| inside(n, h)),
        );
        let near = |x: usize, y: usize| {
            let at = (y * w as usize + x) * 4;
            <[u8; 4]>::try_from(&self.pixels[at..at + 4]).map_or([0.; 4], |p| p.map(f32::from))
        };
        let (a, b, c, d) = (near(x0, y0), near(x1, y0), near(x0, y1), near(x1, y1));
        std::array::from_fn(|i| {
            let (top, low) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
            top + (low - top) * fy
        })
    }
}

/// How the colour of a surface joins what is behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Join {
    Cover,
    Blend,
    Add,
}
#[derive(Clone, Copy)]
pub(crate) struct Style {
    pub(crate) cull: Cull,
    pub(crate) join: Join,
    /// Draws a surface that lies in another one in front of it.
    pub(crate) nudge: f32,
    /// Whether later surfaces can be hidden behind this one.
    pub(crate) solid: bool,
}
impl Style {
    pub(crate) const COVER: Self = Self {
        cull: Cull::Clockwise,
        join: Join::Cover,
        nudge: 0.,
        solid: true,
    };
    pub(crate) const BLEND: Self = Self {
        join: Join::Blend,
        ..Self::COVER
    };
}

/// A share of the rows of a picture and how far away each pixel is.
pub(crate) struct Band {
    pub(crate) canvas: Canvas,
    depth: Vec<f32>,
    /// The rows of the whole picture and the first one of this share.
    height: u32,
    top: u32,
}
impl Band {
    /// Of `of` shares the one with number `n`.
    pub(crate) fn new([w, h]: [u32; 2], [n, of]: [u32; 2], color: [u8; 4]) -> Result<Self> {
        let row = |n: u32| (u64::from(h) * u64::from(n) / u64::from(of)) as u32;
        let canvas = Canvas::new([w, row(n + 1) - row(n)], color)?;
        let depth = vec![1.; (canvas.size[0] * canvas.size[1]) as usize];
        Ok(Self {
            canvas,
            depth,
            height: h,
            top: row(n),
        })
    }
    /// A share of a picture that is there already.
    pub(crate) fn over(base: &Canvas, share: [u32; 2]) -> Result<Self> {
        let mut band = Self::new(base.size, share, [0; 4])?;
        let row = base.size[0] as usize * 4;
        let from = band.top as usize * row;
        let to = from + band.canvas.pixels.len();
        band.canvas.pixels.copy_from_slice(&base.pixels[from..to]);
        Ok(band)
    }
    /// Draws one triangle. `color` gets the attributes at a pixel and how they
    /// change to the right and down; it gives red, green, blue and alpha of up
    /// to 255, or nothing where the surface has a hole.
    pub(crate) fn triangle<const N: usize>(
        &mut self,
        corners: [([f32; 4], [f32; N]); 3],
        style: Style,
        color: impl Fn([f32; N], [f32; N], [f32; N]) -> Option<[f32; 4]>,
    ) {
        // The band is a picture of its own: its rows are stretched over all heights.
        let (all, own) = (self.height as f32, self.canvas.size[1] as f32);
        let (grow, shift) = (all / own, (2. * self.top as f32 + own - all) / own);
        let corners = corners.map(|([x, y, z, w], attributes)| Vertex {
            clip: [x, y * grow + w * shift, z, w],
            attributes,
        });
        let [w, h] = self.canvas.size.map(|n| n as usize);
        let (pixels, depth) = (&mut self.canvas.pixels, &mut self.depth);
        rasterize(corners, w, h, style.cull, |at, far, attributes, dx, dy| {
            let far = far - style.nudge;
            if far >= depth[at] {
                return;
            }
            let Some([r, g, b, a]) = color(attributes, dx, dy) else {
                return;
            };
            if style.solid {
                depth[at] = far;
            }
            let to = &mut pixels[at * 4..at * 4 + 4];
            let a = (a / 255.).clamp(0., 1.);
            for (to, from) in to.iter_mut().zip([r, g, b]) {
                let old = f32::from(*to);
                let new = match style.join {
                    Join::Cover => from,
                    Join::Blend => old + (from - old) * a,
                    Join::Add => old + from * a,
                };
                *to = (new + 0.5) as u8;
            }
        });
    }
    /// Colours the pixels where nothing was drawn. `color` gets the place in
    /// the whole picture, from -1 to 1 to the right and up.
    pub(crate) fn backdrop(&mut self, color: impl Fn([f32; 2]) -> [f32; 4]) {
        let w = self.canvas.size[0];
        for (at, _) in self.depth.iter().enumerate().filter(|(_, far)| **far >= 1.) {
            let (x, y) = (at as u32 % w, at as u32 / w + self.top);
            let place = [
                (x as f32 + 0.5) / w as f32 * 2. - 1.,
                1. - (y as f32 + 0.5) / self.height as f32 * 2.,
            ];
            let color = color(place).map(|c| (c + 0.5) as u8);
            self.canvas.pixels[at * 4..at * 4 + 3].copy_from_slice(&color[..3]);
        }
    }
}
/// Puts bands back together.
pub(crate) fn join(bands: &[Arc<Band>]) -> Option<Canvas> {
    let first = bands.first()?;
    let size = [first.canvas.size[0], first.height];
    let pixels = bands
        .iter()
        .flat_map(|b| b.canvas.pixels.iter().copied())
        .collect::<Vec<_>>();
    (pixels.len() == (size[0] * size[1] * 4) as usize).then_some(Canvas { size, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(share: [u32; 2]) -> Band {
        let mut band = Band::new([8, 9], share, [0, 0, 0, 255]).unwrap();
        let view = Matrix::lens(std::f32::consts::FRAC_PI_2, 8. / 9., 0.5, 100.)
            .times(&Matrix::look([0., 0., 2.], [0., 0., 0.], [0., 1., 0.]));
        let quad = |z: f32, size: f32| {
            let c = [[-size, size], [-size, -size], [size, size], [size, -size]];
            [[0, 1, 2], [2, 1, 3]]
                .map(|t| t.map(|i: usize| (view.apply([c[i][0], c[i][1], z]), [c[i][1]])))
        };
        // The nearer, smaller one is drawn first and stays.
        for (z, size, red) in [(0., 1., 200.), (-1., 9., 100.)] {
            for triangle in quad(z, size) {
                band.triangle(triangle, Style::COVER, |[y], _, _| {
                    Some([red, if y > 0.05 { 50. } else { 0. }, 0., 255.])
                });
            }
        }
        band
    }
    #[test]
    fn near_surfaces_hide_far_ones_and_bands_fit_together() {
        let whole = draw([0, 1]).canvas;
        assert_eq!(whole.pixel(0, 0), Some([100, 50, 0, 255]));
        assert_eq!(whole.pixel(4, 3), Some([200, 50, 0, 255]));
        assert_eq!(whole.pixel(4, 6), Some([200, 0, 0, 255]));
        assert_eq!(whole.pixel(0, 8), Some([100, 0, 0, 255]));
        let bands = (0..4).map(|n| Arc::new(draw([n, 4]))).collect::<Vec<_>>();
        assert_eq!(join(&bands), Some(whole));
    }
    #[test]
    fn smaller_copies_serve_far_surfaces() {
        let pixels = [[0, 0, 0, 255], [200, 0, 0, 255]].concat().repeat(2);
        let texture = Texture::new(Canvas {
            size: [2, 2],
            pixels,
        })
        .unwrap();
        assert!(texture.opaque);
        assert_eq!(texture.at([0.25, 0.5], [[0.; 2]; 2], false)[0], 0.);
        assert_eq!(texture.at([0., 0.5], [[0.; 2]; 2], true)[0], 100.);
        assert_eq!(
            texture.at([0.25, 0.5], [[1., 0.], [0., 1.]], false)[0],
            100.
        );
    }
}
