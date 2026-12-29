//! Places in space, seen from the front, and pictures that stand in them.
use super::{scene::Rect, shelf::Shown};
use std::sync::Arc;

/// Columns of a matrix over x, y, z and 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Matrix(pub(super) [[f32; 4]; 4]);
impl Matrix {
    pub(super) const ONE: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    pub(super) fn then(self, inner: Self) -> Self {
        Self(
            inner.0.map(|column| {
                [0, 1, 2, 3].map(|row| (0..4).map(|i| self.0[i][row] * column[i]).sum())
            }),
        )
    }
    pub(super) fn moved(self, x: f32, y: f32) -> Self {
        let mut by = Self::ONE;
        (by.0[3][0], by.0[3][1]) = (x, y);
        self.then(by)
    }
    pub(super) fn scaled(self, x: f32, y: f32) -> Self {
        let mut by = Self::ONE;
        (by.0[0][0], by.0[1][1]) = (x, y);
        self.then(by)
    }
    /// Turns by degrees about an axis: 0 is x, 1 is y, 2 is z.
    pub(super) fn turned(self, axis: usize, degrees: f32) -> Self {
        if degrees == 0.0 {
            return self;
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut by = Self::ONE;
        (by.0[a][a], by.0[a][b], by.0[b][a], by.0[b][b]) = (cos, sin, -sin, cos);
        self.then(by)
    }
    /// What it does to places on the screen: x and y of both axes and of the origin.
    pub(super) fn flat(self) -> [f32; 6] {
        let m = &self.0;
        [m[0][0], m[0][1], m[1][0], m[1][1], m[3][0], m[3][1]]
    }
}

/// How colours meet what is behind them.
pub(super) const NORMAL: i32 = 0;
pub(super) const ADD: i32 = 1;
pub(super) const MULTIPLY: i32 = 2;
pub(super) const SCREEN: i32 = 3;

/// A picture on the screen.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sheet {
    pub(super) picture: Arc<Shown>,
    /// The part of the picture that shows.
    pub(super) crop: Rect,
    /// From pixels of the picture to the screen, as [`Matrix::flat`] gives it.
    pub(super) place: [f32; 6],
    pub(super) alpha: f32,
    pub(super) add: [f32; 3],
    pub(super) multiply: [f32; 3],
    pub(super) filter: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_moved_turned_and_scaled_from_the_inside_out() {
        let at = |m: Matrix, x: f32, y: f32| {
            let [a, b, c, d, e, f] = m.flat();
            [a * x + c * y + e, b * x + d * y + f].map(|v| (v * 1000.0).round() / 1000.0)
        };
        let m = Matrix::ONE
            .moved(10.0, 20.0)
            .turned(2, 90.0)
            .scaled(2.0, 3.0);
        assert_eq!(at(m, 1.0, 0.0), [10.0, 22.0]);
        assert_eq!(at(m, 0.0, 1.0), [7.0, 20.0]);
        // Seen from the front, a turn about an upright axis makes a thing narrower.
        assert_eq!(at(Matrix::ONE.turned(1, 60.0), 2.0, 5.0), [1.0, 5.0]);
        assert_eq!(at(Matrix::ONE.turned(0, 60.0), 2.0, 6.0), [2.0, 3.0]);
        assert_eq!(
            at(Matrix::ONE.turned(0, 90.0).turned(1, 90.0), 1.0, 0.0),
            [0.0, 1.0]
        );
    }
}
