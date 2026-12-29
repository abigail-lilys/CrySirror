//! Pixels in memory and the copies that the drawing libraries make between
//! them. Rules as in xsystem4 `draw.c`; colour and alpha are always separate.
use anyhow::{Result, bail, ensure};
use crysirror_core::image_processing::{ImageInput, ImageResource};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Canvas {
    pub(crate) size: [u32; 2],
    /// Rows of red, green, blue, alpha.
    pub(crate) pixels: Vec<u8>,
}
/// A rectangle: left, top, width, height.
pub(crate) type Rect = [i32; 4];

fn mix(from: u8, to: u8, rate: u32) -> u8 {
    ((u32::from(from) * (255 - rate) + u32::from(to) * rate + 127) / 255) as u8
}
fn scale(value: u8, rate: u32) -> u8 {
    ((u32::from(value) * rate + 127) / 255).min(255) as u8
}
fn rate(value: i32) -> u32 {
    value.clamp(0, 255) as u32
}

/// Lays a colour over a pixel that may itself be clear.
pub(crate) fn lay(to: &mut [u8], color: [u8; 3], a: u32) {
    let below = u32::from(to[3]) * (255 - a) / 255;
    let sum = a + below;
    for (t, c) in to.iter_mut().zip(color) {
        *t = ((u32::from(c) * a + u32::from(*t) * below) / sum.max(1)) as u8;
    }
    to[3] = sum.min(255) as u8;
}

/// What a copy does with one pixel of the source and of the destination.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    /// Colour only.
    Color,
    /// Colour, dimmed.
    Bright(i32),
    Alpha,
    Both,
    /// Colour and alpha, where the source is not quite clear.
    Drawn,
    /// Colour, except where it is this one.
    Key([u8; 3]),
    /// Colour, where the source has at least this alpha.
    Border(u8),
    AlphaMax,
    /// Alpha of both, multiplied.
    AlphaMask,
    /// Colour, mixed at a constant rate.
    Blend(i32),
    /// Mixed by the source's alpha times a rate, with the source dimmed.
    BlendAlpha {
        rate: i32,
        bright: i32,
    },
    /// Laid over a picture that can itself be clear.
    Lay,
    /// One colour in the shape of the source's alpha.
    BlendColor {
        color: [u8; 3],
        rate: i32,
    },
    Screen,
    /// Light added where the destination has alpha.
    Add,
    /// Alpha alone, added or taken away.
    AlphaAdd,
    AlphaSub,
    Gray {
        alpha: bool,
    },
}
impl Mode {
    pub(crate) const BLEND_ALPHA: Self = Self::BlendAlpha {
        rate: 255,
        bright: 255,
    };

    pub(crate) fn apply(self, to: &mut [u8], from: [u8; 4]) {
        let over = |to: &mut [u8], color: [u8; 3], a: u32| {
            for (t, c) in to.iter_mut().zip(color) {
                *t = mix(*t, c, a);
            }
            let old = u32::from(to[3]);
            to[3] = (a * old / 255 + (255 - a) * old / 255).min(255) as u8;
        };
        let rgb = [from[0], from[1], from[2]];
        match self {
            Self::Color => to[..3].copy_from_slice(&rgb),
            Self::Bright(r) => to[..3].copy_from_slice(&rgb.map(|c| scale(c, rate(r)))),
            Self::Alpha => to[3] = from[3],
            Self::Both => to.copy_from_slice(&from),
            Self::Drawn => {
                if from[3] != 0 {
                    to.copy_from_slice(&from);
                }
            }
            Self::Key(key) => {
                if rgb != key {
                    to[..3].copy_from_slice(&rgb);
                }
            }
            Self::Border(least) => {
                if from[3] >= least {
                    to[..3].copy_from_slice(&rgb);
                }
            }
            Self::AlphaMax => to[3] = to[3].max(from[3]),
            Self::AlphaMask => to[3] = scale(to[3], from[3].into()),
            Self::Blend(r) => {
                for (t, c) in to.iter_mut().zip(rgb) {
                    *t = mix(*t, c, rate(r));
                }
            }
            Self::BlendAlpha { rate: r, bright } => {
                let a = u32::from(scale(from[3], rate(r)));
                over(to, rgb.map(|c| scale(c, rate(bright))), a);
            }
            Self::Lay => lay(to, rgb, from[3].into()),
            Self::BlendColor { color, rate: r } => {
                over(to, color, u32::from(scale(from[3], rate(r))))
            }
            Self::Screen => {
                for (t, c) in to.iter_mut().zip(rgb) {
                    *t = 255 - scale(255 - *t, 255 - u32::from(c));
                }
            }
            Self::Add => {
                let a = u32::from(to[3]);
                for (t, c) in to.iter_mut().zip(rgb) {
                    *t = t.saturating_add(scale(c, a));
                }
            }
            Self::AlphaAdd => to[3] = to[3].saturating_add(from[3]),
            Self::AlphaSub => to[3] = to[3].saturating_sub(from[3]),
            Self::Gray { alpha } => {
                let v = 0.299 * f32::from(from[0])
                    + 0.587 * f32::from(from[1])
                    + 0.114 * f32::from(from[2]);
                to[..3].fill(v.round() as u8);
                if alpha {
                    to[3] = from[3];
                }
            }
        }
    }
}

impl Canvas {
    pub(crate) fn new(size: [u32; 2], color: [u8; 4]) -> Result<Self> {
        ensure!(
            size.iter().all(|n| (1..=8192).contains(n)),
            "a picture of {} by {}",
            size[0],
            size[1]
        );
        Ok(Self {
            size,
            pixels: color.repeat(size[0] as usize * size[1] as usize),
        })
    }
    pub(crate) fn from_resource(image: &dyn ImageResource) -> Result<Self> {
        let out = Self {
            size: image.size(),
            pixels: image.rgba().to_vec(),
        };
        ensure!(
            out.pixels.len() == out.size[0] as usize * out.size[1] as usize * 4,
            "a picture's layout"
        );
        Ok(out)
    }
    pub(crate) fn from_input(input: &ImageInput) -> Result<Self> {
        match input {
            ImageInput::Solid { size, color } => Self::new(*size, *color),
            ImageInput::Resource(image) => Self::from_resource(image.as_ref()),
            _ => bail!("a picture that is not in memory"),
        }
    }
    pub(crate) fn width(&self) -> i32 {
        self.size[0] as i32
    }
    pub(crate) fn height(&self) -> i32 {
        self.size[1] as i32
    }
    pub(crate) fn bounds(&self) -> Rect {
        [0, 0, self.width(), self.height()]
    }
    fn at(&self, x: i32, y: i32) -> Option<usize> {
        ((0..self.width()).contains(&x) && (0..self.height()).contains(&y))
            .then(|| (y as usize * self.size[0] as usize + x as usize) * 4)
    }
    pub(crate) fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        let at = self.at(x, y)?;
        self.pixels[at..at + 4].try_into().ok()
    }
    pub(crate) fn with(&mut self, x: i32, y: i32, change: impl FnOnce(&mut [u8])) {
        if let Some(at) = self.at(x, y) {
            change(&mut self.pixels[at..at + 4]);
        }
    }
    /// Copies a rectangle; what falls outside either picture is left out.
    pub(crate) fn copy(&mut self, to: [i32; 2], from: &Self, rect: Rect, mode: Mode) {
        self.copy_turned(to, from, rect, [false, false], mode);
    }
    /// Copies a rectangle, turned over left to right or top to bottom.
    pub(crate) fn copy_turned(
        &mut self,
        [dx, dy]: [i32; 2],
        from: &Self,
        [sx, sy, w, h]: Rect,
        turn: [bool; 2],
        mode: Mode,
    ) {
        let (dx, dy, sx, sy, w, h) = (
            i64::from(dx),
            i64::from(dy),
            i64::from(sx),
            i64::from(sy),
            i64::from(w),
            i64::from(h),
        );
        // Only the part that meets the destination is walked.
        for y in (-dy).max(0)..h.min(i64::from(self.size[1]) - dy) {
            let from_y = sy + if turn[1] { h - 1 - y } else { y };
            for x in (-dx).max(0)..w.min(i64::from(self.size[0]) - dx) {
                let from_x = sx + if turn[0] { w - 1 - x } else { x };
                let (Ok(from_x), Ok(from_y)) = (i32::try_from(from_x), i32::try_from(from_y))
                else {
                    continue;
                };
                if let Some(p) = from.pixel(from_x, from_y) {
                    self.with((dx + x) as i32, (dy + y) as i32, |t| mode.apply(t, p));
                }
            }
        }
    }
    /// Copies one rectangle onto another of a different size.
    pub(crate) fn stretch(
        &mut self,
        [dx, dy, dw, dh]: Rect,
        from: &Self,
        [sx, sy, sw, sh]: Rect,
        mode: Mode,
    ) {
        if dw <= 0 || dh <= 0 || sw <= 0 || sh <= 0 {
            return;
        }
        let source = |n: i64, from: i32, size: i32, to: i32| {
            i64::from(from) + ((2 * n + 1) * i64::from(size)) / (2 * i64::from(to))
        };
        let (left, top) = (i64::from(dx), i64::from(dy));
        for y in (-top).max(0)..i64::from(dh).min(i64::from(self.size[1]) - top) {
            let from_y = source(y, sy, sh, dh);
            for x in (-left).max(0)..i64::from(dw).min(i64::from(self.size[0]) - left) {
                let from_x = source(x, sx, sw, dw);
                let (Ok(from_x), Ok(from_y)) = (i32::try_from(from_x), i32::try_from(from_y))
                else {
                    continue;
                };
                if let Some(p) = from.pixel(from_x, from_y) {
                    self.with((left + x) as i32, (top + y) as i32, |t| mode.apply(t, p));
                }
            }
        }
    }
    /// The colour between four pixels; places outside take the nearest edge.
    fn between(&self, x: f32, y: f32) -> [u8; 4] {
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let near = |dx, dy| {
            let clamp =
                |n: f32, d: i32, size: i32| (n.floor() as i32).saturating_add(d).clamp(0, size - 1);
            self.pixel(clamp(x, dx, self.width()), clamp(y, dy, self.height()))
                .unwrap_or_default()
                .map(f32::from)
        };
        let [a, b, c, d] = [near(0, 0), near(1, 0), near(0, 1), near(1, 1)];
        std::array::from_fn(|i| {
            let (top, low) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
            (top + (low - top) * fy + 0.5) as u8
        })
    }
    /// Draws a picture between four corners, as two triangles from the first.
    /// A corner is its place here and its place in the picture.
    pub(crate) fn corners(&mut self, from: &Self, corners: [[f32; 4]; 4], mode: Mode) {
        if from.pixels.is_empty() || corners.iter().flatten().any(|n| !n.is_finite()) {
            return;
        }
        for [a, b, c] in [[0, 1, 2], [0, 2, 3]].map(|t| t.map(|i| corners[i])) {
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
            if area == 0.0 {
                continue;
            }
            let range = |axis: usize, size: i32| {
                let all = [a[axis], b[axis], c[axis]];
                let low = all.into_iter().fold(f32::MAX, f32::min).floor().max(0.0) as i32;
                low..(all.into_iter().fold(f32::MIN, f32::max).ceil() as i32).min(size)
            };
            for y in range(1, self.height()) {
                for x in range(0, self.width()) {
                    let (px, py) = (x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]);
                    let v = (px * (c[1] - a[1]) - (c[0] - a[0]) * py) / area;
                    let w = ((b[0] - a[0]) * py - px * (b[1] - a[1])) / area;
                    if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
                        let at = |i: usize| a[i] + (b[i] - a[i]) * v + (c[i] - a[i]) * w;
                        let p = from.between(at(2), at(3));
                        self.with(x, y, |t| mode.apply(t, p));
                    }
                }
            }
        }
    }
    /// Fills a rectangle as if from a picture of one colour.
    pub(crate) fn fill(&mut self, [x, y, w, h]: Rect, color: [u8; 4], mode: Mode) {
        for y in y.max(0)..y.saturating_add(h).min(self.height()) {
            for x in x.max(0)..x.saturating_add(w).min(self.width()) {
                self.with(x, y, |t| mode.apply(t, color));
            }
        }
    }
    /// Draws a line of single pixels.
    pub(crate) fn line(
        &mut self,
        [x0, y0]: [i32; 2],
        [x1, y1]: [i32; 2],
        mut dot: impl FnMut(&mut [u8]),
    ) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (step_x, step_y) = ((x1 - x0).signum(), (y1 - y0).signum());
        let (mut x, mut y, mut error) = (x0, y0, dx + dy);
        loop {
            self.with(x, y, &mut dot);
            if (x, y) == (x1, y1) {
                return;
            }
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                x += step_x;
            }
            if twice <= dx {
                error += dx;
                y += step_y;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pixels: &[[u8; 4]]) -> Canvas {
        Canvas {
            size: [pixels.len() as u32, 1],
            pixels: pixels.concat(),
        }
    }

    #[test]
    fn a_picture_between_four_corners() {
        let from = row(&[[10, 20, 30, 1], [40, 50, 60, 1]]);
        let mut to = Canvas::new([4, 2], [0, 0, 0, 9]).unwrap();
        // Turned over left to right, one pixel in from the left.
        to.corners(
            &from,
            [
                [3.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 2.0, 0.0],
                [1.0, 1.0, 2.0, 1.0],
                [3.0, 1.0, 0.0, 1.0],
            ],
            Mode::Color,
        );
        assert_eq!(
            [0, 1, 2, 3].map(|x| to.pixel(x, 0).unwrap()),
            [[0, 0, 0, 9], [40, 50, 60, 9], [10, 20, 30, 9], [0, 0, 0, 9]]
        );
        assert_eq!(to.pixel(1, 1), Some([0, 0, 0, 9]));
        to.corners(&from, [[f32::NAN; 4]; 4], Mode::Color);
    }
    #[test]
    fn copies_keep_colour_and_alpha_apart() {
        let from = row(&[[10, 20, 30, 128], [40, 50, 60, 255]]);
        let base = Canvas::new([2, 1], [100, 100, 100, 7]).unwrap();
        let after = |mode| {
            let mut to = base.clone();
            to.copy([0, 0], &from, [0, 0, 2, 1], mode);
            to
        };
        assert_eq!(after(Mode::Color), row(&[[10, 20, 30, 7], [40, 50, 60, 7]]));
        assert_eq!(
            after(Mode::Alpha),
            row(&[[100, 100, 100, 128], [100, 100, 100, 255]])
        );
        assert_eq!(after(Mode::Both), from);
        assert_eq!(
            after(Mode::Key([10, 20, 30])).pixel(0, 0),
            Some([100, 100, 100, 7])
        );
        assert_eq!(
            after(Mode::Border(200)).pixel(0, 0),
            Some([100, 100, 100, 7])
        );
        assert_eq!(after(Mode::Blend(255)).pixel(1, 0), Some([40, 50, 60, 7]));
        assert_eq!(
            after(Mode::BLEND_ALPHA).pixel(1, 0).unwrap()[..3],
            [40, 50, 60]
        );
        assert_eq!(after(Mode::Bright(0)).pixel(1, 0), Some([0, 0, 0, 7]));
        assert_eq!(after(Mode::Screen).pixel(0, 0).unwrap()[0], 106);
    }
    #[test]
    fn turned_stretched_and_clipped_copies() {
        let from = row(&[[1, 0, 0, 1], [2, 0, 0, 2], [3, 0, 0, 3]]);
        let red = |c: &Canvas| c.pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        let mut to = Canvas::new([3, 1], [0; 4]).unwrap();
        to.copy_turned([0, 0], &from, [0, 0, 3, 1], [true, false], Mode::Both);
        assert_eq!(red(&to), [3, 2, 1]);
        let mut to = Canvas::new([6, 1], [0; 4]).unwrap();
        to.stretch([0, 0, 6, 1], &from, [0, 0, 3, 1], Mode::Both);
        assert_eq!(red(&to), [1, 1, 2, 2, 3, 3]);
        let mut to = Canvas::new([2, 1], [9; 4]).unwrap();
        to.copy([-2, 0], &from, [0, 0, 3, 1], Mode::Both);
        assert_eq!(red(&to), [3, 9]);
        to.copy(
            [i32::MIN, i32::MAX],
            &from,
            [i32::MAX, 0, i32::MAX, i32::MAX],
            Mode::Both,
        );
        to.fill([1, 0, i32::MAX, i32::MAX], [5; 4], Mode::Both);
        assert_eq!(red(&to), [3, 5]);
    }
}
