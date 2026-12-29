// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! Spring chains: two-segment spring pairs (hair tufts), Verlet point
//! chains (`rig.chains` bones), a pendulum sway, blink-bounce springs and
//! eye jelly. Rust adaptation of wamsoft/krkrlivliv
//! 167b98e4e495274f8a39b3aad992563d3035758b, `src/core/Dynamics.cpp` and
//! `Puppet::stepChains` (itself a C++ port of the LivLiv Player runtime,
//! Apache-2.0, Copyright 2026 LivLiv; notices in
//! docs/third-party/livliv-{notice,license}.txt). Doubles throughout; the
//! chain points are stored as f32 as the original keeps them.
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

fn clampd(v: f64, lo: f64, hi: f64) -> f64 {
    hi.min(lo.max(v))
}
fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = clampd((x - a) / (b - a), 0., 1.);
    t * t * (3. - 2. * t)
}

/// One spring end: offset and velocity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spring2 {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
}
/// Base and tip of a two-segment spring.
pub type SpringPair = [Spring2; 2];
/// Spring constants `[k1, c1, g, k2, c2]` (`rig.hair.front` and so on).
pub type Spring5 = [f64; 5];

/// How strongly head velocity throws the base, and how far the tip follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Throw {
    pub vx: f64,
    pub vy: f64,
    pub tip_x: f64,
    pub tip_y: f64,
}
/// The throw of the whole-hair springs (`CHAIN_THROW`).
pub const CHAIN_THROW: Throw = Throw { vx: 0.06, vy: 0.04, tip_x: 1.6, tip_y: 1.4 };
/// The throw of the per-tuft hair field.
pub const FIELD_THROW: Throw = Throw { vx: 0.085, vy: 0.055, tip_x: 1.78, tip_y: 1.52 };

/// Forces on one spring-pair step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drive {
    /// Anchor velocity.
    pub vx: f64,
    pub vy: f64,
    /// Smoothed anchor acceleration and its gain.
    pub ax: f64,
    pub ay: f64,
    pub drive: f64,
    /// Rest offset of the base along x.
    pub wind: f64,
    pub grav: f64,
    /// Overall strength and the offset limit.
    pub scale: f64,
    pub limit: f64,
}

/// `stepSpring2`: the base springs to its rest, thrown by the anchor's
/// motion; the tip springs to the scaled base; both are clamped (y to
/// 0.6 × limit).
pub fn step_spring2(pair: &mut SpringPair, dt: f64, k: Spring5, t: &Throw, d: &Drive) {
    let [k1, c1, g, k2, c2] = k;
    let s = d.scale;
    let [a, b] = pair;
    let mut fx = -k1 * (a.x - d.wind - d.grav) - c1 * a.vx - d.vx * g * k1 * t.vx * s;
    let mut fy = -k1 * a.y - c1 * a.vy - d.vy * g * k1 * t.vy * s;
    if d.drive != 0. {
        let m = d.drive * s;
        fx -= d.ax * m;
        fy -= d.ay * m;
    }
    a.vx += fx * dt;
    a.vy += fy * dt;
    a.x += a.vx * dt;
    a.y += a.vy * dt;
    let bx = -k2 * (b.x - a.x * t.tip_x) - c2 * b.vx;
    let by = -k2 * (b.y - a.y * t.tip_y) - c2 * b.vy;
    b.vx += bx * dt;
    b.vy += by * dt;
    b.x += b.vx * dt;
    b.y += b.vy * dt;
    for q in [a, b] {
        q.x = clampd(q.x, -d.limit, d.limit);
        q.y = clampd(q.y, -d.limit * 0.6, d.limit * 0.6);
    }
}

/// Left and right spring pairs of the front, side and back hair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HairField {
    pub front_l: SpringPair,
    pub front_r: SpringPair,
    pub side_l: SpringPair,
    pub side_r: SpringPair,
    pub back_l: SpringPair,
    pub back_r: SpringPair,
}

/// The rig's hair springs (`rig.hair`, `rig.hairDrive`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HairRig {
    pub front: Spring5,
    pub back: Spring5,
    pub side: Option<Spring5>,
    pub drive: Option<[f64; 3]>,
}
impl Default for HairRig {
    fn default() -> Self {
        Self { front: [140., 11., 0.022, 70., 7.], back: [48., 5.5, 0.06, 24., 3.5], side: None, drive: None }
    }
}

/// Inputs of one hair-field step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HairFieldInput {
    pub dt: f64,
    pub time: f64,
    /// Head yaw and roll (degrees).
    pub angle_x: f64,
    pub angle_z: f64,
    /// Front and back hair gains (`Tuning::front`, `Tuning::back`).
    pub front_gain: f64,
    pub back_gain: f64,
    pub wind_scale: f64,
    pub limit: f64,
    pub physics_scale: f64,
    pub hair_wave: f64,
    pub vx: f64,
    pub vy: f64,
    pub ax: f64,
    pub ay: f64,
    pub full_body: bool,
}

impl HairField {
    /// `stepHairField`; without hair wave the field rests.
    pub fn step(&mut self, rig: &HairRig, i: &HairFieldInput) {
        if !(i.hair_wave > 0.) {
            *self = Self::default();
            return;
        }
        let (time, lim) = (i.time, i.limit);
        let s_f = i.physics_scale * i.front_gain * i.hair_wave;
        let s_b = i.physics_scale * i.back_gain * i.hair_wave;
        let back_lim = if i.full_body { lim * 1.35 } else { lim };
        let fb = if i.full_body { 1.25 } else { 1.0 };
        let (f, b) = (rig.front, rig.back);
        let s = rig.side.unwrap_or(rig.back);
        let [d_f, d_b, d_s] = rig.drive.unwrap_or([0.; 3]);
        let flare = (i.angle_x / 30.) * 0.14 * lim;
        let trail_l = 0f64.max(flare) - 0f64.max(-flare) * 0.25;
        let trail_r = 0f64.max(-flare) - 0f64.max(flare) * 0.25;
        let go = |p: &mut SpringPair, k: Spring5, m: [f64; 5], drive: f64, wind: f64, grav: f64, scale: f64, limit: f64| {
            let k = [k[0] * m[0], k[1] * m[1], k[2] * m[2], k[3] * m[3], k[4] * m[4]];
            step_spring2(p, i.dt, k, &FIELD_THROW, &Drive { vx: i.vx, vy: i.vy, ax: i.ax, ay: i.ay, drive, wind, grav, scale, limit });
        };
        let (az, ws) = (i.angle_z, i.wind_scale);
        go(&mut self.front_l, f, [0.78, 0.80, 1.12, 0.72, 0.78], d_f * 1.15, (time * 2.35 + 0.9).sin() * 0.85 * s_f * ws - trail_l * 0.22 * s_f, -az * 0.22 * s_f, s_f, lim);
        go(&mut self.front_r, f, [0.68, 0.74, 1.20, 0.64, 0.72], d_f * 1.22, (time * 2.70 + 2.55).sin() * 0.92 * s_f * ws + trail_r * 0.22 * s_f, -az * 0.25 * s_f, s_f, lim);
        go(&mut self.side_l, s, [0.86, 0.82, 1.18, 0.78, 0.80], d_s * 1.20, ((time * 1.65 + 0.4).sin() + 0.30 * (time * 3.1 + 1.2).sin()) * 1.35 * s_f * ws - trail_l * 0.45 * s_f, -az * 0.30 * s_f, s_f, lim);
        go(&mut self.side_r, s, [0.74, 0.74, 1.28, 0.68, 0.72], d_s * 1.30, ((time * 1.88 + 2.75).sin() + 0.30 * (time * 3.45 + 3.6).sin()) * 1.48 * s_f * ws + trail_r * 0.45 * s_f, -az * 0.34 * s_f, s_f, lim);
        go(&mut self.back_l, b, [0.88, 0.82, 1.18 * fb, 0.78, 0.78], d_b * 1.20 * fb, ((time * 1.18 + 0.3).sin() + 0.35 * (time * 2.3 + 1.6).sin()) * 1.90 * fb * s_b * ws - trail_l * 0.50 * fb * s_b, -az * 0.28 * fb * s_b, s_b, back_lim);
        go(&mut self.back_r, b, [0.76, 0.74, 1.28 * fb, 0.68, 0.70], d_b * 1.30 * fb, ((time * 1.35 + 2.75).sin() + 0.35 * (time * 2.60 + 4.2).sin()) * 2.05 * fb * s_b * ws + trail_r * 0.50 * fb * s_b, -az * 0.32 * fb * s_b, s_b, back_lim);
    }

    /// `sampleHairLR`: the spring offsets `[front base xy, front tip xy,
    /// side base, side tip, back base, back tip]` at head-relative `u`
    /// (-1 left .. 1 right), mixing the whole-hair pairs with this field.
    #[allow(clippy::too_many_arguments)]
    pub fn sample(&self, u: f64, time: f64, hair_wave: f64, s_front: f64, s_back: f64, front: &SpringPair, side: Option<&SpringPair>, back: &SpringPair) -> [f64; 12] {
        let mut out = [0.; 12];
        let hw = 1.4f64.min(hair_wave);
        let h1 = 1.0f64.min(hw);
        let r = smooth(-0.68, 0.68, u);
        let au = u.abs();
        let w_f = 1.0f64.min((0.28 + 0.72 * smooth(0.10, 0.78, au)) * h1);
        let w_s = 1.0f64.min((0.45 + 0.55 * smooth(0.15, 0.85, au)) * h1);
        let w_b = 1.0f64.min((0.38 + 0.62 * smooth(0.12, 0.82, au)) * h1);
        let mut put = |o: usize, base: &SpringPair, l: &SpringPair, rr: &SpringPair, w: f64| {
            for k in 0..2 {
                out[o + 2 * k] = base[k].x * (1. - w) + (l[k].x * (1. - r) + rr[k].x * r) * w;
                out[o + 2 * k + 1] = base[k].y * (1. - w) + (l[k].y * (1. - r) + rr[k].y * r) * w;
            }
        };
        put(0, front, &self.front_l, &self.front_r, w_f);
        put(4, side.unwrap_or(back), &self.side_l, &self.side_r, w_s);
        put(8, back, &self.back_l, &self.back_r, w_b);
        out[2] += (time * 2.55 + u * 4.2).sin() * (1.7 + 0.14 * out[2].abs()) * s_front * hw;
        out[6] += (time * 2.1 + u * 3.1).sin() * (1.6 * s_front * hw);
        out[10] += (time * 1.55 + u * 2.6).sin() * (2.3 * s_back * hw);
        out
    }
}

/// `Sway`: the pendulum of long hair below the shoulders, pushed by the
/// smoothed acceleration of its anchor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sway {
    pub x: f64,
    pub vx: f64,
    pub px: f64,
    pub pvx: f64,
    pub ax: f64,
    pub started: bool,
}
impl Sway {
    pub fn step(&mut self, npx: f64, dt: f64, strength: f64, fw: f64) {
        if !npx.is_finite() || !dt.is_finite() || !strength.is_finite() || !fw.is_finite() {
            return;
        }
        if !(self.x + self.vx + self.px + self.pvx + self.ax).is_finite() {
            *self = Self::default();
        }
        let inv = 1. / dt.max(1e-4);
        let ks = (dt * 25.).min(1.);
        if !self.started {
            self.px = npx;
            self.pvx = 0.;
            self.ax = 0.;
            self.started = true;
        }
        crate::track::smooth_axis(&mut self.px, &mut self.pvx, &mut self.ax, npx, inv, ks);
        if strength == 0. && self.x.abs() < 1e-3 && self.vx.abs() < 1e-2 {
            self.x = 0.;
            self.vx = 0.;
            return;
        }
        let w = 2. * PI * 1.1;
        let a = -w * w * self.x - 2. * 0.2 * w * self.vx - strength * self.ax;
        self.vx += a * dt;
        self.x += self.vx * dt;
        let lim = 0.35 * fw * strength.max(1.);
        if self.x.abs() > lim {
            self.x = if self.x > 0. { lim } else { -lim };
            self.vx = 0.;
        }
    }
}

/// `LashSpring`: lashes bounce when an eye reopens after a blink.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LashSpring {
    pub l: f64,
    pub lv: f64,
    pub prev_l: f64,
    pub r: f64,
    pub rv: f64,
    pub prev_r: f64,
    pub shut_l: bool,
    pub shut_r: bool,
}
impl Default for LashSpring {
    fn default() -> Self {
        Self { l: 0., lv: 0., prev_l: 1., r: 0., rv: 0., prev_r: 1., shut_l: false, shut_r: false }
    }
}
impl LashSpring {
    pub fn trigger(&mut self, dt: f64, open_l: f64, open_r: f64, active: bool, gain: f64, ps: f64) {
        if !active || gain <= 0. {
            *self = Self { prev_l: open_l, prev_r: open_r, ..Self::default() };
            return;
        }
        if !(dt > 0.) {
            self.prev_l = open_l;
            self.prev_r = open_r;
            return;
        }
        let inv = 1. / dt.max(1e-4);
        let kick = |open: f64, prev: f64, shut: &mut bool| {
            if open < 0.35 {
                *shut = true;
            }
            let d = (open - prev) * inv;
            if *shut && open >= 0.85 && prev < 0.85 && d > 1.2 {
                *shut = false;
                return 1.0f64.min(0.45f64.max(d / 8.5)) * 3.4 * gain * ps;
            }
            if open >= 0.95 {
                *shut = false;
            }
            0.
        };
        self.lv += kick(open_l, self.prev_l, &mut self.shut_l);
        self.prev_l = open_l;
        self.rv += kick(open_r, self.prev_r, &mut self.shut_r);
        self.prev_r = open_r;
    }
    pub fn step(&mut self, dt: f64) {
        if !(dt > 0.) || (self.l == 0. && self.lv == 0. && self.r == 0. && self.rv == 0.) {
            return;
        }
        let w = 2. * PI * 8.5;
        let (w2, c) = (w * w, 2. * 0.42 * w);
        let adv = |x: &mut f64, v: &mut f64| {
            if *x == 0. && *v == 0. {
                return;
            }
            let nv = *v + (-w2 * *x - c * *v) * dt;
            let nx = (-0.04f64).max(0.07f64.min(*x + nv * dt));
            if nx.abs() < 1e-4 && nv.abs() < 1e-3 {
                *x = 0.;
                *v = 0.;
                return;
            }
            *x = nx;
            *v = nv;
        };
        adv(&mut self.l, &mut self.lv);
        adv(&mut self.r, &mut self.rv);
    }
}

/// `EyeJelly`: iris, squash, shine and lid springs of one eye.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EyeJelly {
    pub gx: f64,
    pub gy: f64,
    pub open: f64,
    pub started: bool,
    pub ix: f64,
    pub ivx: f64,
    pub iy: f64,
    pub ivy: f64,
    pub sq: f64,
    pub vsq: f64,
    pub sx: f64,
    pub svx: f64,
    pub sy: f64,
    pub svy: f64,
    pub sp: f64,
    pub vsp: f64,
    pub lo: f64,
    pub vlo: f64,
}
impl Default for EyeJelly {
    fn default() -> Self {
        Self { gx: 0., gy: 0., open: 1., started: false, ix: 0., ivx: 0., iy: 0., ivy: 0., sq: 0., vsq: 0., sx: 0., svx: 0., sy: 0., svy: 0., sp: 0., vsp: 0., lo: 0., vlo: 0. }
    }
}
/// `stepEyeJelly` for both eyes. `open` is the drawn openness of each eye,
/// `ball` the gaze (`eyeBallX`, `eyeBallY`), `fw` the face width and
/// `hv` the head velocity.
#[allow(clippy::too_many_arguments)]
pub fn step_eye_jelly(jelly: &mut [EyeJelly; 2], dt: f64, open: [f64; 2], ball: [f64; 2], fw: f64, hv: [f64; 2], physics_scale: f64, gain: f64) {
    let g = physics_scale * gain;
    if !(g > 0.) {
        *jelly = [EyeJelly::default(); 2];
        return;
    }
    let f = 40.0f64.max(fw);
    let kx = clampd(hv[0] / f, -2.8, 2.8);
    let ky = clampd(hv[1] / f, -2.8, 2.8);
    for (side, j) in jelly.iter_mut().enumerate() {
        let open = open[side];
        if !j.started {
            j.gx = ball[0];
            j.gy = ball[1];
            j.open = open;
            j.started = true;
            continue;
        }
        let dx = clampd(ball[0] - j.gx, -1.5, 1.5);
        let dy = clampd(ball[1] - j.gy, -1.5, 1.5);
        let d_o = clampd(open - j.open, -1., 1.);
        j.gx = ball[0];
        j.gy = ball[1];
        j.open = open;
        let re = if open > 0.25 && d_o > 0. { d_o } else { 0. };
        let dart = dx.hypot(dy);
        j.ivx += (-dx * 0.30 * f - kx * 0.68 * f * dt) * g;
        j.ivy += (dy * 0.25 * f - ky * 0.68 * f * dt) * g;
        j.ivx += (-260. * j.ix - 11.0 * j.ivx) * dt;
        j.ivy += (-260. * j.iy - 11.0 * j.ivy) * dt;
        j.ix += j.ivx * dt;
        j.iy += j.ivy * dt;
        let il = 0.032 * f * g;
        j.ix = clampd(j.ix, -il, il);
        j.iy = clampd(j.iy, -il, il);
        j.vsq += (re * 2.35 - dart * 0.45 - ky * 0.22 * dt) * g;
        j.vsq += (-295. * j.sq - 10.2 * j.vsq) * dt;
        j.sq = clampd(j.sq + j.vsq * dt, -0.10, 0.115);
        let ph = if side == 0 { 1. } else { -1. };
        j.svx += (-dx * 0.46 * f - re * 0.06 * f * ph - kx * 1.05 * f * dt) * g;
        j.svy += (dy * 0.40 * f - re * 0.24 * f - ky * 1.05 * f * dt) * g;
        j.svx += (-185. * j.sx - 7.4 * j.svx) * dt;
        j.svy += (-185. * j.sy - 7.4 * j.svy) * dt;
        j.sx += j.svx * dt;
        j.sy += j.svy * dt;
        let sl = 0.036 * f * g;
        j.sx = clampd(j.sx, -sl, sl);
        j.sy = clampd(j.sy, -sl, sl);
        j.vsp += (re * 2.8 + dart * 1.2) * g;
        j.vsp += (-240. * j.sp - 9.8 * j.vsp) * dt;
        j.sp = clampd(j.sp + j.vsp * dt, -0.10, 0.16);
        j.vlo += if open > 0.45 && d_o > 0. { d_o * 1.25 * g } else { 0. };
        j.vlo += (-250. * j.lo - 13.0 * j.vlo) * dt;
        j.lo = clampd(j.lo + j.vlo * dt, -0.02, 0.06);
    }
}

/// A `rig.chains` entry (`ChainDef`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChainDef {
    pub id: String,
    /// Attached to the body rather than the head.
    pub to_body: bool,
    pub depth: f64,
    pub points: Vec<[f64; 2]>,
    /// Stiffness at the root and at the tip.
    pub k: [f64; 2],
    pub damp: f64,
    pub drive: f64,
    pub hang: f64,
    pub wind: f64,
    pub freq: Option<f64>,
    pub limit: Option<f64>,
    pub sigma: Option<f64>,
    pub reach: Option<f64>,
    /// Expression weights turning the chain (degrees per unit weight).
    pub bias: Vec<(String, f64)>,
}

/// The running state of one chain (`ChainRun`): rest, current and previous
/// points, displacement from rest and per-point bend.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chain {
    pub rest: Vec<f32>,
    pub p: Vec<f32>,
    pub q: Vec<f32>,
    pub len: Vec<f32>,
    pub s: Vec<f32>,
    pub disp: Vec<f32>,
    pub beta: Vec<f32>,
    pub root: crate::track::RootTracker,
    /// Root rotation (radians) of the last step.
    pub rho: f64,
    pub phase: f64,
    pub moving: bool,
}

/// Where a chain hangs from in one step and what drives it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChainRoot {
    /// Root position and rotation (radians).
    pub x: f64,
    pub y: f64,
    pub rho: f64,
    /// Summed expression bias (degrees).
    pub bias: f64,
    /// Overall gain (`physicsScale * Tuning::back`) and the rig's wind.
    pub gain: f64,
    pub wind: f64,
    pub time: f64,
}

impl Chain {
    /// The rest pose of `def`: arc lengths normalised to 0..1 and a phase
    /// from the id's hash.
    pub fn new(def: &ChainDef) -> Self {
        let m = def.points.len();
        let rest: Vec<f32> = def.points.iter().flat_map(|p| [p[0] as f32, p[1] as f32]).collect();
        let mut len = vec![0f32; m];
        let mut s = vec![0f32; m];
        for j in 1..m {
            len[j] = (f64::from(rest[2 * j]) - f64::from(rest[2 * j - 2])).hypot(f64::from(rest[2 * j + 1]) - f64::from(rest[2 * j - 1])) as f32;
            s[j] = (f64::from(s[j - 1]) + f64::from(len[j])) as f32;
        }
        let total = if m > 0 && s[m - 1] != 0. { f64::from(s[m - 1]) } else { 1. };
        for v in s.iter_mut().skip(1) {
            *v = (f64::from(*v) / total) as f32;
        }
        let mut h: i32 = 0;
        for ch in def.id.bytes() {
            h = (h * 31 + i32::from(ch)) % 997;
        }
        Self { p: rest.clone(), q: rest.clone(), rest, len, s, disp: vec![0.; 2 * m], beta: vec![0.; m], phase: f64::from(h) / 997.0 * 2. * PI, ..Self::default() }
    }
    /// Back to rest (`Puppet::reset`).
    pub fn reset(&mut self) {
        self.p.clone_from(&self.rest);
        self.q.clone_from(&self.rest);
        self.disp.fill(0.);
        self.beta.fill(0.);
        self.root.started = false;
        self.moving = false;
    }
    /// One Verlet step of `dt` (`Puppet::stepChains` for one chain).
    pub fn step(&mut self, def: &ChainDef, root: &ChainRoot, dt: f64) {
        let n = self.rest.len() / 2;
        if n == 0 || !(dt > 0.) {
            return;
        }
        self.root.update([root.x, root.y], dt);
        self.rho = root.rho;
        let acc = self.root.acceleration;
        let (cr, sr) = ((-self.rho).cos(), (-self.rho).sin());
        let lax = acc[0] * cr - acc[1] * sr;
        let lay = acc[0] * sr + acc[1] * cr;
        let turn = -self.rho * def.hang + root.bias * PI / 180.;
        let (ct, st) = (turn.cos(), turn.sin());
        let wt = 2. * PI * def.freq.unwrap_or(0.5) * root.time + self.phase;
        let g = root.gain;
        let wind = def.wind * g * root.wind * (wt.sin() + 0.4 * (1.7 * wt + 2. * self.phase).sin());
        let damp = 0f64.max(1. - def.damp * dt);
        let lim = def.limit.unwrap_or(f64::INFINITY);
        let (r, p, q) = (&self.rest, &mut self.p, &mut self.q);
        let rf = |i: usize| f64::from(r[i]);
        for j in 1..n {
            let s = f64::from(self.s[j]);
            let k = def.k[0] + (def.k[1] - def.k[0]) * s;
            let tx = rf(2 * j) - rf(0);
            let ty = rf(2 * j + 1) - rf(1);
            let gx = rf(0) + tx * ct - ty * st + wind * s;
            let gy = rf(1) + tx * st + ty * ct;
            let (px, py) = (f64::from(p[2 * j]), f64::from(p[2 * j + 1]));
            let fx = k * (gx - px) - def.drive * g * lax;
            let fy = k * (gy - py) - def.drive * g * lay;
            let nx = px + (px - f64::from(q[2 * j])) * damp + fx * dt * dt;
            let ny = py + (py - f64::from(q[2 * j + 1])) * damp + fy * dt * dt;
            q[2 * j] = px as f32;
            q[2 * j + 1] = py as f32;
            p[2 * j] = nx as f32;
            p[2 * j + 1] = ny as f32;
        }
        for j in 1..n {
            let dx = f64::from(p[2 * j]) - f64::from(p[2 * j - 2]);
            let dy = f64::from(p[2 * j + 1]) - f64::from(p[2 * j - 1]);
            let h = dx.hypot(dy);
            let l = if h != 0. { h } else { 1. };
            p[2 * j] = (f64::from(p[2 * j - 2]) + dx / l * f64::from(self.len[j])) as f32;
            p[2 * j + 1] = (f64::from(p[2 * j - 1]) + dy / l * f64::from(self.len[j])) as f32;
            let ex = f64::from(p[2 * j]) - rf(2 * j);
            let ey = f64::from(p[2 * j + 1]) - rf(2 * j + 1);
            let e = ex.hypot(ey);
            if e > lim {
                p[2 * j] = (rf(2 * j) + ex * lim / e) as f32;
                p[2 * j + 1] = (rf(2 * j + 1) + ey * lim / e) as f32;
            }
        }
        let mut mv = 0f64;
        for j in 0..2 * n {
            self.disp[j] = p[j] - r[j];
            mv = mv.max(f64::from(self.disp[j].abs()));
        }
        self.moving = mv > 1e-3;
        let mut al = Vec::with_capacity(n.saturating_sub(1));
        for k in 0..n - 1 {
            let rx = rf(2 * k + 2) - rf(2 * k);
            let ry = rf(2 * k + 3) - rf(2 * k + 1);
            let cx = f64::from(p[2 * k + 2]) - f64::from(p[2 * k]);
            let cy = f64::from(p[2 * k + 3]) - f64::from(p[2 * k + 1]);
            al.push((rx * cy - ry * cx).atan2(rx * cx + ry * cy));
        }
        self.beta[0] = 0.;
        for j in 1..n.saturating_sub(1) {
            self.beta[j] = (0.5 * (al[j - 1] + al[j])) as f32;
        }
        if n >= 2 {
            self.beta[n - 1] = al[n - 2] as f32;
        }
    }
    /// The displacement of a point bound to segment `k` at parameter `t`
    /// with rest offset `u` from the segment (`Puppet::skinOffset` for one
    /// bone): displacement and bend interpolate along the segment, then
    /// rotate by the root rotation.
    pub fn skin_offset(&self, k: usize, t: f64, u: [f64; 2]) -> [f64; 2] {
        if !self.moving || k + 1 >= self.beta.len() {
            return [0., 0.];
        }
        let e = if t < 0. { 0. } else { 1. };
        let t = clampd(t, 0., 1.);
        let mix = |a: f32, c: f32| (f64::from(a) + (f64::from(c) - f64::from(a)) * t) * e;
        let be = mix(self.beta[k], self.beta[k + 1]);
        let (c, s) = (be.cos(), be.sin());
        let lx = mix(self.disp[2 * k], self.disp[2 * k + 2]) + u[0] * c - u[1] * s - u[0];
        let ly = mix(self.disp[2 * k + 1], self.disp[2 * k + 3]) + u[0] * s + u[1] * c - u[1];
        let (cr, sr) = (self.rho.cos(), self.rho.sin());
        [lx * cr - ly * sr, lx * sr + ly * cr]
    }
}

/// Vertices bound to chains (`Puppet::skinOf`): per vertex and bone the
/// nearest segment, its parameter, the rest offset from it and a Gaussian
/// weight of the distance (`sigma`, default 40), normalised over the bones
/// and faded out past `reach`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub bones: usize,
    pub chain: Vec<usize>,
    pub seg: Vec<usize>,
    pub t: Vec<f32>,
    pub ux: Vec<f32>,
    pub uy: Vec<f32>,
    pub w: Vec<f32>,
    pub sum: Vec<f32>,
}
impl Skin {
    /// Binds `rest` points to the chains at `indices` of `chains`/`defs`;
    /// `None` without bones.
    pub fn bind(chains: &[Chain], defs: &[ChainDef], indices: &[usize], rest: &[[f64; 2]]) -> Option<Self> {
        if indices.is_empty() {
            return None;
        }
        let (n, nb) = (rest.len(), indices.len());
        let mut s = Self { bones: nb, chain: vec![0; n * nb], seg: vec![0; n * nb], t: vec![0.; n * nb], ux: vec![0.; n * nb], uy: vec![0.; n * nb], w: vec![0.; n * nb], sum: vec![0.; n] };
        for (i, &[x, y]) in rest.iter().enumerate() {
            let mut sum = 0.;
            for (b, &c) in indices.iter().enumerate() {
                let r = &chains[c].rest;
                let m = r.len() / 2;
                let rf = |i: usize| f64::from(r[i]);
                let (mut best, mut bt, mut bk) = (f64::INFINITY, 0., 0usize);
                for k in 0..m.saturating_sub(1) {
                    let (ax, ay) = (rf(2 * k), rf(2 * k + 1));
                    let (dx, dy) = (rf(2 * k + 2) - ax, rf(2 * k + 3) - ay);
                    let q = dx * dx + dy * dy;
                    let l2 = if q != 0. { q } else { 1. };
                    let mut t = ((x - ax) * dx + (y - ay) * dy) / l2;
                    if k > 0 {
                        t = t.max(0.);
                    }
                    if k + 2 < m {
                        t = t.min(1.);
                    }
                    let d = (x - ax - dx * t).hypot(y - ay - dy * t);
                    if d < best {
                        (best, bk, bt) = (d, k, t);
                    }
                }
                let j = i * nb + b;
                let tt = bt.min(1.);
                let px = rf(2 * bk) + (rf(2 * bk + 2) - rf(2 * bk)) * tt;
                let py = rf(2 * bk + 1) + (rf(2 * bk + 3) - rf(2 * bk + 1)) * tt;
                let sg = defs[c].sigma.unwrap_or(40.);
                s.chain[j] = c;
                s.seg[j] = bk;
                s.t[j] = bt as f32;
                s.ux[j] = (x - px) as f32;
                s.uy[j] = (y - py) as f32;
                s.w[j] = ((-(best / sg) * (best / sg)).exp() + 1e-6) as f32;
                sum += f64::from(s.w[j]);
            }
            let (mut near, mut reach) = (f64::INFINITY, f64::INFINITY);
            for b in 0..nb {
                let j = i * nb + b;
                s.w[j] = (f64::from(s.w[j]) / sum) as f32;
                if let Some(r) = defs[s.chain[j]].reach {
                    reach = reach.min(r);
                }
                near = near.min(f64::from(s.ux[j]).hypot(f64::from(s.uy[j])));
            }
            if reach < f64::INFINITY {
                let k = 1. - smooth(reach, 1.6 * reach, near);
                for b in 0..nb {
                    s.w[i * nb + b] = (f64::from(s.w[i * nb + b]) * k) as f32;
                }
            }
            for b in 0..nb {
                s.sum[i] = (f64::from(s.sum[i]) + f64::from(s.w[i * nb + b])) as f32;
            }
        }
        Some(s)
    }
    /// The displacement of vertex `i` (`Puppet::skinOffset`).
    pub fn offset(&self, chains: &[Chain], i: usize) -> [f64; 2] {
        let mut o = [0., 0.];
        if self.sum[i] < 1e-4 {
            return o;
        }
        for b in 0..self.bones {
            let j = i * self.bones + b;
            let d = chains[self.chain[j]].skin_offset(self.seg[j], f64::from(self.t[j]), [f64::from(self.ux[j]), f64::from(self.uy[j])]);
            o[0] += f64::from(self.w[j]) * d[0];
            o[1] += f64::from(self.w[j]) * d[1];
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thrown_spring_pair_swings_back_inside_its_limit() {
        let mut p = SpringPair::default();
        let d = Drive { vx: 300., scale: 1., limit: 5., ..Drive::default() };
        step_spring2(&mut p, 1. / 120., HairRig::default().front, &CHAIN_THROW, &d);
        assert!(p[0].x < 0. && p[0].vx < 0.);
        let rest = Drive { limit: 5., scale: 1., ..Drive::default() };
        for _ in 0..2400 {
            step_spring2(&mut p, 1. / 120., HairRig::default().front, &CHAIN_THROW, &rest);
            assert!(p[0].x.abs() <= 5. && p[1].y.abs() <= 3.);
        }
        assert!(p[0].x.abs() < 1e-3 && p[1].x.abs() < 1e-3);
    }

    #[test]
    fn the_hair_field_rests_without_wave_and_mixes_sides() {
        let mut f = HairField::default();
        let i = HairFieldInput { dt: 1. / 120., time: 1., angle_x: 20., front_gain: 1., back_gain: 1., wind_scale: 1., limit: 10., physics_scale: 1., hair_wave: 1., vx: 50., ..Default::default() };
        f.step(&HairRig::default(), &i);
        assert!(f.front_l[0].x != 0. && f.back_r[0].x != 0.);
        let base = SpringPair::default();
        let left = f.sample(-1., 1., 1., 1., 1., &base, None, &base);
        let right = f.sample(1., 1., 1., 1., 1., &base, None, &base);
        assert!(left != right);
        f.step(&HairRig::default(), &HairFieldInput { hair_wave: 0., ..i });
        assert_eq!(f, HairField::default());
    }

    fn chain() -> ChainDef {
        ChainDef { id: "tail".into(), points: vec![[0., 0.], [0., 10.], [0., 20.], [0., 30.]], k: [80., 40.], damp: 4., drive: 0.02, hang: 0.5, wind: 0., ..Default::default() }
    }

    #[test]
    fn a_moving_root_bends_the_chain_and_it_keeps_its_lengths() {
        let def = chain();
        let mut c = Chain::new(&def);
        assert_eq!(c.s[3], 1.);
        let mut x = 0.;
        for i in 0..240 {
            if i < 30 {
                x += 0.8;
            }
            c.step(&def, &ChainRoot { x, gain: 1., wind: 1., time: f64::from(i) / 120., ..Default::default() }, 1. / 120.);
            if i == 40 {
                assert!(c.moving);
                assert!(c.beta[3] != 0.);
            }
            for j in 1..4 {
                let l = (c.p[2 * j] - c.p[2 * j - 2]).hypot(c.p[2 * j + 1] - c.p[2 * j - 1]);
                assert!((l - 10.).abs() < 1e-3);
            }
        }
        let snap: Chain = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!((&snap.p, &snap.q, &snap.disp, &snap.beta), (&c.p, &c.q, &c.disp, &c.beta));
        let skin = Skin::bind(std::slice::from_ref(&c), std::slice::from_ref(&def), &[0], &[[3., 15.], [200., 15.]]).unwrap();
        assert_eq!((skin.seg[0], skin.t[0]), (1, 0.5));
        assert!(skin.w[0] > 0.99 && skin.sum[1] > 0.99);
        let o = skin.offset(std::slice::from_ref(&c), 0);
        assert!(o[0].is_finite() && o[0] != 0.);
        assert!(Skin::bind(&[], &[], &[], &[[0., 0.]]).is_none());
        c.reset();
        assert!(!c.moving && c.p == c.rest);
    }

    #[test]
    fn lashes_bounce_after_a_blink() {
        let mut l = LashSpring::default();
        l.trigger(0.01, 0.1, 0.1, true, 1., 1.);
        l.trigger(0.01, 0.9, 0.9, true, 1., 1.);
        assert!(l.lv > 0. && l.rv > 0.);
        l.step(0.01);
        assert!(l.l > 0.);
    }

    #[test]
    fn sway_follows_acceleration_and_clamps() {
        let mut s = Sway::default();
        s.step(0., 0.01, 1., 100.);
        for i in 1..20 {
            s.step(f64::from(i) * 5., 0.01, 1., 100.);
        }
        assert!(s.x < 0. && s.x.abs() <= 35.);
        let mut j = [EyeJelly::default(); 2];
        step_eye_jelly(&mut j, 0.01, [1., 1.], [0., 0.], 100., [0., 0.], 1., 1.);
        step_eye_jelly(&mut j, 0.01, [1., 1.], [1., 0.], 100., [0., 0.], 1., 1.);
        assert!(j[0].ix != 0. && j[0].ix == j[1].ix);
    }
}
