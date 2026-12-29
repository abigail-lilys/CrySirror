// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! LivLiv secondary shaping: facial relief, shoulder and torso twist, talk
//! coupling, the full-body hips and hem wave, brow curves, long-hair sway
//! weights and the coverage fields that limit them. Rust adaptation of
//! wamsoft/krkrlivliv 167b98e4e495274f8a39b3aad992563d3035758b,
//! `src/core/Dynamics.{h,cpp}` (a C++ port of the LivLiv Player runtime,
//! Apache-2.0, Copyright 2026 LivLiv; notices in
//! docs/third-party/livliv-{notice,license}.txt). The springs of the same
//! file are in [`crate::chain`].
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

type Vec2 = [f64; 2];
type Vec3 = [f64; 3];

fn clampd(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}
fn clamp01(v: f64) -> f64 {
    clampd(v, 0., 1.)
}
fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3. - 2. * t)
}
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

pub fn facial_relief_z(u: f64, v: f64, g: f64, sy: f64) -> f64 {
    if !(g > 0.) || u.abs() > 1.18 || v < -0.78 || v > 1.08 {
        return 0.;
    }
    let bell = |a: f64, b: f64| (-(a * a + b * b)).exp();
    let au = u.abs();
    let nose = 0.155 * bell(u / 0.23, (v - 0.16) / 0.27);
    let mouth = 0.082 * bell(u / 0.34, (v - 0.56) / 0.26);
    let cheek = 0.068 * bell((au - 0.52) / 0.34, (v - 0.28) / 0.30);
    let brow = 0.036 * bell(u / 0.64, (v + 0.26) / 0.18);
    let mut keep = 0.;
    if sy.abs() > 0.03 && u * sy > 0. {
        keep = 0.075 * 1f64.min(sy.abs() / 0.35) * bell((au - 0.52) / 0.20, (v - 0.02) / 0.20);
    }
    (nose + mouth + cheek + brow + keep) * g
}
pub fn glasses_relief_z(u: f64, g: f64) -> f64 {
    if !(g > 0.) {
        return 0.;
    }
    let au = 1.1f64.min(u.abs());
    (0.058 * (-(au * au) / (0.48 * 0.48)).exp() - 0.014 * smooth(0.45, 0.90, au)) * g
}
pub fn shoulder_twist_dy(u: f64, t: f64, yaw: f64, head_ry: f64, gain: f64) -> f64 {
    if !(t > 0.) || yaw == 0. || !(gain > 0.) {
        return 0.;
    }
    -yaw * u * 0.036 * head_ry * t.powf(1.35) * gain
}
pub fn full_body_torso_twist(u: f64, t: f64, yaw: f64, bw: f64, head_ry: f64, g: f64) -> Vec2 {
    if !(t > 0.) || yaw == 0. || !(g > 0.) {
        return [0., 0.];
    }
    let (t1, t2, au) = (t.powf(1.12), t.powf(1.35), u.abs());
    let compress = if u * yaw > 0. { -0.145 * yaw.abs() * g } else { 0.042 * yaw.abs() * g };
    [yaw * bw * (0.26 * (1. - 0.14 * au * au) * t1) + u * bw * compress * t1, -yaw * u * 0.048 * head_ry * t2 * g]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TalkCoupling {
    pub eye_happy_squint: f64,
    pub brow_speech_lift: f64,
    pub iris_emotion_scale: f64,
    pub cheek_lift_px: f64,
}
impl Default for TalkCoupling {
    fn default() -> Self {
        Self { eye_happy_squint: 0., brow_speech_lift: 0., iris_emotion_scale: 1., cheek_lift_px: 0. }
    }
}
/// `computeTalkCoupling` from the mouth, smile and vowel parameters.
pub fn compute_talk_coupling(mouth_open: f64, smile: f64, vowel: f64, time: f64, fh: f64, physics_scale: f64, talk: f64) -> TalkCoupling {
    let mut o = TalkCoupling::default();
    let g = 1.5f64.min(talk * physics_scale);
    if !(g > 0.) {
        return o;
    }
    let (mo, sm, wide) = (clamp01(mouth_open), clamp01(smile), 0f64.max(vowel));
    let warmth = 1f64.min(sm * 0.85 + mo * (0.28 + 0.22 * wide));
    o.eye_happy_squint = warmth * 0.075 * g;
    o.brow_speech_lift = (mo * 0.16 + sm * 0.10) * g;
    o.iris_emotion_scale = 1. + warmth * 0.026 * g + if time > 0. { (time * 2.2).sin() * 0.008 * g } else { 0. };
    o.cheek_lift_px = warmth * 0.015 * fh * g;
    o
}

/// The body points of a full-body model, `[x, y, confidence]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BodyAnchors {
    pub hip_l: Vec3,
    pub hip_r: Vec3,
    pub ankle_l: Vec3,
    pub ankle_r: Vec3,
    pub knee_l: Option<Vec3>,
    pub knee_r: Option<Vec3>,
    pub ground_y: f64,
    pub hem_y: Option<f64>,
    pub hem_x: Option<Vec2>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FullBody {
    pub hx: f64,
    pub hy: f64,
    pub ankle_y: f64,
    pub ax: f64,
    pub ay: f64,
    pub ground_y: f64,
    pub fw: f64,
    pub uw: f64,
    pub uh: f64,
    pub knee_y: f64,
}
/// `fullBodyOf` from the face box, the body points and the frame box.
pub fn full_body_of(face: [f64; 4], b: &BodyAnchors, frame: Option<[f64; 4]>, cw: f64, ch: f64) -> FullBody {
    let mut f = FullBody { fw: 1f64.max(face[2] - face[0]), hx: (b.hip_l[0] + b.hip_r[0]) / 2., hy: (b.hip_l[1] + b.hip_r[1]) / 2., ..FullBody::default() };
    f.ankle_y = (f.hy + 1.).max(b.ankle_l[1].min(b.ankle_r[1]));
    f.ax = (b.ankle_l[0] + b.ankle_r[0]) / 2.;
    f.ay = (b.ankle_l[1] + b.ankle_r[1]) / 2.;
    let fr = frame.unwrap_or([0., 0., cw, ch]);
    let (mut sum, mut n) = (0., 0);
    for k in [b.knee_l, b.knee_r].into_iter().flatten() {
        if k[2] >= 0.3 && k[1] > f.hy && k[1] < f.ankle_y {
            sum += k[1];
            n += 1;
        }
    }
    f.knee_y = if n > 0 { sum / f64::from(n) } else { f.hy + 0.5 * (f.ankle_y - f.hy) };
    f.ground_y = b.ground_y;
    f.uw = fr[2] - fr[0];
    f.uh = fr[3] - fr[1];
    f
}

pub const FB_ANKLE: f64 = 0.5;
pub const FB_GAIN: f64 = 0.7;
pub const FB_WAIST: f64 = 0.5;
pub const FB_ANKLE_BAND0: f64 = 0.;
pub const FB_ANKLE_BAND1: f64 = 0.3;
pub const FB_CAM_SWAY: f64 = 3.;
pub const CROUCH_CAM: f64 = 0.04;
pub const TOP_ROOM: f64 = 0.01;
pub const FB_HIP_SLIDE: f64 = 0.7;
pub const FB_HIP_BACK: f64 = 0.35;
pub const FB_HIP_IDLE: f64 = 0.035;
pub const FB_HIP_K: f64 = 9.;
pub const FB_HIP_C: f64 = 4.2;
pub const FB_HIP_REACH: f64 = 0.11;
pub const FB_HIP_TILT: f64 = 2.2 * PI / 180.;
pub const FB_SHOULDER_ANSWER: f64 = 0.5;
pub const FB_HEM_LAG: f64 = 0.4;
pub const FB_HEM_K: f64 = 16.;
pub const FB_HEM_C: f64 = 3.2;
pub const FB_HEM_WIND: f64 = 0.018;
pub const FB_HEM_MAX: f64 = 0.3;

/// `fullBodyHemWave`: adds the hem's swing at (x, y) to `out`.
#[allow(clippy::too_many_arguments)]
pub fn full_body_hem_wave(x: f64, y: f64, fb: &FullBody, b: &BodyAnchors, hem_x: f64, hem_v: f64, breath: f64, body_yaw: f64, time: f64, physics_scale: f64, wave_gain: f64, out: &mut [f64; 2], split: bool, skirt_top: Option<f64>) {
    let Some(hem) = b.hem_y else { return };
    let fw = fb.fw;
    let raw_top = match skirt_top {
        Some(t) => t.min(hem - 0.5 * fw),
        None => fb.hy - 1.15 * fw,
    };
    let skirt_h = (0.5 * fw).max(hem - raw_top);
    let top = if split { raw_top + 0.18 * skirt_h } else { fb.hy - 0.40 * fw };
    if y <= top {
        return;
    }
    let t = clamp01((y - top) / 1f64.max(hem - top));
    let g = if split {
        if y <= hem { t.powf(2.05) } else { 1. }
    } else if y <= hem {
        t.powf(1.6)
    } else {
        1. - smooth(hem, hem + 0.45 * fw, y)
    };
    if !(g > 0.) {
        return;
    }
    let hx0 = b.hem_x.map_or(fb.hx, |h| (h[0] + h[1]) / 2.);
    let half_w = b.hem_x.map_or(0.9 * fw, |h| (0.55 * fw).max((h[1] - h[0]) / 2.));
    let raw_u = (x - hx0) / half_w;
    let lat = if !split && b.hem_x.is_some() { 1. - smooth(0.95, 1.12, raw_u.abs()) } else { 1. };
    let mask = g * lat * smooth(fb.ankle_y, fb.ankle_y - 0.25 * fw, y);
    if !(mask > 0.) {
        return;
    }
    if !split {
        out[0] += (clampd(hem_x, -0.14 * fw, 0.14 * fw) + (x - hx0) * 0.012 * breath) * mask;
        return;
    }
    let u = clampd(raw_u, -1.15, 1.15);
    let ws = wave_gain * physics_scale;
    let yaw = clampd(body_yaw / 20., -1., 1.);
    let ds = 0.80 + 0.20 * 1.35f64.min(0.9f64.max(half_w / (0.95 * fw)));
    let flow = 1.60f64.min(1.0f64.max(skirt_h / (1.45 * fw)));
    let base = clampd(hem_x * ds, -0.135 * fw * ds, 0.135 * fw * ds);
    let dir_s = (base / 1f64.max(0.035 * fw)).tanh();
    let drape = 0.65 + 0.35 * (u * dir_s * 1.8).tanh();
    let cyl = 0.18f64.max((1f64.min(u.abs()) * PI * 0.5).cos());
    let mut dx = base * drape + (x - hx0) * 0.010 * breath;
    let mut dy = 0.;
    if ws > 0. {
        let phase = u * 6.8 - yaw * 0.9 - (base / 1f64.max(half_w)) * 1.6;
        let amp = (0.010 * fw + 0.018 * fw * yaw.abs() + 0.036 * base.abs()) * flow * ws;
        let swing = base.abs() + hem_v.abs() * 0.022;
        dx += yaw * 0.046 * fw * ds * (0.85 + 0.15 * flow) * cyl * ws + (phase + time * 2.2).sin() * amp * (0.28 + 0.72 * cyl) * g + (0.022 * fw * ds * flow).min(swing * 0.095 * flow) * u * ws;
        dy += -yaw * u * 0.010 * fw * ws + (phase + time * 2.2).cos() * amp * 0.30 * g - (0.012 * fw * ds).min(base.abs() * 0.044 * (0.2 + 0.8 * u.abs())) * ws;
    }
    out[0] += dx * mask;
    out[1] += dy * mask;
}

pub fn brow_curve_delta(u: f64, q: Vec3, up: f64, down: f64) -> f64 {
    let c = q[0] * (1. - u) * (1. - 2. * u) + q[1] * 4. * u * (1. - u) + q[2] * u * (2. * u - 1.);
    if c > 0. { 1f64.min(c) * up } else { (-1f64).max(c) * down }
}

pub fn sway_weight(y: f64, top: f64, len: f64, f: f64, cover: f64) -> f64 {
    (1. - f) * smooth(0., 1., (y - top) / 1f64.max(len)).powf(1.3) * (1. - 0.75 * cover)
}

/// A coarse coverage field over the canvas (`Field`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub g: f64,
    pub w: i32,
    pub h: i32,
    pub a: Vec<f32>,
}
impl Default for Field {
    fn default() -> Self {
        Self { g: 1., w: 0, h: 0, a: vec![] }
    }
}
impl Field {
    pub fn at(&self, x: f64, y: f64) -> f64 {
        if self.a.is_empty() {
            return 0.;
        }
        let fx = (f64::from(self.w) - 1.0).min(0f64.max(x / self.g - 0.5));
        let fy = (f64::from(self.h) - 1.0).min(0f64.max(y / self.g - 0.5));
        let (x0, y0) = (fx as i32, fy as i32);
        let (x1, y1) = ((self.w - 1).min(x0 + 1), (self.h - 1).min(y0 + 1));
        let (u, v) = (fx - f64::from(x0), fy - f64::from(y0));
        let q = |xx: i32, yy: i32| f64::from(self.a[yy as usize * self.w as usize + xx as usize]);
        (q(x0, y0) * (1. - u) + q(x1, y0) * u) * (1. - v) + (q(x0, y1) * (1. - u) + q(x1, y1) * u) * v
    }
    /// `bodyCoverOf`'s grid and blur over an area-averaged alpha grid.
    pub fn blurred(g: f64, w: i32, h: i32, alpha: Vec<f32>, fw: f64) -> Self {
        let r = 1.max(js_round(0.25 * fw / g) as i32);
        Self { g, w, h, a: blur_field(alpha, w, h, r) }
    }
}
fn blur_field(mut cur: Vec<f32>, w: i32, h: i32, r: i32) -> Vec<f32> {
    let (mut b, mut c) = (vec![0f32; cur.len()], vec![0f32; cur.len()]);
    let at = |x: i32, y: i32| y as usize * w as usize + x as usize;
    for _ in 0..2 {
        for y in 0..h {
            for x in 0..w {
                let (mut s, mut n) = (0f64, 0);
                for k in 0.max(x - r)..=(w - 1).min(x + r) {
                    s += f64::from(cur[at(k, y)]);
                    n += 1;
                }
                b[at(x, y)] = (s / f64::from(n)) as f32;
            }
        }
        for x in 0..w {
            for y in 0..h {
                let (mut s, mut n) = (0f64, 0);
                for k in 0.max(y - r)..=(h - 1).min(y + r) {
                    s += f64::from(b[at(x, k)]);
                    n += 1;
                }
                c[at(x, y)] = (s / f64::from(n)) as f32;
            }
        }
        cur.clone_from(&c);
    }
    cur
}

/// Cells that hang from the top rows (`Hang`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hang {
    pub ox: i32,
    pub oy: i32,
    pub w: i32,
    pub h: i32,
    pub r: Vec<u8>,
}
impl Hang {
    pub fn at(&self, gx: i32, gy: i32) -> bool {
        for dy in -1..=0 {
            for dx in -1..=0 {
                let (x, y) = (gx + dx - self.ox, gy + dy - self.oy);
                if x >= 0 && y >= 0 && x < self.w && y < self.h && self.r[y as usize * self.w as usize + x as usize] != 0 {
                    return true;
                }
            }
        }
        false
    }
}
/// `hangingCells`: cells connected to the first `seed` rows through a
/// `b`-cell bridge.
pub fn hanging_cells(cells: &[u8], w: i32, h: i32, seed: i32, b: i32) -> Vec<u8> {
    let widen = |src: &[u8], len: i32, n: i32, step: i32, across: i32| {
        let mut out = vec![0u8; src.len()];
        let at = |o: usize, k: i32| o + k as usize * step as usize;
        for l in 0..n {
            let o = l as usize * across as usize;
            let mut count = 0i32;
            for k in 0..=(len - 1).min(b) {
                count += i32::from(src[at(o, k)]);
            }
            for k in 0..len {
                if count != 0 {
                    out[at(o, k)] = 1;
                }
                let (add, drop) = (k + b + 1, k - b);
                if add < len {
                    count += i32::from(src[at(o, add)]);
                }
                if drop >= 0 {
                    count -= i32::from(src[at(o, drop)]);
                }
            }
        }
        out
    };
    let d = widen(&widen(cells, w, h, 1, w), h, w, w, 1);
    let mut out = vec![0u8; cells.len()];
    let mut stack = Vec::new();
    for i in 0..(h.min(0.max(seed)) * w) as usize {
        if cells[i] != 0 {
            out[i] = 1;
            stack.push(i as i32);
        }
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        for j in [if x > 0 { i - 1 } else { -1 }, if x < w - 1 { i + 1 } else { -1 }, if y > 0 { i - w } else { -1 }, if y < h - 1 { i + w } else { -1 }] {
            if j >= 0 && d[j as usize] != 0 && out[j as usize] == 0 {
                out[j as usize] = 1;
                stack.push(j);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hem_swings_only_below_its_top() {
        let b = BodyAnchors { hip_l: [40., 100., 1.], hip_r: [60., 100., 1.], ankle_l: [45., 200., 1.], ankle_r: [55., 200., 1.], ground_y: 205., hem_y: Some(150.), ..BodyAnchors::default() };
        let fb = full_body_of([30., 10., 70., 50.], &b, None, 100., 220.);
        assert_eq!(fb.knee_y, 150.);
        let mut out = [0.; 2];
        full_body_hem_wave(50., 20., &fb, &b, 3., 0., 0., 0., 0., 1., 1., &mut out, true, None);
        assert_eq!(out, [0., 0.]);
        full_body_hem_wave(50., 148., &fb, &b, 3., 0., 0., 0., 0., 1., 1., &mut out, true, None);
        assert!(out[0] > 0.);
    }

    #[test]
    fn hanging_cells_follow_connected_bridges() {
        // Column 0 hangs from the top; column 3 is detached.
        let cells = [1, 0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1];
        let out = hanging_cells(&cells, 4, 3, 1, 0);
        assert_eq!(out, [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    }
}
