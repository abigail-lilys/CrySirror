// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! Pose and expression parameters, motion preferences (tuning) and effect
//! strengths. Adaptation of krkrlivliv 167b98e4 `src/core/Params.{h,cpp}`
//! (LivLiv Player, Apache-2.0; see the module notice).
use super::{clamp01, smooth};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Params {
    /// -30..30 degrees.
    pub angle_x: f64,
    pub angle_y: f64,
    pub angle_z: f64,
    /// 0..1.
    pub eye_l_open: f64,
    pub eye_r_open: f64,
    /// -1..1.
    pub eye_ball_x: f64,
    pub eye_ball_y: f64,
    pub brow_l_y: f64,
    pub brow_r_y: f64,
    /// 0..1.
    pub mouth_open: f64,
    pub smile: f64,
    /// -1 (o, u) .. 1 (i, e).
    pub vowel: f64,
    /// -10..10 degrees.
    pub body_x: f64,
    pub body_z: f64,
    /// 0..1.
    pub breath: f64,
}
impl Default for Params {
    fn default() -> Self {
        Self {
            angle_x: 0.,
            angle_y: 0.,
            angle_z: 0.,
            eye_l_open: 1.,
            eye_r_open: 1.,
            eye_ball_x: 0.,
            eye_ball_y: 0.,
            brow_l_y: 0.,
            brow_r_y: 0.,
            mouth_open: 0.,
            smile: 0.,
            vowel: 0.,
            body_x: 0.,
            body_z: 0.,
            breath: 0.,
        }
    }
}

pub struct ParamInfo {
    pub name: &'static str,
    pub get: fn(&Params) -> f64,
    pub field: fn(&mut Params) -> &mut f64,
    pub lo: f64,
    pub hi: f64,
}
macro_rules! param {
    ($n:literal, $f:ident, $lo:expr, $hi:expr) => {
        ParamInfo { name: $n, get: |p| p.$f, field: |p| &mut p.$f, lo: $lo, hi: $hi }
    };
}
/// `paramInfos`, in the original order.
pub static PARAM_INFOS: [ParamInfo; 15] = [
    param!("angleX", angle_x, -30., 30.),
    param!("angleY", angle_y, -30., 30.),
    param!("angleZ", angle_z, -30., 30.),
    param!("eyeLOpen", eye_l_open, 0., 1.),
    param!("eyeROpen", eye_r_open, 0., 1.),
    param!("eyeBallX", eye_ball_x, -1., 1.),
    param!("eyeBallY", eye_ball_y, -1., 1.),
    param!("browLY", brow_l_y, -1., 1.),
    param!("browRY", brow_r_y, -1., 1.),
    param!("mouthOpen", mouth_open, 0., 1.),
    param!("smile", smile, 0., 1.),
    param!("vowel", vowel, -1., 1.),
    param!("bodyX", body_x, -10., 10.),
    param!("bodyZ", body_z, -10., 10.),
    param!("breath", breath, 0., 1.),
];
pub fn param_info(name: &str) -> Option<&'static ParamInfo> {
    PARAM_INFOS.iter().find(|i| i.name == name)
}

pub fn patch_alpha(w: f64) -> f64 {
    smooth(0.3, 0.7, w)
}

/// Thresholds of the smile-eyes picture switch.
pub mod smile_eyes {
    pub const ON: f64 = 0.52;
    pub const OFF: f64 = 0.48;
    pub const FADE: f64 = 0.06;
    pub const MARGIN: f64 = 0.08;
    pub const SOFT: f64 = 1.3;
}
pub fn step_smile_eyes(e: &mut f64, on: &mut bool, w: f64, dt: f64) {
    *on = if w >= smile_eyes::ON {
        true
    } else if w <= smile_eyes::OFF {
        false
    } else {
        *on
    };
    let k = dt.max(0.) / smile_eyes::FADE;
    *e = if *on { 1f64.min(*e + k) } else { 0f64.max(*e - k) };
}
pub fn smile_eyes_shown(prev: f64, e: f64, w: f64, goal: f64, dt: f64, before: f64) -> f64 {
    let a = patch_alpha(w);
    let want = if goal >= 0.7 {
        a.max(prev)
    } else if goal <= 0.3 {
        a.min(prev)
    } else {
        smooth(0., 1., e)
    };
    let k = (1.5 * dt.max(0.)) / smile_eyes::FADE + (a - patch_alpha(before)).abs();
    (prev + k).min((prev - k).max(want))
}
pub fn smile_eyes_alpha(e: f64, a: f64) -> f64 {
    if a >= 1. {
        1.
    } else if a <= 0. {
        0.
    } else {
        e
    }
}
pub fn eye_fade(open: f64, handover: bool) -> f64 {
    if handover {
        smooth(0.03, 0.06, open)
    } else {
        smooth(0.02, 0.2, open)
    }
}

pub const BLINK_HOLD: f64 = 0.035;
pub const OPEN_SHUT_BELOW: f64 = 0.3;
pub fn blink_open(t: f64, hold: f64) -> f64 {
    let (b, h) = (t / 0.075, hold / 0.075);
    clamp01(if b < 1. {
        1. - b
    } else if b < 1. + h {
        0.
    } else if b < 2.6 + h {
        (b - 1. - h) / 1.6
    } else {
        1.
    })
}
pub fn blink_over(t: f64, hold: f64) -> bool {
    t / 0.075 >= 2.6 + hold / 0.075
}

/// Motion preferences; a negative value means "not set".
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    pub turn: f64,
    pub nod: f64,
    pub hair: f64,
    pub blink: f64,
    pub expr: f64,
    pub mouth: f64,
    pub breath: f64,
    pub gaze: f64,
    pub hair_front: f64,
    pub hair_back: f64,
    pub fringe: f64,
    pub hair_sway: f64,
    pub hair_rest: f64,
    pub parts: f64,
    pub parts_ear: f64,
    pub parts_cheek: f64,
    pub parts_mass: f64,
    pub lash_bounce: f64,
    pub shading: f64,
    pub bangs_shadow: f64,
    pub relief: f64,
    pub full_body_wave: f64,
    pub hair_wave: f64,
    pub talk_coupling: f64,
    pub eye_jelly: f64,
    pub eye_shine: f64,
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            turn: 1.,
            nod: 1.,
            hair: 1.,
            blink: 1.,
            expr: 1.,
            mouth: 1.,
            breath: 1.,
            gaze: 1.,
            hair_front: -1.,
            hair_back: -1.,
            fringe: -1.,
            hair_sway: -1.,
            hair_rest: -1.,
            parts: -1.,
            parts_ear: -1.,
            parts_cheek: -1.,
            parts_mass: -1.,
            lash_bounce: -1.,
            shading: -1.,
            bangs_shadow: -1.,
            relief: -1.,
            full_body_wave: -1.,
            hair_wave: -1.,
            talk_coupling: -1.,
            eye_jelly: -1.,
            eye_shine: -1.,
        }
    }
}
impl Tuning {
    pub fn front(&self) -> f64 {
        if self.hair_front >= 0. { self.hair_front } else { self.hair }
    }
    pub fn back(&self) -> f64 {
        if self.hair_back >= 0. { self.hair_back } else { self.hair }
    }
    pub fn sway(&self) -> f64 {
        if self.hair_sway >= 0. { self.hair_sway } else { 1. }
    }
    pub fn rest(&self) -> f64 {
        if self.hair_rest >= 0. { self.hair_rest.min(1.) } else { 1. }
    }
}

pub struct TuningInfo {
    pub name: &'static str,
    pub snake: &'static str,
    pub field: fn(&mut Tuning) -> &mut f64,
}
macro_rules! tune {
    ($n:literal, $s:literal, $f:ident) => {
        TuningInfo { name: $n, snake: $s, field: |t| &mut t.$f }
    };
}
/// `tuningInfos`, in the original order.
pub static TUNING_INFOS: [TuningInfo; 26] = [
    tune!("turn", "turn", turn),
    tune!("nod", "nod", nod),
    tune!("hair", "hair", hair),
    tune!("hairFront", "hair_front", hair_front),
    tune!("hairBack", "hair_back", hair_back),
    tune!("hairSway", "hair_sway", hair_sway),
    tune!("hairRest", "hair_rest", hair_rest),
    tune!("blink", "blink", blink),
    tune!("expr", "expr", expr),
    tune!("mouth", "mouth", mouth),
    tune!("breath", "breath", breath),
    tune!("gaze", "gaze", gaze),
    tune!("fringe", "fringe", fringe),
    tune!("parts", "parts", parts),
    tune!("partsEar", "parts_ear", parts_ear),
    tune!("partsCheek", "parts_cheek", parts_cheek),
    tune!("partsMass", "parts_mass", parts_mass),
    tune!("lashBounce", "lash_bounce", lash_bounce),
    tune!("shading", "shading", shading),
    tune!("bangsShadow", "bangs_shadow", bangs_shadow),
    tune!("relief", "relief", relief),
    tune!("fullBodyWave", "full_body_wave", full_body_wave),
    tune!("hairWave", "hair_wave", hair_wave),
    tune!("talkCoupling", "talk_coupling", talk_coupling),
    tune!("eyeJelly", "eye_jelly", eye_jelly),
    tune!("eyeShine", "eye_shine", eye_shine),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartsGains {
    pub ear: f64,
    pub cheek: f64,
    pub mass: f64,
}
impl PartsGains {
    pub fn on(&self) -> bool {
        self.ear > 0. || self.cheek > 0. || self.mass > 0.
    }
}
fn parts_gain(v: f64) -> f64 {
    if v >= 0. { v.min(2.) } else { 1. }
}
pub fn parts_gains(t: &Tuning) -> PartsGains {
    let all = parts_gain(t.parts);
    let of = |v| 2f64.min(all * parts_gain(v));
    PartsGains { ear: of(t.parts_ear), cheek: of(t.parts_cheek), mass: of(t.parts_mass) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effects {
    pub lash: f64,
    pub shading: f64,
    pub shadow: f64,
    pub relief: f64,
    pub twist: f64,
    pub hem: f64,
    pub waist: f64,
    pub hair_wave: f64,
    pub talk: f64,
    pub jelly: f64,
    pub shine: f64,
}
pub fn effects_of(t: &Tuning, mascot: bool, keyforms: bool, physics_scale: f64) -> Effects {
    let mut e = Effects::default();
    if mascot || !(physics_scale > 0.) {
        return e;
    }
    let g = |v: f64| if v > 0. { 1.5f64.min(v) } else { 0. };
    e.lash = g(t.lash_bounce);
    e.shading = g(t.shading);
    e.shadow = g(t.bangs_shadow);
    e.twist = g(t.relief);
    e.relief = if keyforms { 0. } else { e.twist };
    e.hem = g(t.full_body_wave);
    e.waist = e.hem;
    e.hair_wave = g(t.hair_wave);
    e.talk = g(t.talk_coupling);
    e.jelly = g(t.eye_jelly);
    e.shine = if t.eye_shine > 0. { 1. } else { 0. };
    e
}

pub fn fringe_scale(d: f64, k: f64) -> f64 {
    let f = if k >= 0. { k } else { 1. };
    if f == 1. || !(d > 0.) {
        return 1.;
    }
    d.max(0.3).min(d * f) / d
}
