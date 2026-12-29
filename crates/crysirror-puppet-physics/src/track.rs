// SPDX-License-Identifier: MPL-2.0
//! Smoothed velocity and acceleration of a moving anchor, the input of
//! inertia-driven springs (LivLiv `Puppet::stepPhysics` hair drive,
//! `Sway::step`, `stepChains`).
use serde::{Deserialize, Serialize};

/// One axis: position, smoothed velocity and smoothed acceleration.
/// `inv` is 1 / step, `ks` the smoothing factor.
pub fn smooth_axis(position: &mut f64, velocity: &mut f64, acceleration: &mut f64, new: f64, inv: f64, ks: f64) {
    let v = *velocity + ((new - *position) * inv - *velocity) * ks;
    *acceleration += ((v - *velocity) * inv - *acceleration) * ks;
    *position = new;
    *velocity = v;
}

/// A 2D anchor tracked with velocity and acceleration both smoothed at
/// `min(1, dt * 25)` (LivLiv hair drive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SmoothTracker {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub ax: f64,
    pub ay: f64,
    pub started: bool,
}
impl SmoothTracker {
    pub fn update(&mut self, p: [f64; 2], dt: f64) {
        if !self.started {
            *self = Self { x: p[0], y: p[1], started: true, ..Self::default() };
        }
        let inv = 1. / dt.max(1e-4);
        let ks = (dt * 25.).min(1.);
        smooth_axis(&mut self.x, &mut self.vx, &mut self.ax, p[0], inv, ks);
        smooth_axis(&mut self.y, &mut self.vy, &mut self.ay, p[1], inv, ks);
    }
}

/// A 2D anchor with raw velocity and acceleration smoothed at
/// `min(1, dt * 30)` (LivLiv chain roots).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RootTracker {
    pub position: [f64; 2],
    pub velocity: [f64; 2],
    pub acceleration: [f64; 2],
    pub started: bool,
}
impl RootTracker {
    pub fn update(&mut self, p: [f64; 2], dt: f64) {
        if !self.started {
            *self = Self { position: p, started: true, ..Self::default() };
        }
        let v = [(p[0] - self.position[0]) / dt, (p[1] - self.position[1]) / dt];
        let ks = (dt * 30.).min(1.);
        for k in 0..2 {
            self.acceleration[k] += ((v[k] - self.velocity[k]) / dt - self.acceleration[k]) * ks;
        }
        self.position = p;
        self.velocity = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_steady_motion_reaches_its_velocity_without_acceleration() {
        let mut t = SmoothTracker::default();
        let mut r = RootTracker::default();
        for i in 0..400 {
            let p = [f64::from(i) * 0.1, 0.];
            t.update(p, 0.01);
            r.update(p, 0.01);
        }
        assert!((t.vx - 10.).abs() < 1e-3 && t.ax.abs() < 1e-3);
        assert!((r.velocity[0] - 10.).abs() < 1e-6 && r.acceleration[0].abs() < 1e-3);
    }
}
