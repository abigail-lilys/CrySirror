// SPDX-License-Identifier: MPL-2.0
//! Cell grids for tile maps: conversion between cell indices and grid-local
//! space for rectangular, hexagonal and isometric layouts.
//!
//! Cells may be fractional. A rectangular or isometric cell position is the
//! cell's minimum corner; a hexagonal one is its centre. Hexagons are
//! point-topped with odd rows shifted right by half a cell; `Swizzle` turns
//! them flat-topped or moves the grid to another plane.
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellShape {
    #[default]
    Rectangle,
    Hexagon,
    Isometric,
    /// Isometric cells whose z index also raises them along y.
    IsometricZAsY,
}

/// Order in which the grid's x, y and z land on the local axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Swizzle {
    #[default]
    Xyz,
    Xzy,
    Yxz,
    Yzx,
    Zxy,
    Zyx,
}

impl Swizzle {
    /// Output component `i` takes input component `axes()[i]`.
    const fn axes(self) -> [usize; 3] {
        match self {
            Self::Xyz => [0, 1, 2],
            Self::Xzy => [0, 2, 1],
            Self::Yxz => [1, 0, 2],
            Self::Yzx => [1, 2, 0],
            Self::Zxy => [2, 0, 1],
            Self::Zyx => [2, 1, 0],
        }
    }
    pub fn apply(self, v: Vec3) -> Vec3 {
        let p = self.axes();
        Vec3::new(v[p[0]], v[p[1]], v[p[2]])
    }
    pub fn invert(self, v: Vec3) -> Vec3 {
        let mut out = Vec3::ZERO;
        for (i, p) in self.axes().into_iter().enumerate() {
            out[p] = v[i];
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellGrid {
    pub shape: CellShape,
    pub swizzle: Swizzle,
    pub cell_size: Vec3,
    pub cell_gap: Vec3,
}

impl Default for CellGrid {
    fn default() -> Self {
        Self { shape: CellShape::Rectangle, swizzle: Swizzle::Xyz, cell_size: Vec3::new(1.0, 1.0, 0.0), cell_gap: Vec3::ZERO }
    }
}

/// Vertical distance between hexagon rows, in cell heights.
const HEX_ROW: f32 = 0.75;

fn divide(a: f32, b: f32) -> f32 {
    if b == 0.0 { 0.0 } else { a / b }
}

fn odd(row: f32) -> f32 {
    row.rem_euclid(2.0)
}

impl CellGrid {
    pub fn pitch(&self) -> Vec3 {
        self.cell_size + self.cell_gap
    }

    pub fn cell_to_local(&self, cell: Vec3) -> Vec3 {
        let p = self.pitch();
        let v = match self.shape {
            CellShape::Rectangle => cell * p,
            CellShape::Hexagon => {
                let row = cell.y.floor();
                Vec3::new((cell.x + 0.5 * odd(row)) * p.x, cell.y * HEX_ROW * p.y, cell.z * p.z)
            }
            CellShape::Isometric | CellShape::IsometricZAsY => {
                let rise = if self.shape == CellShape::IsometricZAsY { cell.z } else { 0.0 };
                Vec3::new((cell.x - cell.y) * 0.5 * p.x, (cell.x + cell.y + rise) * 0.5 * p.y, cell.z * p.z)
            }
        };
        self.swizzle.apply(v)
    }

    /// Fractional cell containing `local`. For hexagons this is the nearest
    /// centre plus the remaining offset, so rounding returns the cell.
    pub fn local_to_cell(&self, local: Vec3) -> Vec3 {
        let p = self.pitch();
        let v = self.swizzle.invert(local);
        let z = divide(v.z, p.z);
        match self.shape {
            CellShape::Rectangle => Vec3::new(divide(v.x, p.x), divide(v.y, p.y), z),
            CellShape::Hexagon => {
                let cell = self.nearest_hexagon(v.x, v.y);
                let center = Vec3::new((cell.0 + 0.5 * odd(cell.1)) * p.x, cell.1 * HEX_ROW * p.y, 0.0);
                Vec3::new(cell.0 + divide(v.x - center.x, p.x), cell.1 + divide(v.y - center.y, HEX_ROW * p.y), z)
            }
            CellShape::Isometric | CellShape::IsometricZAsY => {
                let rise = if self.shape == CellShape::IsometricZAsY { z.floor() } else { 0.0 };
                let (a, b) = (divide(v.x, p.x), divide(v.y, p.y) - 0.5 * rise);
                Vec3::new(b + a, b - a, z)
            }
        }
    }

    /// Whole cell containing `local`.
    pub fn cell_at(&self, local: Vec3) -> Vec3 {
        if self.shape == CellShape::Hexagon {
            let v = self.swizzle.invert(local);
            let (x, y) = self.nearest_hexagon(v.x, v.y);
            return Vec3::new(x, y, divide(v.z, self.pitch().z).floor());
        }
        self.local_to_cell(local).floor()
    }

    /// Offset from a cell's position to its centre, in cells.
    pub fn cell_center(&self) -> Vec3 {
        if self.shape == CellShape::Hexagon { Vec3::ZERO } else { Vec3::new(0.5, 0.5, 0.0) }
    }

    /// Outline of one cell around `cell_to_local(cell)`, in local space.
    pub fn outline(&self, cell: Vec3) -> Vec<Vec3> {
        let s = self.cell_size;
        let at = self.swizzle.invert(self.cell_to_local(cell));
        let offsets: &[(f32, f32)] = match self.shape {
            CellShape::Rectangle => &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            CellShape::Hexagon => &[(0.0, -0.5), (0.5, -0.25), (0.5, 0.25), (0.0, 0.5), (-0.5, 0.25), (-0.5, -0.25)],
            CellShape::Isometric | CellShape::IsometricZAsY => &[(0.0, 0.0), (0.5, 0.5), (0.0, 1.0), (-0.5, 0.5)],
        };
        offsets.iter().map(|&(x, y)| self.swizzle.apply(at + Vec3::new(x * s.x, y * s.y, 0.0))).collect()
    }

    /// Local bounds (minimum, maximum) of the cells `min..max`.
    pub fn bounds(&self, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let mut add = |p: Vec3| {
            lo = lo.min(p);
            hi = hi.max(p);
        };
        if self.shape == CellShape::Hexagon {
            if max.cmple(min).any() && (max.x <= min.x || max.y <= min.y) {
                let p = self.cell_to_local(min);
                return (p, p);
            }
            // Row parity shifts the ends, so take the first two and last two rows.
            for y in [min.y, min.y + 1.0, max.y - 2.0, max.y - 1.0] {
                if y < min.y || y >= max.y {
                    continue;
                }
                for x in [min.x, max.x - 1.0] {
                    for z in [min.z, max.z] {
                        self.outline(Vec3::new(x, y, z)).into_iter().for_each(&mut add);
                    }
                }
            }
        } else {
            for i in 0..8 {
                let pick = |bit: usize, a: f32, b: f32| if i >> bit & 1 == 0 { a } else { b };
                add(self.cell_to_local(Vec3::new(pick(0, min.x, max.x), pick(1, min.y, max.y), pick(2, min.z, max.z))));
            }
        }
        (lo, hi)
    }

    fn nearest_hexagon(&self, x: f32, y: f32) -> (f32, f32) {
        let p = self.pitch();
        // Axial coordinates, rounded in cube space.
        let row = divide(y, HEX_ROW * p.y);
        let q = divide(x, p.x) - row * 0.5;
        let s = -q - row;
        let (mut rq, mut rr, rs) = (q.round(), row.round(), s.round());
        let (dq, dr, ds) = ((rq - q).abs(), (rr - row).abs(), (rs - s).abs());
        if dq > dr && dq > ds {
            rq = -rr - rs;
        } else if dr > ds {
            rr = -rq - rs;
        }
        (rq + (rr - odd(rr)) * 0.5, rr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(shape: CellShape, swizzle: Swizzle) -> CellGrid {
        CellGrid { shape, swizzle, cell_size: Vec3::new(1.0, 0.5, 1.0), cell_gap: Vec3::new(0.25, 0.0, 0.0) }
    }

    #[test]
    fn every_layout_finds_the_cell_it_placed() {
        for shape in [CellShape::Rectangle, CellShape::Hexagon, CellShape::Isometric, CellShape::IsometricZAsY] {
            for swizzle in [Swizzle::Xyz, Swizzle::Xzy, Swizzle::Yxz, Swizzle::Yzx, Swizzle::Zxy, Swizzle::Zyx] {
                let g = grid(shape, swizzle);
                for (x, y, z) in [(0.0, 0.0, 0.0), (3.0, -2.0, 1.0), (-4.0, 5.0, 2.0), (-1.0, -3.0, 0.0)] {
                    let cell = Vec3::new(x, y, z);
                    let inside = g.cell_to_local(cell + g.cell_center()) + swizzle.apply(Vec3::new(0.05, 0.03, 0.02));
                    assert_eq!(g.cell_at(inside), cell, "{shape:?} {swizzle:?}");
                }
            }
        }
    }

    #[test]
    fn hexagon_rows_interlock() {
        let g = CellGrid { shape: CellShape::Hexagon, cell_size: Vec3::ONE, ..CellGrid::default() };
        assert_eq!(g.cell_to_local(Vec3::new(2.0, 1.0, 0.0)), Vec3::new(2.5, 0.75, 0.0));
        assert_eq!(g.cell_to_local(Vec3::new(2.0, -1.0, 0.0)), Vec3::new(2.5, -0.75, 0.0));
        let (lo, hi) = g.bounds(Vec3::ZERO, Vec3::new(2.0, 2.0, 0.0));
        assert_eq!((lo, hi), (Vec3::new(-0.5, -0.5, 0.0), Vec3::new(2.0, 1.25, 0.0)));
    }

    #[test]
    fn isometric_cells_step_along_both_diagonals() {
        let g = CellGrid { shape: CellShape::IsometricZAsY, cell_size: Vec3::new(1.0, 0.5, 1.0), ..CellGrid::default() };
        assert_eq!(g.cell_to_local(Vec3::X), Vec3::new(0.5, 0.25, 0.0));
        assert_eq!(g.cell_to_local(Vec3::Y), Vec3::new(-0.5, 0.25, 0.0));
        assert_eq!(g.cell_to_local(Vec3::Z), Vec3::new(0.0, 0.25, 1.0));
    }
}
