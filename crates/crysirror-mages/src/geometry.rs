// SPDX-License-Identifier: MPL-2.0
//! Rectangles and flat transforms in design pixels.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

pub const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2 { x, y }
}

impl Add for Vec2 {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        vec2(self.x + other.x, self.y + other.y)
    }
}

impl Sub for Vec2 {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        vec2(self.x - other.x, self.y - other.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Self;
    fn mul(self, scale: f32) -> Self {
        vec2(self.x * scale, self.y * scale)
    }
}

impl Neg for Vec2 {
    type Output = Self;
    fn neg(self) -> Self {
        vec2(-self.x, -self.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub const fn position(self) -> Vec2 {
        vec2(self.x, self.y)
    }

    pub const fn at(self, position: Vec2) -> Self {
        rect(position.x, position.y, self.w, self.h)
    }

    pub fn moved(self, by: Vec2) -> Self {
        self.at(self.position() + by)
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn center(self) -> Vec2 {
        vec2(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(self, point: Vec2) -> bool {
        (self.x..=self.right()).contains(&point.x) && (self.y..=self.bottom()).contains(&point.y)
    }

    /// The smallest rectangle around both.
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let (right, bottom) = (
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        );
        rect(x, y, right - x, bottom - y)
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        (right > x && bottom > y).then(|| rect(x, y, right - x, bottom - y))
    }
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f32; 6]);

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub const fn translate(by: Vec2) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, by.x, by.y])
    }

    pub const fn scale(x: f32, y: f32) -> Self {
        Self([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    /// The turn by script angles (65536 to a circle) about X, then Y, then Z, seen
    /// from straight ahead.
    pub fn rotate(x: i32, y: i32, z: i32) -> Self {
        let turn = |angle: i32| angle as f32 * std::f32::consts::TAU / 65536.0;
        let ((sx, cx), (sy, cy), (sz, cz)) =
            (turn(x).sin_cos(), turn(y).sin_cos(), turn(z).sin_cos());
        Self([
            cz * cy,
            sz * cy,
            cz * sy * sx - sz * cx,
            sz * sy * sx + cz * cx,
            0.0,
            0.0,
        ])
    }

    /// First `inner`, then `self`.
    pub fn after(self, inner: Self) -> Self {
        let ([a, b, c, d, e, f], [ia, ib, ic, id, ie, i_f]) = (self.0, inner.0);
        Self([
            a * ia + c * ib,
            b * ia + d * ib,
            a * ic + c * id,
            b * ic + d * id,
            a * ie + c * i_f + e,
            b * ie + d * i_f + f,
        ])
    }

    /// Scales about `scaled`, turns about `turned`, then moves.
    pub fn about(scaled: Vec2, scale: Vec2, turned: Vec2, rotation: Self, by: Vec2) -> Self {
        Self::translate(turned + by)
            .after(rotation)
            .after(Self::translate(scaled - turned))
            .after(Self::scale(scale.x, scale.y))
            .after(Self::translate(-scaled))
    }

    pub fn apply(self, point: Vec2) -> Vec2 {
        let [a, b, c, d, e, f] = self.0;
        vec2(a * point.x + c * point.y + e, b * point.x + d * point.y + f)
    }
}

pub fn smoothstep(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}
