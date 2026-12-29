// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! Soft parts (`rig.parts`): ear springs and twitches, cheek pinches and
//! the sway of soft masses. Rust adaptation of wamsoft/krkrlivliv
//! 167b98e4e495274f8a39b3aad992563d3035758b, `src/core/Parts.{h,cpp}`
//! (a C++ port of the LivLiv Player runtime, Apache-2.0, Copyright 2026
//! LivLiv; notices in docs/third-party/livliv-{notice,license}.txt).
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

const INF: f64 = f64::INFINITY;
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
fn sign(v: f64) -> f64 {
    if v > 0. {
        1.
    } else if v < 0. {
        -1.
    } else {
        0.
    }
}
fn sq(v: f64) -> f64 {
    v * v
}

/// The LivLiv random source (mulberry32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Random(pub u32);
impl Random {
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartCut {
    pub axis_x: bool,
    pub from: f64,
    pub to: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartPin {
    pub line: Vec<Vec2>,
    pub near: f64,
    pub far: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartMask {
    pub x0: f64,
    pub y0: f64,
    pub step: f64,
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lobe {
    pub center: Vec2,
    pub radius: Vec2,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartKind {
    #[default]
    Ear,
    Cheek,
    Mass,
}
/// A `rig.parts` entry. `avoid` holds layer group codes of the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartDef {
    pub kind: PartKind,
    pub id: String,
    pub cuts: Vec<PartCut>,
    pub pins: Vec<PartPin>,
    pub mask: Option<PartMask>,
    pub avoid: Vec<u8>,
    pub hz: f64,
    pub damp: f64,
    pub drive: f64,
    // Ear.
    pub spine: Vec<Vec2>,
    pub width: Vec2,
    pub feather: f64,
    pub bend: f64,
    pub max_angle: f64,
    pub hang: f64,
    pub twitch: f64,
    pub twitch_every: Vec2,
    // Cheek.
    pub center: Vec2,
    pub radius: Vec2,
    pub core: f64,
    pub inward: f64,
    pub press: f64,
    pub squish: f64,
    pub reach: f64,
    // Mass.
    pub lobes: Vec<Lobe>,
    pub band: Vec3,
    pub head: Vec3,
    pub pair_hz: f64,
    pub pair_gain: f64,
    pub swing: f64,
    pub squash: f64,
    pub side: f64,
    pub lag: f64,
    pub breath: f64,
    pub talk: f64,
    pub max: f64,
}
impl Default for PartDef {
    fn default() -> Self {
        Self {
            kind: PartKind::Ear,
            id: String::new(),
            cuts: vec![],
            pins: vec![],
            mask: None,
            avoid: vec![],
            hz: 0.,
            damp: 0.,
            drive: 0.,
            spine: vec![],
            width: [0.; 2],
            feather: 0.,
            bend: 0.,
            max_angle: 0.,
            hang: 0.,
            twitch: 0.,
            twitch_every: [5., 10.],
            center: [0.; 2],
            radius: [0.; 2],
            core: 0.,
            inward: 0.,
            press: 0.,
            squish: 0.,
            reach: 0.,
            lobes: vec![],
            band: [0.; 3],
            head: [0.; 3],
            pair_hz: 0.,
            pair_gain: 0.,
            swing: 0.,
            squash: 0.,
            side: 0.,
            lag: 0.,
            breath: 0.,
            talk: 0.,
            max: 0.,
        }
    }
}

const TWITCH_PUSH: f64 = 0.07;
const TWITCH_BOTH: f64 = 0.35;
const TWITCH_LAG: f64 = 0.06;
const TWITCH_LAG_SPREAD: f64 = 0.03;
const TWITCH_FIRST: f64 = 2.;
const TWITCH_FIRST_SPREAD: f64 = 4.;
const HOLD_HZ: f64 = 9.;
const HOLD_DAMP: f64 = 0.85;
const PRESS_IN_HZ: f64 = 14.;
const PRESS_IN_DAMP: f64 = 0.9;
const MIN_PRESS: f64 = 0.09;
const DRAG_SLOP: f64 = 4.;
const DENT_MAX: f64 = 0.9;
const BEND_MAX: f64 = 0.95;
const HOLD_LOST: f64 = 10.;
const REST_ANGLE: f64 = 1e-5;
const REST_SPEED: f64 = 1e-4;
const REST_PX: f64 = 1e-4;
const REST_PX_SPEED: f64 = 1e-3;
pub const CAP_WAYS: usize = 32;
pub const DENT_R: f64 = 0.4;
pub const TAKE: f64 = 0.15;
pub const FOLD_SHARE: f64 = 0.65;

fn step01(e0: f64, e1: f64, x: f64) -> f64 {
    if !(e1 > e0) {
        if x < e0 { 0. } else { 1. }
    } else {
        smooth(e0, e1, x)
    }
}
fn line_dist(x: f64, y: f64, l: &[Vec2]) -> f64 {
    let mut best = INF;
    for i in 1..l.len() {
        let (ax, ay) = (l[i - 1][0], l[i - 1][1]);
        let (vx, vy) = (l[i][0] - ax, l[i][1] - ay);
        let l2 = vx * vx + vy * vy;
        let t = if l2 > 0. { clamp01(((x - ax) * vx + (y - ay) * vy) / l2) } else { 0. };
        best = best.min((sq(x - ax - t * vx) + sq(y - ay - t * vy)).sqrt());
    }
    best
}
fn mask_at(m: &PartMask, x: f64, y: f64) -> f64 {
    let fx = clampd((x - m.x0) / m.step, 0., f64::from(m.w - 1));
    let fy = clampd((y - m.y0) / m.step, 0., f64::from(m.h - 1));
    let i = (0.max(m.w - 2)).min(fx as i32);
    let j = (0.max(m.h - 2)).min(fy as i32);
    let i2 = (m.w - 1).min(i + 1);
    let j2 = (m.h - 1).min(j + 1);
    let u = if m.w > 1 { fx - f64::from(i) } else { 0. };
    let v = if m.h > 1 { fy - f64::from(j) } else { 0. };
    let d = |j: i32, i: i32| f64::from(m.data[(j * m.w + i) as usize]);
    ((d(j, i) * (1. - u) + d(j, i2) * u) * (1. - v) + (d(j2, i) * (1. - u) + d(j2, i2) * u) * v) / 255.
}
fn substeps(w: f64, z: f64, dt: f64) -> i32 {
    let (a, b) = (w * w * dt * dt, 2. * z * w * dt);
    let mut n = 1;
    while a / f64::from(n * n) + (2. * b) / f64::from(n) > 1. && n < 32 {
        n += 1;
    }
    n
}
fn soft_limit(v: f64, m: f64) -> f64 {
    m * (v / m).tanh()
}
fn cheek_dist(c: &PartDef, x: f64, y: f64) -> f64 {
    (sq((x - c.center[0]) / c.radius[0]) + sq((y - c.center[1]) / c.radius[1])).sqrt()
}
fn pulse_unit(hz: f64, z: f64) -> f64 {
    let w = 2. * PI * hz;
    let h = 1.0 / 960.;
    let (mut th, mut om, mut peak) = (0f64, 0f64, 0f64);
    let mut t = 0.;
    while t < 0.6 {
        let f = if t < TWITCH_PUSH { sq((PI * t / TWITCH_PUSH).sin()) } else { 0. };
        om += (-w * w * th - 2. * z * w * om + f) * h;
        th += om * h;
        peak = peak.max(th);
        t += h;
    }
    if peak > 0. { 1. / peak } else { 0. }
}
fn all(v: &[f64; 4], lim: f64) -> bool {
    v.iter().all(|e| e.abs() < lim)
}
fn zero(v: &[f64; 4]) -> bool {
    v.iter().all(|&e| e == 0.)
}
fn drag_cap(dx: f64, dy: f64, dir: Vec2, reach: f64, inward: f64) -> Vec2 {
    let k = 1e-3f64.max(inward);
    let a = dx * dir[0] + dy * dir[1];
    let (tx, ty) = (dx - a * dir[0], dy - a * dir[1]);
    let ia = if a > 0. { a / k } else { a };
    let l = (ia * ia + tx * tx + ty * ty).sqrt();
    if !(l > 1e-6) || !(reach > 0.) {
        return [0., 0.];
    }
    let c = (reach * (l / reach).tanh()) / l;
    let ca = ia * c * if a > 0. { k } else { 1. };
    [ca * dir[0] + tx * c, ca * dir[1] + ty * c]
}
fn cap_along(r: &SoftRun, dx: f64, dy: f64) -> f64 {
    if r.caps.is_empty() || !(dx * dx + dy * dy > 1e-12) {
        return r.cap;
    }
    let mut a = dy.atan2(dx) / (2. * PI);
    a = (a - a.floor()) * CAP_WAYS as f64;
    let i0 = (a as i32 as usize) % CAP_WAYS;
    r.cap.max(r.caps[i0].min(r.caps[(i0 + 1) % CAP_WAYS]))
}
/// The weight gradient over a triangle.
fn gradient(r: &[f32], a: u32, b: u32, c: u32, db: f64, dc: f64) -> Option<(f64, f64)> {
    let f = |i: u32| f64::from(r[i as usize]);
    let (ax, ay) = (f(2 * a), f(2 * a + 1));
    let (ux, uy) = (f(2 * b) - ax, f(2 * b + 1) - ay);
    let (vx, vy) = (f(2 * c) - ax, f(2 * c + 1) - ay);
    let det = ux * vy - uy * vx;
    if !(det.abs() > 1e-9) {
        return None;
    }
    Some(((db * vy - dc * uy) / det, (dc * ux - db * vx) / det))
}

/// Where a part acts (rest position → weight 0..1), `SoftField`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftField {
    len: f64,
    /// Zero outside this box.
    pub bbox: [f64; 4],
    pub cost: f64,
}
impl SoftField {
    pub fn new(def: &PartDef) -> Self {
        let mut f = Self { len: 0., bbox: [0.; 4], cost: 1. };
        let pin: f64 = def.pins.iter().map(|p| p.line.len() as f64 - 1.0).sum();
        match def.kind {
            PartKind::Ear => {
                let mut b = [INF, INF, -INF, -INF];
                for q in &def.spine {
                    b = [b[0].min(q[0]), b[1].min(q[1]), b[2].max(q[0]), b[3].max(q[1])];
                }
                for i in 1..def.spine.len() {
                    f.len += (sq(def.spine[i][0] - def.spine[i - 1][0]) + sq(def.spine[i][1] - def.spine[i - 1][1])).sqrt();
                }
                let pad = def.width[0].max(def.width[1]) + def.feather * def.width[0] + 1.;
                f.bbox = [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad];
                f.cost = def.spine.len() as f64 - 1.0 + pin;
            }
            PartKind::Cheek => {
                f.bbox = [def.center[0] - def.radius[0], def.center[1] - def.radius[1], def.center[0] + def.radius[0], def.center[1] + def.radius[1]];
                f.cost = 1. + pin;
            }
            PartKind::Mass => {
                let mut b = [INF, INF, -INF, -INF];
                let reach = 1. + def.band[0].max(def.band[1].max(def.band[2]));
                for l in &def.lobes {
                    b[0] = b[0].min(l.center[0] - l.radius[0] * reach);
                    b[2] = b[2].max(l.center[0] + l.radius[0] * reach);
                    b[1] = b[1].min(l.center[1] - l.radius[1] * reach);
                    b[3] = b[3].max(l.center[1] + l.radius[1] * reach);
                }
                f.bbox = b;
                f.cost = def.lobes.len() as f64 + pin;
            }
        }
        f
    }
    pub fn shared(&self, d: &PartDef, x: f64, y: f64) -> f64 {
        let mut w = 1.;
        for c in &d.cuts {
            let v = if c.axis_x { x } else { y };
            w *= if c.from < c.to { step01(c.from, c.to, v) } else { 1. - step01(c.to, c.from, v) };
            if w <= 0. {
                return 0.;
            }
        }
        for p in &d.pins {
            w *= step01(p.near, p.far, line_dist(x, y, &p.line));
            if w <= 0. {
                return 0.;
            }
        }
        match &d.mask {
            Some(m) => w * mask_at(m, x, y),
            None => w,
        }
    }
    pub fn cheek_env(&self, d: &PartDef, x: f64, y: f64) -> f64 {
        let q = cheek_dist(d, x, y);
        if q >= 1. {
            return 0.;
        }
        let w = 1. - step01(0.8, 1., q);
        if w > 0. { w * self.shared(d, x, y) } else { 0. }
    }
    pub fn at(&self, d: &PartDef, x: f64, y: f64) -> f64 {
        let w = match d.kind {
            PartKind::Ear => {
                let (mut bd, mut bs, mut acc) = (INF, 0., 0.);
                let s = &d.spine;
                for i in 0..s.len().saturating_sub(1) {
                    let (vx, vy) = (s[i + 1][0] - s[i][0], s[i + 1][1] - s[i][1]);
                    let l2 = vx * vx + vy * vy;
                    let l = l2.sqrt();
                    if l2 > 0. {
                        let t = clamp01(((x - s[i][0]) * vx + (y - s[i][1]) * vy) / l2);
                        let q = (sq(x - s[i][0] - t * vx) + sq(y - s[i][1] - t * vy)).sqrt();
                        if q < bd {
                            bd = q;
                            bs = acc + t * l;
                        }
                    }
                    acc += l;
                }
                let u = bs / self.len;
                let hw = d.width[0] + (d.width[1] - d.width[0]) * u;
                step01(0., d.bend, u) * (1. - step01(hw, hw + d.feather * d.width[0], bd))
            }
            PartKind::Cheek => {
                let q = cheek_dist(d, x, y);
                if q >= 1. { 0. } else { 1. - step01(d.core, 1., q) }
            }
            PartKind::Mass => {
                let mut r = 1.;
                for l in &d.lobes {
                    r *= 1. - lobe_at(l, d.band, x, y).0;
                }
                1. - r
            }
        };
        if w > 0. { w * self.shared(d, x, y) } else { 0. }
    }
}
/// `lobeAt`: the lobe weight and the lobe-relative coordinates.
pub fn lobe_at(l: &Lobe, band: Vec3, x: f64, y: f64) -> (f64, Vec2) {
    let ux = (x - l.center[0]) / l.radius[0];
    let uy = (y - l.center[1]) / l.radius[1];
    let q = (ux * ux + uy * uy).sqrt();
    if q <= 1. {
        return (1., [ux, uy]);
    }
    let v = if uy < 0. { band[0] } else { band[2] };
    let b = band[1] + (v - band[1]) * (uy * uy) / (q * q);
    (1. - step01(1., 1. + b, q), [ux, uy])
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pulse {
    pub t0: f64,
    pub k: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    pub on: bool,
    pub at: Vec2,
    pub drag: Vec2,
    pub moved: bool,
    pub t0: f64,
    pub up: f64,
    pub cancel: bool,
    pub last: f64,
}
impl Default for Hold {
    fn default() -> Self {
        Self { on: false, at: [0.; 2], drag: [0.; 2], moved: false, t0: -INF, up: -INF, cancel: false, last: -INF }
    }
}

/// The running state of one part (`SoftRun`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftRun {
    pub def: PartDef,
    pub field: SoftField,
    pub p: Vec2,
    pub v: Vec2,
    pub a: Vec2,
    pub started: bool,
    // Ear.
    pub root: Vec2,
    pub axis: Vec2,
    pub reach: f64,
    pub out: f64,
    pub theta: f64,
    pub omega: f64,
    pub unit: f64,
    pub pulses: Vec<Pulse>,
    // Cheek and mass.
    pub anchor: Vec2,
    pub lobes: i32,
    pub x: [f64; 4],
    pub u: [f64; 4],
    pub shown: [f64; 4],
    pub mouth: f64,
    pub hold: Hold,
    pub press: f64,
    pub pv: f64,
    pub press_at: Vec2,
    pub dir: Vec2,
    pub cap: f64,
    pub caps: Vec<f64>,
    pub dent_norm: f64,
}
impl SoftRun {
    pub fn new(def: PartDef) -> Self {
        Self {
            field: SoftField::new(&def),
            def,
            p: [0.; 2],
            v: [0.; 2],
            a: [0.; 2],
            started: false,
            root: [0.; 2],
            axis: [0.; 2],
            reach: 1.,
            out: 1.,
            theta: 0.,
            omega: 0.,
            unit: 0.,
            pulses: vec![],
            anchor: [0.; 2],
            lobes: 1,
            x: [0.; 4],
            u: [0.; 4],
            shown: [0.; 4],
            mouth: 0.,
            hold: Hold::default(),
            press: 0.,
            pv: 0.,
            press_at: [0.; 2],
            dir: [0.; 2],
            cap: INF,
            caps: vec![],
            dent_norm: 1.,
        }
    }
    pub fn is_ear(&self) -> bool {
        self.def.kind == PartKind::Ear
    }
    pub fn is_cheek(&self) -> bool {
        self.def.kind == PartKind::Cheek
    }
    pub fn is_mass(&self) -> bool {
        self.def.kind == PartKind::Mass
    }
    pub fn at(&self, x: f64, y: f64) -> f64 {
        self.field.at(&self.def, x, y)
    }
}

/// Inputs of one part step (`SoftInput`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoftInput {
    pub dt: f64,
    pub time: f64,
    pub gain: f64,
    pub root: Vec2,
    pub roll: f64,
    pub mouth: f64,
    pub breath: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    t: f64,
    run: usize,
    deg: f64,
}

/// All soft parts of a character (`SoftRig`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftRig {
    pub runs: Vec<SoftRun>,
    pub has_ears: bool,
    pub has_cheeks: bool,
    pub has_shifts: bool,
    pub touch_down_t: f64,
    pub touch_up_t: f64,
    pub touch_cancel: bool,
    random: Random,
    next: f64,
    pending: Vec<Pending>,
}
impl SoftRig {
    pub fn new(mut runs: Vec<SoftRun>, head_cx: f64, mid_x: f64, now: f64, seed: u32) -> Self {
        let mut random = Random(seed);
        let next = now + TWITCH_FIRST + random.next() * TWITCH_FIRST_SPREAD;
        let (mut has_ears, mut has_cheeks, mut has_shifts) = (false, false, false);
        for r in &mut runs {
            let d = &r.def;
            if r.def.kind == PartKind::Ear {
                has_ears = true;
                let (a, t) = (d.spine[0], d.spine[d.spine.len() - 1]);
                r.root = a;
                r.reach = (t[0] - a[0]).hypot(t[1] - a[1]);
                if !(r.reach > 0.) {
                    r.reach = 1.;
                }
                r.axis = [(t[0] - a[0]) / r.reach, (t[1] - a[1]) / r.reach];
                r.out = sign(-r.axis[1] * (t[0] - head_cx));
                if r.out == 0. {
                    r.out = 1.;
                }
                r.unit = pulse_unit(d.hz, d.damp);
            } else {
                has_shifts = true;
                if r.def.kind == PartKind::Cheek {
                    has_cheeks = true;
                    r.anchor = d.center;
                    r.dir = [sign(mid_x - d.center[0]), 0.];
                } else {
                    r.lobes = d.lobes.len() as i32;
                    let n = f64::from(r.lobes);
                    let mut anchor = [0.; 2];
                    for l in &d.lobes {
                        anchor[0] += l.center[0] / n;
                        anchor[1] += l.center[1] / n;
                    }
                    r.anchor = anchor;
                }
                r.press_at = r.anchor;
            }
        }
        Self { runs, has_ears, has_cheeks, has_shifts, touch_down_t: -INF, touch_up_t: -INF, touch_cancel: false, random, next, pending: vec![] }
    }
    /// Schedules ear twitches (`frame`).
    pub fn frame(&mut self, time: f64, gain: f64) {
        if !self.has_ears {
            return;
        }
        if gain <= 0. {
            self.pending.clear();
        }
        if time < self.next {
            return;
        }
        let mut ear = None;
        let mut tw = Vec::new();
        for (i, r) in self.runs.iter().enumerate() {
            if r.is_ear() {
                ear.get_or_insert(i);
                if r.def.twitch > 0. {
                    tw.push(i);
                }
            }
        }
        if gain > 0. && !tw.is_empty() {
            let both = self.random.next() < TWITCH_BOTH;
            let first = (self.random.next() * tw.len() as f64) as usize;
            for (k, &i) in tw.iter().enumerate() {
                if !both && k != first {
                    continue;
                }
                let deg = self.runs[i].def.twitch * (0.8 + 0.4 * self.random.next()) * gain;
                let t = time + if both && k != first { TWITCH_LAG + TWITCH_LAG_SPREAD * self.random.next() } else { 0. };
                self.pending.push(Pending { t, run: i, deg });
            }
        }
        let ev = self.runs[tw.first().copied().or(ear).unwrap()].def.twitch_every;
        self.next = time + ev[0] + self.random.next() * (ev[1] - ev[0]);
    }
    fn follow(r: &mut SoftRun, wx: f64, wy: f64, dt: f64) {
        let inv = 1. / dt.max(1e-4);
        let ks = 1f64.min(dt * 25.);
        if !r.started {
            r.p = [wx, wy];
            r.v = [0.; 2];
            r.a = [0.; 2];
            r.started = true;
        }
        let w = [wx, wy];
        for i in 0..2 {
            let v = r.v[i] + ((w[i] - r.p[i]) * inv - r.v[i]) * ks;
            r.a[i] += ((v - r.v[i]) * inv - r.a[i]) * ks;
            r.p[i] = w[i];
            r.v[i] = v;
        }
    }
    pub fn step_ear(&mut self, i: usize, k: &SoftInput) {
        if !(k.gain > 0.) || !(k.root[0] + k.root[1]).is_finite() {
            Self::rest(&mut self.runs[i]);
            return;
        }
        if !(k.dt > 0.) {
            return;
        }
        let r = &mut self.runs[i];
        Self::follow(r, k.root[0], k.root[1], k.dt);
        let d = &r.def;
        let w = 2. * PI * d.hz;
        let z = d.damp;
        let at = -1f64.min(d.hang * k.gain) * k.roll;
        let (c, s) = (k.roll.cos(), k.roll.sin());
        let ex = r.axis[0] * c - r.axis[1] * s;
        let ey = r.axis[0] * s + r.axis[1] * c;
        let mut f = d.drive * k.gain * (-(r.a[0] * -ey + r.a[1] * ex) / r.reach);
        for q in &mut self.pending {
            if q.run == i && q.t <= k.time {
                r.pulses.push(Pulse { t0: q.t, k: r.out * r.unit * q.deg * PI / 180. });
                q.t = INF;
            }
        }
        if r.pulses.len() > 4 {
            let n = r.pulses.len() - 4;
            r.pulses.drain(..n);
        }
        for q in &r.pulses {
            let u = k.time - q.t0;
            if u > 0. && u < TWITCH_PUSH {
                f += q.k * sq((PI * u / TWITCH_PUSH).sin());
            }
        }
        r.pulses.retain(|q| !(k.time - q.t0 > TWITCH_PUSH));
        let n = substeps(w, z, k.dt);
        let h = k.dt / f64::from(n);
        for _ in 0..n {
            r.omega += (-w * w * (r.theta - at) - 2. * z * w * r.omega + f) * h;
            r.theta += r.omega * h;
        }
        let m = r.def.max_angle * PI / 180.;
        if r.theta > m + at {
            r.theta = m + at;
            r.omega = 0f64.min(r.omega);
        }
        if r.theta < -m + at {
            r.theta = -m + at;
            r.omega = 0f64.max(r.omega);
        }
        if !(r.theta + r.omega + r.a[0] + r.a[1] + r.v[0] + r.v[1]).is_finite() {
            Self::rest(r);
        } else if at.abs() < REST_ANGLE && r.theta.abs() < REST_ANGLE && r.omega.abs() < REST_SPEED && r.pulses.is_empty() {
            r.theta = 0.;
            r.omega = 0.;
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn spring(r: &mut SoftRun, j: usize, w: f64, z: f64, fx: f64, fy: f64, tx: f64, ty: f64, dt: f64) {
        let n = substeps(w, z, dt);
        let i = 2 * j;
        let (h, w2, c) = (dt / f64::from(n), w * w, 2. * z * w);
        for _ in 0..n {
            r.u[i] += (-w2 * (r.x[i] - tx) - c * r.u[i] + fx) * h;
            r.u[i + 1] += (-w2 * (r.x[i + 1] - ty) - c * r.u[i + 1] + fy) * h;
            r.x[i] += r.u[i] * h;
            r.x[i + 1] += r.u[i + 1] * h;
        }
    }
    pub fn step_shift(&mut self, i: usize, k: &SoftInput) {
        if !(k.gain > 0.) {
            self.rest_shift(i);
            return;
        }
        let (dt, g) = (k.dt, k.gain);
        if !(dt > 0.) || !(k.root[0] + k.root[1]).is_finite() {
            return;
        }
        if self.runs[i].is_cheek() {
            if self.runs[i].hold.on && k.time - self.runs[i].hold.last > HOLD_LOST {
                self.touch_up(k.time, true);
            }
            let r = &mut self.runs[i];
            let h = r.hold;
            let held = h.on || (k.time - h.t0 < MIN_PRESS && h.up >= h.t0 && !h.cancel);
            let press_t = if held && !h.moved { 1. } else { 0. };
            if !held && zero(&r.x) && zero(&r.u) && r.press == 0. && r.pv == 0. {
                Self::show(r, g);
                return;
            }
            let drag = h.on && h.moved;
            let d = r.def.clone();
            let reach = (g * d.reach).min(if drag { cap_along(r, h.drag[0], h.drag[1]) } else { r.cap });
            let q = if drag { drag_cap(h.drag[0], h.drag[1], r.dir, reach, d.inward) } else { [0., 0.] };
            let inn = press_t * d.squish * (g * d.reach).min(r.cap);
            let (tx, ty) = (q[0] + inn * r.dir[0], q[1] + inn * r.dir[1]);
            Self::spring(r, 0, 2. * PI * if held { HOLD_HZ } else { d.hz }, if held { HOLD_DAMP } else { d.damp }, 0., 0., tx, ty, dt);
            let wp = 2. * PI * if press_t != 0. { PRESS_IN_HZ } else { d.hz * 1.3 };
            let zp = if press_t != 0. { PRESS_IN_DAMP } else { d.damp };
            let m = substeps(wp, zp, dt);
            let hp = dt / f64::from(m);
            for _ in 0..m {
                r.pv += (-wp * wp * (r.press - press_t) - 2. * zp * wp * r.pv) * hp;
                r.press += r.pv * hp;
            }
            if !held && all(&r.x, REST_PX) && all(&r.u, REST_PX_SPEED) && r.press.abs() < 1e-5 && r.pv.abs() < 1e-4 {
                r.x = [0.; 4];
                r.u = [0.; 4];
                r.press = 0.;
                r.pv = 0.;
            }
        } else {
            let r = &mut self.runs[i];
            let mouth = if k.mouth.is_finite() { clamp01(k.mouth) } else { 0. };
            if !r.started {
                r.mouth = mouth;
            }
            Self::follow(r, k.root[0], k.root[1], dt);
            let d = r.def.clone();
            let w = 2. * PI * d.hz;
            let w2 = w * w;
            let lm = 0.5 * d.max;
            let dm = 0f64.max(mouth - r.mouth) / dt.max(1e-4);
            r.mouth = mouth;
            let fx = g * (-d.drive * d.side * r.a[0] - w2 * soft_limit(d.lag * r.v[0], lm));
            let fy = g * (-d.drive * r.a[1] - w2 * soft_limit(d.lag * r.v[1], lm) + d.talk * dm);
            let by = -g * d.breath * if k.breath.is_finite() { k.breath } else { 0. };
            Self::spring(r, 0, w, d.damp, fx, fy, 0., by, dt);
            if r.lobes > 1 {
                Self::spring(r, 1, w * d.pair_hz, d.damp, fx, fy, 0., by, dt);
            }
            if by == 0. && all(&r.x, REST_PX) && all(&r.u, REST_PX_SPEED) {
                r.x = [0.; 4];
                r.u = [0.; 4];
            }
        }
        let r = &self.runs[i];
        let mut sum = r.a[0] + r.a[1] + r.v[0] + r.v[1] + r.press + r.pv;
        for j in 0..4 {
            sum += r.x[j] + r.u[j];
        }
        if !sum.is_finite() {
            self.rest_shift(i);
            return;
        }
        Self::show(&mut self.runs[i], g);
    }
    fn show(r: &mut SoftRun, gain: f64) {
        let d = &r.def;
        let x = r.x;
        if r.def.kind == PartKind::Mass {
            r.shown[0] = soft_limit(x[0], d.max);
            r.shown[1] = soft_limit(x[1], d.max);
            if r.lobes > 1 {
                r.shown[2] = soft_limit(d.pair_gain * x[2], d.max);
                r.shown[3] = soft_limit(d.pair_gain * x[3], d.max);
            }
            return;
        }
        let cap = cap_along(r, x[0], x[1]);
        let l = (x[0] * x[0] + x[1] * x[1]).sqrt();
        let k = if l > cap { cap / l } else { 1. };
        r.shown[0] = x[0] * k;
        r.shown[1] = x[1] * k;
        r.shown[3] = 0.;
        let most = DENT_MAX.min(0f64.max(BEND_MAX - if cap < INF { FOLD_SHARE * l * k / cap } else { 0. }) / 1e-6f64.max(r.dent_norm));
        r.shown[2] = if r.press == 0. { 0. } else { clampd(r.press * r.def.press * gain, -most, most) };
    }
    /// Drops the twitches already delivered.
    pub fn settle(&mut self) {
        self.pending.retain(|q| q.t != INF);
    }
    pub fn still(&self) -> bool {
        self.runs.iter().all(|r| if r.is_ear() { r.theta == 0. } else { zero(&r.shown) })
    }
    pub fn held(&self) -> Option<usize> {
        self.runs.iter().position(|r| r.hold.on)
    }
    pub fn touch_down(&mut self, i: usize, at: Vec2, rest: Vec2, time: f64) {
        if self.held().is_some() {
            self.touch_up(time, true);
        }
        let r = &mut self.runs[i];
        r.hold = Hold { on: true, at, t0: time, last: time, ..Hold::default() };
        r.press_at = rest;
        r.dent_norm = 1.;
        self.touch_down_t = time;
        self.touch_up_t = -INF;
        self.touch_cancel = false;
    }
    pub fn touch_move(&mut self, dx: f64, dy: f64, time: f64) {
        let Some(i) = self.held() else { return };
        if !(dx + dy).is_finite() {
            return;
        }
        let r = &mut self.runs[i];
        r.hold.drag = [dx, dy];
        r.hold.last = time;
        if dx.hypot(dy) > DRAG_SLOP {
            r.hold.moved = true;
        }
    }
    pub fn touch_up(&mut self, time: f64, cancel: bool) {
        let Some(i) = self.held() else { return };
        let r = &mut self.runs[i];
        r.hold.on = false;
        r.hold.up = time;
        r.hold.cancel = cancel;
        self.touch_up_t = time;
        self.touch_cancel = cancel;
    }
    fn rest(r: &mut SoftRun) {
        r.theta = 0.;
        r.omega = 0.;
        r.started = false;
        r.pulses.clear();
    }
    fn rest_shift(&mut self, i: usize) {
        let r = &mut self.runs[i];
        r.x = [0.; 4];
        r.u = [0.; 4];
        r.shown = [0.; 4];
        r.started = false;
        r.mouth = 0.;
        r.press = 0.;
        r.pv = 0.;
        if r.hold.on {
            self.touch_up_t = -INF;
            self.touch_cancel = true;
        }
        self.runs[i].hold = Hold::default();
    }
    pub fn reset(&mut self) {
        for i in 0..self.runs.len() {
            if self.runs[i].is_ear() {
                Self::rest(&mut self.runs[i]);
            } else {
                self.rest_shift(i);
            }
        }
        self.pending.clear();
        self.touch_down_t = -INF;
        self.touch_up_t = -INF;
        self.touch_cancel = false;
    }
}

/// What a vertex takes from a part (`vertexData`): 3 floats for an ear, 4
/// for a cheek, 6 for a mass.
pub fn vertex_data(r: &SoftRun, x: f64, y: f64, w: f64, o: &mut Vec<f32>) {
    let mut put = |v: &[f64]| o.extend(v.iter().map(|&e| e as f32));
    let d = &r.def;
    if r.is_ear() {
        put(&[w, x - r.root[0], y - r.root[1]]);
        return;
    }
    if r.is_cheek() {
        put(&[w, r.field.cheek_env(d, x, y), x, y]);
        return;
    }
    let (a, ua) = lobe_at(&d.lobes[0], d.band, x, y);
    let (b, ub) = if d.lobes.len() > 1 { lobe_at(&d.lobes[1], d.band, x, y) } else { (0., [0., 0.]) };
    let n = a + b;
    if !(n > 1e-6) {
        put(&[0., 0., 1., 1., 0., 0.]);
        return;
    }
    let sw = |v: f64| 1. + d.swing * clampd(v, -1., 1.5);
    put(&[a / n * w, b / n * w, sw(ua[1]), sw(ub[1]), clampd(ua[0], -1.5, 1.5), clampd(ub[0], -1.5, 1.5)]);
}
/// Adds a part's displacement to vertices `idx` (`moveVertices`), rotated
/// by (rc, rs); `out_b` receives the same offsets when given.
pub fn move_vertices(r: &SoftRun, idx: &[i32], d: &[f32], out: &mut [f32], mut out_b: Option<&mut [f32]>, rc: f64, rs: f64) {
    let mut add = |v: i32, x: f64, y: f64| {
        let v = v as usize;
        out[2 * v] += x as f32;
        out[2 * v + 1] += y as f32;
        if let Some(b) = out_b.as_deref_mut() {
            b[2 * v] += x as f32;
            b[2 * v + 1] += y as f32;
        }
    };
    let s = r.shown;
    let df = &r.def;
    if r.is_ear() {
        if r.theta == 0. {
            return;
        }
        for (k, &v) in idx.iter().enumerate() {
            let a = r.theta * f64::from(d[3 * k]);
            if a == 0. {
                continue;
            }
            let (c, sn) = (a.cos() - 1., a.sin());
            let (qx, qy) = (f64::from(d[3 * k + 1]), f64::from(d[3 * k + 2]));
            let (dx, dy) = (c * qx - sn * qy, sn * qx + c * qy);
            add(v, dx * rc - dy * rs, dx * rs + dy * rc);
        }
        return;
    }
    if zero(&s) {
        return;
    }
    if r.is_cheek() {
        let rp2 = sq(DENT_R * df.radius[0].min(df.radius[1]));
        for (k, &v) in idx.iter().enumerate() {
            let e = |j: usize| f64::from(d[4 * k + j]);
            let (mut ux, mut uy) = (s[0] * e(0), s[1] * e(0));
            if s[2] != 0. {
                let (qx, qy) = (e(2) - r.press_at[0], e(3) - r.press_at[1]);
                let g = (-(qx * qx + qy * qy) / rp2).exp() * e(1) * s[2];
                ux -= g * qx;
                uy -= g * qy;
            }
            add(v, ux * rc - uy * rs, ux * rs + uy * rc);
        }
        return;
    }
    let (x, y) = (s[0], s[1]);
    let (x2, y2) = if r.lobes > 1 { (s[2], s[3]) } else { (x, y) };
    for (k, &v) in idx.iter().enumerate() {
        let e = |j: usize| f64::from(d[6 * k + j]);
        add(v, e(0) * (x * e(2) - df.squash * y * e(4)) + e(1) * (x2 * e(3) - df.squash * y2 * e(5)), e(0) * y * e(2) + e(1) * y2 * e(3));
    }
}
/// `pullSlopes`: how far a part can pull before its mesh folds.
pub fn pull_slopes(rest: &[f32], tri: &[u32], w: &[f32], steepest: &mut f64, ways: &mut Vec<f64>) {
    ways.resize(CAP_WAYS, 0.0);
    for t in tri.chunks_exact(3) {
        let (a, b, c) = (t[0], t[1], t[2]);
        let (wa, wb, wc) = (w[a as usize], w[b as usize], w[c as usize]);
        if wa == wb && wb == wc {
            continue;
        }
        let Some((gx, gy)) = gradient(rest, a, b, c, f64::from(wb) - f64::from(wa), f64::from(wc) - f64::from(wa)) else { continue };
        *steepest = steepest.max((gx * gx + gy * gy).sqrt());
        for (k, way) in ways.iter_mut().enumerate() {
            let ang = 2. * PI * k as f64 / CAP_WAYS as f64;
            *way = way.max(-(gx * ang.cos() + gy * ang.sin()));
        }
    }
}
/// `dentNorm`: the strongest stretch a unit press makes.
pub fn dent_norm(rest: &[f32], tri: &[u32], env: &[f32], at: Vec2, rp: f64) -> f64 {
    let n = env.len();
    let (mut dx, mut dy) = (vec![0f64; n], vec![0f64; n]);
    for i in 0..n {
        if env[i] > 0. {
            let qx = f64::from(rest[2 * i]) - at[0];
            let qy = f64::from(rest[2 * i + 1]) - at[1];
            let g = f64::from(env[i]) * (-(qx * qx + qy * qy) / (rp * rp)).exp();
            dx[i] = -g * qx;
            dy[i] = -g * qy;
        }
    }
    let mut most = 0f64;
    for t in tri.chunks_exact(3) {
        let (a, b, c) = (t[0], t[1], t[2]);
        let (ia, ib, ic) = (a as usize, b as usize, c as usize);
        if env[ia] == 0. && env[ib] == 0. && env[ic] == 0. {
            continue;
        }
        let Some((m00, m01)) = gradient(rest, a, b, c, dx[ib] - dx[ia], dx[ic] - dx[ia]) else { continue };
        let Some((m10, m11)) = gradient(rest, a, b, c, dy[ib] - dy[ia], dy[ic] - dy[ia]) else { continue };
        let tr = m00 * m00 + m01 * m01 + m10 * m10 + m11 * m11;
        let det = m00 * m11 - m01 * m10;
        most = most.max(((tr + 0f64.max(tr * tr - 4. * det * det).sqrt()) / 2.).sqrt());
    }
    most
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ear() -> PartDef {
        PartDef { id: "ear".into(), spine: vec![[10., 10.], [10., 0.]], width: [4., 2.], feather: 0.35, bend: 1., hz: 5., damp: 0.5, drive: 4., max_angle: 12., twitch: 7., ..PartDef::default() }
    }

    #[test]
    fn an_ear_twitches_and_settles_inside_its_angle() {
        let mut rig = SoftRig::new(vec![SoftRun::new(ear())], 0., 0., 0., 7);
        let mut moved = false;
        let dt = 1. / 60.;
        for f in 0..60 * 12 {
            let time = f64::from(f) * dt;
            rig.frame(time, 1.);
            rig.step_ear(0, &SoftInput { dt, time, gain: 1., root: [10., 10.], ..SoftInput::default() });
            rig.settle();
            let th = rig.runs[0].theta;
            assert!(th.abs() <= 12. * PI / 180. + 1e-9);
            moved |= th != 0.;
        }
        assert!(moved);
        assert!(rig.runs[0].at(10., 5.) > 0.);
        assert_eq!(rig.runs[0].at(100., 100.), 0.);
    }

    #[test]
    fn a_pressed_cheek_dents_and_returns_to_rest() {
        let cheek = PartDef { kind: PartKind::Cheek, id: "c".into(), center: [20., 20.], radius: [8., 6.], reach: 1.28, core: 0.4, hz: 5., damp: 0.3, inward: 0.4, press: 0.45, squish: 0.5, ..PartDef::default() };
        let mut rig = SoftRig::new(vec![SoftRun::new(cheek)], 0., 50., 0., 1);
        rig.touch_down(0, [20., 20.], [20., 20.], 0.);
        let dt = 1. / 60.;
        for f in 0..30 {
            rig.step_shift(0, &SoftInput { dt, time: f64::from(f) * dt, gain: 1., root: [0., 0.], ..SoftInput::default() });
        }
        assert!(rig.runs[0].shown[2] > 0.);
        rig.touch_up(0.5, false);
        for f in 30..600 {
            rig.step_shift(0, &SoftInput { dt, time: f64::from(f) * dt, gain: 1., root: [0., 0.], ..SoftInput::default() });
        }
        assert!(rig.still());
    }
}
