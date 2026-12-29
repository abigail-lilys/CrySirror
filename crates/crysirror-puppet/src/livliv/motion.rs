// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! Automatic motion: idle (blinks, gaze, breathing, small moves), actions
//! (nods and keyed moves) and talking motion. Adaptation of krkrlivliv
//! 167b98e4 `src/core/Motion.{h,cpp}` (LivLiv Player `runtime/idle.ts`,
//! `follow.ts`, `actions.ts`, `keys.ts`, `talk.ts`; Apache-2.0, see the
//! module notice). The original's shared `Random&` is passed per call.
use super::motion_tables::{IDLE_MOVES, KEYED_ACTIONS};
use super::params::{PARAM_INFOS, Params, blink_open, blink_over};
use super::{PI, Random, Vec2, clamp01, clampd, sign, smooth as ss};
use serde::{Deserialize, Serialize};

/// `[seconds, value]` keys joined by cubic Hermite segments, flat at both ends.
pub type Track = &'static [Vec2];

pub fn sample_track(k: &[Vec2], t: f64) -> f64 {
    if t <= k[0][0] {
        return k[0][1];
    }
    let n = k.len() - 1;
    if t >= k[n][0] {
        return k[n][1];
    }
    let mut i = 0;
    while t > k[i + 1][0] {
        i += 1;
    }
    let slope = |j: usize| if j == 0 || j >= n { 0. } else { (k[j + 1][1] - k[j - 1][1]) / (k[j + 1][0] - k[j - 1][0]) };
    let h = k[i + 1][0] - k[i][0];
    let u = (t - k[i][0]) / h;
    let (u2, u3) = (u * u, u * u * u);
    (2. * u3 - 3. * u2 + 1.) * k[i][1] + (u3 - 2. * u2 + u) * slope(i) * h + (-2. * u3 + 3. * u2) * k[i + 1][1] + (u3 - u2) * slope(i + 1) * h
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    AngleX,
    AngleY,
    AngleZ,
    BodyX,
    BodyZ,
    EyeBallX,
    EyeBallY,
    Eye,
    EyeL,
    EyeR,
    Brow,
    BrowL,
    BrowR,
    MouthOpen,
    Vowel,
    Breath,
    Y,
    S,
}
pub struct KeyedMove {
    pub id: &'static str,
    pub dur: f64,
    pub whole_eye: bool,
    pub uses_face: bool,
    pub tracks: &'static [(Channel, Track)],
}
pub fn idle_moves() -> &'static [KeyedMove] {
    IDLE_MOVES
}
pub fn keyed_actions() -> &'static [KeyedMove] {
    KEYED_ACTIONS
}

/// Up to `k` keeps `v`; beyond, eases towards `cap`.
fn knee(v: f64, k: f64, cap: f64) -> f64 {
    let a = v.abs();
    if a <= k { v } else { sign(v) * (k + (cap - k) * ((a - k) / (cap - k)).tanh()) }
}
fn env(s: f64, a: f64, h: f64, d: f64) -> f64 {
    if s < 0. || s > a + h + d {
        0.
    } else if s < a {
        ss(0., a, s)
    } else {
        1. - ss(a + h, a + h + d, s)
    }
}
fn noise(t: f64, seed: f64) -> f64 {
    let h = |n: f64| {
        let x = (n * 127.1 + seed * 311.7).sin() * 43758.5453;
        x - x.floor()
    };
    let i = t.floor();
    let f = t - i;
    let u = f * f * (3. - 2. * f);
    (h(i) * (1. - u) + h(i + 1.) * u) * 2. - 1.
}
fn fbm(t: f64, seed: f64) -> f64 {
    noise(t, seed) * 0.7 + noise(t * 2.3, seed + 17.) * 0.3
}
pub(crate) fn zeros() -> Params {
    let mut p = Params::default();
    for i in &PARAM_INFOS {
        *(i.field)(&mut p) = 0.;
    }
    p
}

type Field = fn(&mut Params) -> &mut f64;
const SPRING_KEY: [Field; 5] = [|p| &mut p.angle_x, |p| &mut p.angle_y, |p| &mut p.angle_z, |p| &mut p.body_x, |p| &mut p.body_z];
/// Stiffness and damping ratio.
const SPRING: [[f64; 2]; 5] = [[55., 0.72], [55., 0.72], [45., 0.75], [14., 0.9], [12., 0.9]];
const IDLE_KEY: [Field; 12] = [
    |p| &mut p.angle_x,
    |p| &mut p.angle_y,
    |p| &mut p.angle_z,
    |p| &mut p.eye_l_open,
    |p| &mut p.eye_r_open,
    |p| &mut p.eye_ball_x,
    |p| &mut p.eye_ball_y,
    |p| &mut p.brow_l_y,
    |p| &mut p.brow_r_y,
    |p| &mut p.body_x,
    |p| &mut p.body_z,
    |p| &mut p.breath,
];
fn get(p: &Params, f: Field) -> f64 {
    let mut q = *p;
    *f(&mut q)
}
fn mirrored(c: Channel) -> bool {
    matches!(c, Channel::AngleX | Channel::AngleZ | Channel::BodyX | Channel::BodyZ | Channel::EyeBallX)
}
fn track_of(m: &KeyedMove, c: Channel) -> Option<Track> {
    m.tracks.iter().find(|t| t.0 == c).map(|t| t.1)
}
const EYE_X_CAP: f64 = 0.78;
const EYE_Y_CAP: f64 = 0.55;
const ATTEND_HOLD: f64 = 2.2;

/// Where to look. `x`, `y`: the direction from the head with the screen's
/// sides at ±1; `d`: the distance from the face centre in face radii.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pointer {
    pub x: f64,
    pub y: f64,
    pub d: f64,
    pub on: bool,
    pub keep: bool,
}
impl Default for Pointer {
    fn default() -> Self {
        Self { x: 0., y: 0., d: 99., on: false, keep: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Attend {
    px: f64,
    py: f64,
    on: bool,
    moved: f64,
    speed: f64,
    engaged: bool,
    since: f64,
    x: f64,
    y: f64,
    slow: Vec2,
    soft: f64,
    side: f64,
    notice: f64,
    back: f64,
    smile: f64,
    smiled: f64,
    jitter: Vec2,
}
impl Default for Attend {
    fn default() -> Self {
        Self {
            px: 0.,
            py: 0.,
            on: false,
            moved: -99.,
            speed: 0.,
            engaged: false,
            since: 0.,
            x: 0.,
            y: 0.,
            slow: [0.; 2],
            soft: 0.,
            side: 1.,
            notice: -99.,
            back: -99.,
            smile: -99.,
            smiled: -99.,
            jitter: [0.; 2],
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Sp {
    x: f64,
    v: f64,
}

/// `Idle`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Idle {
    pub blink_rate: f64,
    pub blink_hold: f64,
    pub busy: bool,
    pub hold: bool,
    pub face_free: bool,
    /// Small moves, wander and gaze-follow amounts.
    pub moves: f64,
    pub wander: f64,
    pub look: f64,
    /// true: the eyes lead and the head follows a little; false: the head turns.
    pub attend: bool,
    pub smile: f64,
    pub pointer: Pointer,
    /// The direction when not attending.
    pub turn: Vec2,
    own: Params,
    next_blink: f64,
    blink_t: f64,
    blink_at: f64,
    next_saccade: f64,
    gaze: Vec2,
    smiling: bool,
    doubled: bool,
    att: Attend,
    mv: i32,
    last: i32,
    move_t: f64,
    move_side: f64,
    move_fade: f64,
    next_move: f64,
    s: [Sp; 5],
    aim: [f64; 5],
    aimed: bool,
    breath_phase: f64,
    breath_period: f64,
    seed: f64,
    resuming: bool,
    from: Params,
    resume_t: f64,
}
impl Idle {
    pub fn new(random: &mut Random) -> Self {
        Self {
            blink_rate: 1.,
            blink_hold: 0.,
            busy: false,
            hold: false,
            face_free: true,
            moves: 1.,
            wander: 1.,
            look: 1.,
            attend: true,
            smile: 0.4,
            pointer: Pointer::default(),
            turn: [0.; 2],
            own: Params::default(),
            next_blink: 2.,
            blink_t: -1.,
            blink_at: -99.,
            next_saccade: 1.,
            gaze: [0.; 2],
            smiling: false,
            doubled: false,
            att: Attend::default(),
            mv: -1,
            last: -1,
            move_t: 0.,
            move_side: 1.,
            move_fade: 1.,
            next_move: 6.,
            s: [Sp::default(); 5],
            aim: [0.; 5],
            aimed: false,
            breath_phase: 0.,
            breath_period: 3.8,
            seed: random.next() * 100.,
            resuming: false,
            from: Params::default(),
            resume_t: 0.,
        }
    }
    pub fn blink(&mut self, t: f64) {
        self.next_blink = self.next_blink.min(t);
    }
    pub fn rescale_blink(&mut self, now: f64, before: f64, after: f64) {
        if self.blink_t < 0. && self.next_blink > now {
            self.next_blink = now + (self.next_blink - now) * before.max(0.2) / after.max(0.2);
        }
    }
    /// Writes the values idle owns (head, body, eyes, brows, breath); the
    /// caller's values add their difference from the defaults; smile takes
    /// the larger.
    pub fn apply(&mut self, p: &mut Params, t: f64, dt: f64, random: &mut Random) {
        let base = *p;
        let rest = Params::default();
        let mut own = self.own;
        self.live(&mut own, t, dt, random);
        self.own = own;
        let x = if self.resuming { clamp01((t - self.resume_t) / 0.4) } else { 1. };
        let w = x * x * (3. - 2. * x);
        if w >= 1. {
            self.resuming = false;
        }
        for k in IDLE_KEY {
            let o = get(&own, k);
            let v = if self.resuming { get(&self.from, k) + (o - get(&self.from, k)) * w } else { o };
            *k(p) = v + (get(&base, k) - get(&rest, k));
        }
        p.smile = p.smile.max(own.smile);
    }
    /// Resumes smoothly from the pose `f` after idle was stopped.
    pub fn resume(&mut self, f: &Params, t: f64) {
        for k in 0..5 {
            self.s[k] = Sp { x: get(f, SPRING_KEY[k]), v: 0. };
        }
        self.aimed = false;
        let b = clamp01(f.breath);
        let (mut lo, mut hi) = (0f64, 1f64);
        for _ in 0..24 {
            let m = (lo + hi) / 2.;
            if ss(0., 1., m) < b {
                lo = m;
            } else {
                hi = m;
            }
        }
        self.breath_phase = 0.4 * lo;
        self.own.eye_ball_x = f.eye_ball_x;
        self.own.eye_ball_y = f.eye_ball_y;
        self.own.brow_l_y = f.brow_l_y;
        self.own.brow_r_y = f.brow_r_y;
        self.from = *f;
        self.resume_t = t;
        self.resuming = true;
    }
    fn breathe(&mut self, dt: f64, random: &mut Random) -> f64 {
        self.breath_phase += dt / self.breath_period;
        if self.breath_phase >= 1. {
            self.breath_phase -= 1.;
            self.breath_period = 3.2 + random.next() * 1.4;
        }
        let x = self.breath_phase;
        if x < 0.4 {
            ss(0., 0.4, x)
        } else if x < 0.88 {
            1. - ss(0.4, 0.88, x)
        } else {
            0.
        }
    }
    fn live(&mut self, p: &mut Params, t: f64, dt: f64, random: &mut Random) {
        let dt = if dt > 0. { dt.min(0.1) } else { 0. };
        if self.attend {
            self.step_attend(t, dt, random);
        }
        let m = idle_moves();
        // Small moves start now and then and fade in 0.4 s once talking or a target begins.
        let quiet = self.busy || self.hold || (self.attend && self.att.engaged);
        if self.mv >= 0 {
            self.move_t += dt;
            if quiet {
                self.move_fade = (self.move_fade - dt / 0.4).max(0.);
            }
            if self.move_t >= m[self.mv as usize].dur || self.move_fade <= 0. {
                self.mv = -1;
            }
        } else if quiet {
            self.next_move = self.next_move.max(t + 3.);
        } else if self.moves > 0. && t > self.next_move {
            let ids: Vec<i32> = (0..m.len() as i32).filter(|&i| i != self.last).collect();
            self.mv = ids[(random.next() * ids.len() as f64).floor() as usize];
            self.last = self.mv;
            self.move_t = 0.;
            self.move_side = if random.next() < 0.5 { -1. } else { 1. };
            self.move_fade = 1.;
            self.next_move = t + m[self.mv as usize].dur + 10. + random.next() * 10.;
        }
        let cur = (self.mv >= 0).then(|| &m[self.mv as usize]);
        let w = cur.map_or(0., |c| self.move_fade * ss(0., 0.15, self.move_t) * (1. - ss(c.dur - 0.25, c.dur, self.move_t)));
        let (move_t, move_side, moves) = (self.move_t, self.move_side, self.moves);
        let mv = |c: Channel, rest: f64| match cur.and_then(|m| track_of(m, c)) {
            None => rest,
            Some(tr) => rest + (sample_track(tr, move_t) * if mirrored(c) { move_side } else { 1. } - rest) * w * moves,
        };

        // Blinks close fast and open a little slower; about one in six doubles.
        let mut open = 1.;
        if self.blink_t < 0. && t > self.next_blink {
            self.blink_t = 0.;
            self.blink_at = t;
        }
        if self.blink_t >= 0. {
            self.blink_t += dt;
            open = blink_open(self.blink_t, self.blink_hold);
            if blink_over(self.blink_t, self.blink_hold) {
                self.blink_t = -1.;
                if !self.doubled && random.next() < 0.18 {
                    self.doubled = true;
                    self.next_blink = t + 0.08;
                } else {
                    self.doubled = false;
                    self.next_blink = t + (1.8 + random.next() * 3.8) / self.blink_rate.max(0.2);
                }
            }
        }
        let eye = clamp01(mv(Channel::Eye, 1.)) * open;
        p.eye_l_open = if self.attend { eye * (1. - 0.16 * self.att.soft) } else { eye };
        p.eye_r_open = p.eye_l_open;

        let (gx, gy);
        let mut target = [0f64; 5];
        let (look, wander, seed) = (self.look, self.wander, self.seed);
        if self.attend {
            // The eyes turn first; the head follows on springs.
            if t > self.next_saccade {
                let jx = (random.next() - 0.5) * 0.2;
                self.att.jitter = [jx, (random.next() - 0.5) * 0.16];
                self.next_saccade = t + 0.6 + random.next() * 1.6;
            }
            let a = &mut self.att;
            self.gaze = [a.x + a.jitter[0], 0.8 * a.y + a.jitter[1]];
            let ex = self.gaze[0] + mv(Channel::EyeBallX, 0.);
            let ey = self.gaze[1] + mv(Channel::EyeBallY, 0.);
            let e = (ex / EYE_X_CAP).hypot(ey / EYE_Y_CAP);
            let k = if e > 0.7 { knee(e, 0.7, 1.) / e } else { 1. };
            gx = ex * k;
            gy = ey * k;
            // Large gaze moves come with a blink.
            if (gx - a.slow[0]).hypot(gy - a.slow[1]) > 0.5 {
                if self.blink_t < 0. && t - self.blink_at > 1.2 {
                    self.next_blink = self.next_blink.min(t);
                }
                a.slow = [gx, gy];
            }
            a.slow[0] += (gx - a.slow[0]) * (dt / 0.35).min(1.);
            a.slow[1] += (gy - a.slow[1]) * (dt / 0.35).min(1.);
            let nod = if moves > 0. { 3. * env(t - a.notice, 0.12, 0.15, 0.5) - 2.5 * env(t - a.back, 0.15, 0.1, 0.45) } else { 0. };
            let g = self.gaze;
            target[0] = knee(a.x * 9. * look + fbm(t * 0.17, seed) * 4. * wander + g[0] * 2. + mv(Channel::AngleX, 0.), 10., 13.);
            target[1] = knee(a.y * 5. * look + fbm(t * 0.13, seed + 1.) * 3. * wander + g[1] * 2. + nod + mv(Channel::AngleY, 0.), 6., 10.);
            target[2] = knee(a.x * 2. * look + a.side * 3. * a.soft + fbm(t * 0.11, seed + 2.) * 5. * wander + mv(Channel::AngleZ, 0.), 8., 12.);
            target[3] = a.x * 1.5 * look + fbm(t * 0.09, seed + 3.) * 3. * wander + mv(Channel::BodyX, 0.);
            target[4] = fbm(t * 0.08, seed + 4.) * 2.5 * wander + mv(Channel::BodyZ, 0.);
        } else {
            let turn = self.turn;
            if t > self.next_saccade {
                let jx = (random.next() - 0.5) * 0.25;
                self.gaze = [turn[0] + jx, turn[1] * 0.8 + (random.next() - 0.5) * 0.2];
                self.next_saccade = t + 0.6 + random.next() * 1.6;
            }
            let g = self.gaze;
            gx = clampd(g[0] * 1.2 + mv(Channel::EyeBallX, 0.), -1., 1.);
            gy = clampd(g[1] + mv(Channel::EyeBallY, 0.), -1., 1.);
            target[0] = turn[0] * 20. * look + fbm(t * 0.17, seed) * 7. * wander + g[0] * 5. + mv(Channel::AngleX, 0.);
            target[1] = turn[1] * 13. * look + fbm(t * 0.13, seed + 1.) * 4. * wander + g[1] * 3. + mv(Channel::AngleY, 0.);
            target[2] = -turn[0] * 4. * look + fbm(t * 0.11, seed + 2.) * 6. * wander + mv(Channel::AngleZ, 0.);
            target[3] = turn[0] * 4. * look + fbm(t * 0.09, seed + 3.) * 3. * wander + mv(Channel::BodyX, 0.);
            target[4] = fbm(t * 0.08, seed + 4.) * 2.5 * wander + mv(Channel::BodyZ, 0.);
        }
        p.eye_ball_x += (gx - p.eye_ball_x) * (dt * 18.).min(1.);
        p.eye_ball_y += (gy - p.eye_ball_y) * (dt * 18.).min(1.);

        let n = 1.max((dt / (1. / 120.)).ceil() as i32);
        if !self.aimed {
            self.aim = target;
            self.aimed = true;
        }
        for k in 0..5 {
            let kk = SPRING[k][0];
            let c = 2. * kk.sqrt() * SPRING[k][1];
            let h = dt / f64::from(n);
            for _ in 0..n {
                self.aim[k] += (target[k] - self.aim[k]) * (h / 0.12).min(1.);
                self.s[k].v += (kk * (self.aim[k] - self.s[k].x) - c * self.s[k].v) * h;
                self.s[k].x += self.s[k].v * h;
            }
            *SPRING_KEY[k](p) = self.s[k].x;
        }
        let br = self.breathe(dt, random);
        p.breath = clamp01(mv(Channel::Breath, br));
        let bt = (if self.attend {
            self.attend_brow(t)
        } else if self.turn[1] > 0.4 {
            0.5
        } else {
            0.
        }) - (1. - open) * 0.15
            + mv(Channel::Brow, 0.);
        p.brow_l_y += (bt - p.brow_l_y) * (dt * 10.).min(1.);
        p.brow_r_y = p.brow_l_y;
        if self.attend {
            p.smile = if self.face_free && t >= self.att.smile && t < self.att.smile + 1.6 { 1. } else { 0. };
            self.smiling = p.smile > 0.;
        } else if self.smiling {
            p.smile = 0.;
            self.smiling = false;
        }
    }
    fn step_attend(&mut self, t: f64, dt: f64, random: &mut Random) {
        let q = self.pointer;
        let a = &mut self.att;
        if q.on && !a.on {
            a.notice = t;
            a.moved = t;
            a.px = q.x;
            a.py = q.y;
            a.side = if random.next() < 0.5 { -1. } else { 1. };
        }
        if q.on {
            let step = (q.x - a.px).hypot(q.y - a.py);
            a.speed += (step / dt.max(1e-3) - a.speed) * (dt / 0.15).min(1.);
            if step > 0.003 {
                a.moved = t;
            }
            a.px = q.x;
            a.py = q.y;
        } else {
            a.speed *= (1. - dt / 0.15).max(0.);
        }
        a.on = q.on;
        let on_face = q.on && q.d < 1.;
        let engaged = q.on && (on_face || q.keep || t - a.moved < ATTEND_HOLD);
        if engaged != a.engaged {
            // When the target goes away, turn back to the front.
            if !engaged && t - a.since > 0.8 {
                a.back = t;
                self.next_move = self.next_move.max(t + 6.);
            }
            a.since = t;
            a.engaged = engaged;
        }
        if on_face && t - a.moved > 1.2 && self.smile > 0. && self.face_free && !self.busy && !self.hold && t - a.smiled > 25. && t > a.smile + 1.6 {
            if a.smiled < 0. || random.next() < self.smile {
                a.smile = t;
            }
            a.smiled = t;
        }
        let sm = t >= a.smile && t < a.smile + 1.6;
        let soft = if sm { 0. } else { (if on_face && t - a.moved > 0.5 { 1f64 } else { 0. }).max(env(t - a.back, 0.2, 0.6, 0.6)) };
        a.soft += (soft - a.soft) * (dt / 0.25).min(1.);
        a.x = if engaged { q.x } else { 0. };
        a.y = if engaged { q.y } else { 0. };
    }
    fn attend_brow(&self, t: f64) -> f64 {
        let a = &self.att;
        let near = if self.pointer.on && t - a.moved < 0.3 { 1. - ss(1., 2.2, self.pointer.d) } else { 0. };
        (0.4 * ss(0.35, 0.9, a.y)
            + 0.3 * ss(1.5, 5., a.speed)
            + 0.15 * near
            + 0.45 * env(t - a.notice, 0.08, 0.25, 0.35)
            + 0.2 * env(t - a.back, 0.15, 0.3, 0.5)
            + 0.12 * a.soft)
            .min(0.7)
    }
}

// ---------------------------------------------------------------- actions
const CURVES: [&str; 5] = ["nod", "shake", "tilt", "hop", "shy"];
const CURVE_DUR: [f64; 5] = [0.95, 1.05, 1.8, 0.65, 2.4];
struct Move {
    o: Params,
    y: f64,
    eye: f64,
    eye_l: f64,
    eye_r: f64,
    s: f64,
    mouth_open: f64,
    vowel: f64,
}
impl Move {
    fn new() -> Self {
        Self { o: zeros(), y: 0., eye: 0., eye_l: 0., eye_r: 0., s: 0., mouth_open: 0., vowel: 0. }
    }
}
fn curve(id: usize, t: f64, grounded: bool) -> Move {
    let d = CURVE_DUR[id];
    let e = ss(0., 0.18, t) * (1. - ss(d - 0.22, d, t));
    let mut m = Move::new();
    let o = &mut m.o;
    match id {
        0 => {
            o.angle_y = -(if t < 0.45 { 11. * (PI * t / 0.45).sin() } else { 6. * (PI * (t - 0.45).min(0.45) / 0.45).sin() }) * e;
        }
        1 => {
            o.angle_x = 13. * (2. * PI * t / 0.5).sin() * e;
            o.body_x = o.angle_x * 0.15;
        }
        2 => {
            o.angle_z = 11. * e;
            o.angle_x = 3. * e;
            o.angle_y = 2. * e;
        }
        3 => {
            m.y = if t < 0.2 {
                -0.025 * (PI * t / 0.2).sin()
            } else if t < 0.6 {
                0.04 * (PI * (t - 0.2) / 0.4).sin()
            } else if grounded {
                -0.012 * (PI * (t - 0.6).min(0.05) / 0.05).sin()
            } else {
                0.
            };
            m.o.angle_y = if t > 0.2 && t < 0.6 { 5. * (PI * (t - 0.2) / 0.4).sin() * e } else { 0. };
        }
        _ => {
            o.angle_y = -12. * e;
            o.angle_x = 9. * e;
            o.angle_z = -4. * e;
            o.eye_ball_x = 0.7 * e;
            o.eye_ball_y = -0.5 * e;
        }
    }
    m
}
fn keyed(k: &KeyedMove, t: f64, side: f64, grounded: bool) -> Move {
    let mut m = Move::new();
    let c1 = |v: f64| clampd(v, -1., 1.);
    for (ch, tr) in k.tracks {
        let v = sample_track(tr, t) * if mirrored(*ch) { side } else { 1. };
        let o = &mut m.o;
        match ch {
            Channel::Y => m.y = if grounded { v.min(0.) } else { v },
            Channel::S => m.s = v,
            Channel::Brow => {
                o.brow_l_y = c1(v);
                o.brow_r_y = c1(v);
            }
            Channel::BrowL => *(if side < 0. { &mut o.brow_r_y } else { &mut o.brow_l_y }) = c1(v),
            Channel::BrowR => *(if side < 0. { &mut o.brow_l_y } else { &mut o.brow_r_y }) = c1(v),
            Channel::Eye => m.eye = c1(v),
            Channel::EyeL => *(if side < 0. { &mut m.eye_r } else { &mut m.eye_l }) = c1(v),
            Channel::EyeR => *(if side < 0. { &mut m.eye_l } else { &mut m.eye_r }) = c1(v),
            Channel::MouthOpen => m.mouth_open = clamp01(v),
            Channel::Vowel => m.vowel = c1(v),
            Channel::AngleX => o.angle_x = v,
            Channel::AngleY => o.angle_y = v,
            Channel::AngleZ => o.angle_z = v,
            Channel::BodyX => o.body_x = v,
            Channel::BodyZ => o.body_z = v,
            Channel::EyeBallX => o.eye_ball_x = v,
            Channel::EyeBallY => o.eye_ball_y = v,
            Channel::Breath => o.breath = v,
        }
    }
    m
}

/// id 0..4 are the curves, 5.. the keyed actions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Playing {
    id: usize,
    t: f64,
    out: f64,
    strength: f64,
    side: f64,
}
fn dur_of(id: usize) -> f64 {
    if id < 5 { CURVE_DUR[id] } else { keyed_actions()[id - 5].dur }
}

/// `Actions`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Actions {
    /// Toggled by the `away` action (dozing).
    pub away: bool,
    pub speaking: bool,
    pub grounded: bool,
    /// The doze depth, and how strongly face-driven moves hold back the expression pictures.
    pub away_w: f64,
    pub face_w: f64,
    pub y: f64,
    pub s: f64,
    pub gaze: Vec2,
    playing: Vec<Playing>,
    quiet: f64,
    off: Params,
}
impl Default for Actions {
    fn default() -> Self {
        Self { away: false, speaking: false, grounded: false, away_w: 0., face_w: 0., y: 0., s: 1., gaze: [0.; 2], playing: Vec::new(), quiet: 1., off: Params::default() }
    }
}
impl Actions {
    /// The curve names, the keyed action names and `away`.
    pub fn names() -> Vec<&'static str> {
        let mut n: Vec<&str> = CURVES.to_vec();
        n.extend(keyed_actions().iter().map(|k| k.id));
        n.push("away");
        n
    }
    /// False for an unknown name.
    pub fn play(&mut self, id: &str, strength: f64, random: &mut Random) -> bool {
        if id == "away" {
            self.away = !self.away;
            return true;
        }
        let mut k = None;
        for (i, c) in CURVES.iter().enumerate() {
            if id == *c {
                k = Some(i);
            }
        }
        for (i, a) in keyed_actions().iter().enumerate() {
            if id == a.id {
                k = Some(5 + i);
            }
        }
        let Some(k) = k else { return false };
        // Again: the earlier one fades out.
        for p in &mut self.playing {
            if p.id == k && p.out < 0. {
                p.out = 0.;
            }
        }
        let strength = if strength.is_finite() { clamp01(strength) } else { 1. };
        let side = if k >= 5 && random.next() < 0.5 { -1. } else { 1. };
        self.playing.push(Playing { id: k, t: 0., out: -1., strength, side });
        true
    }
    pub fn busy(&self) -> bool {
        !self.playing.is_empty() || self.away_w > 0.
    }
    pub fn clear(&mut self) {
        self.playing.clear();
        self.away = false;
        self.away_w = 0.;
        self.face_w = 0.;
    }
    /// The values to add this frame (eye opening and the like as differences).
    pub fn update(&mut self, dt: f64) -> Params {
        let mut o = zeros();
        self.y = 0.;
        self.s = 1.;
        self.gaze = [0.; 2];
        self.quiet = if self.speaking { 0. } else { (self.quiet + dt / 0.3).min(1.) };
        if self.playing.is_empty() && !self.away && self.away_w == 0. && self.face_w == 0. {
            self.off = o;
            return o;
        }
        let mouth = ss(0.5, 1., self.quiet);
        let mut want_face = 0f64;
        let grounded = self.grounded;
        for p in &mut self.playing {
            p.t += dt;
            if p.out >= 0. {
                p.out += dt;
            }
            let k = (p.id >= 5).then(|| &keyed_actions()[p.id - 5]);
            let d = dur_of(p.id);
            let fade = if p.out < 0. { 1. } else { 1. - ss(0., 0.15, p.out) };
            let f = p.strength * fade;
            let m = match k {
                Some(k) => keyed(k, p.t.min(d), p.side, grounded),
                None => curve(p.id, p.t.min(d), grounded),
            };
            for i in &PARAM_INFOS {
                *(i.field)(&mut o) += (i.get)(&m.o) * f;
            }
            self.y += m.y * f;
            self.s += m.s * f;
            if let Some(k) = k {
                self.gaze[0] += m.o.eye_ball_x * f;
                self.gaze[1] += m.o.eye_ball_y * f;
                if k.uses_face {
                    want_face = want_face.max(ss(0., 0.05, p.t) * (1. - ss(d - 0.16, d, p.t)) * fade);
                }
            }
            let es = if k.is_some_and(|k| k.whole_eye) { fade } else { f };
            o.eye_l_open += (m.eye + m.eye_l) * es;
            o.eye_r_open += (m.eye + m.eye_r) * es;
            if mouth > 0. {
                o.mouth_open += m.mouth_open * f * mouth;
                o.vowel += m.vowel * f * mouth;
            }
        }
        self.playing.retain(|p| p.t < dur_of(p.id) && p.out < 0.15);
        self.away_w += ((if self.away { 1. } else { 0. }) - self.away_w) * (dt * if self.away { 2.2 } else { 4. }).min(1.);
        if self.away_w < 0.002 && !self.away {
            self.away_w = 0.;
        }
        self.face_w += (want_face - self.face_w) * (dt * if want_face > self.face_w { 24. } else { 10. }).min(1.);
        if self.face_w < 0.002 && want_face == 0. {
            self.face_w = 0.;
        }
        self.off = o;
        o
    }
    pub fn apply_away(&self, p: &mut Params, t: f64) {
        if self.away_w == 0. {
            return;
        }
        let w = self.away_w;
        let to = |v: &mut f64, g: f64| *v += (g - *v) * w;
        to(&mut p.eye_l_open, 0.);
        to(&mut p.eye_r_open, 0.);
        to(&mut p.angle_y, -11.);
        to(&mut p.angle_z, 5.);
        to(&mut p.angle_x, 0.);
        to(&mut p.mouth_open, 0.);
        to(&mut p.smile, 0.);
        to(&mut p.eye_ball_x, 0.);
        to(&mut p.eye_ball_y, 0.);
        to(&mut p.breath, 0.5 + 0.5 * (t * 1.15).sin());
    }
}

/// Adds a gaze offset within the eyes' elliptical range.
pub fn add_gaze(p: &mut Params, ax: f64, ay: f64) {
    if ax == 0. && ay == 0. {
        return;
    }
    let (cx, cy, bx, by) = (EYE_X_CAP, EYE_Y_CAP, p.eye_ball_x, p.eye_ball_y);
    let sq = |v: f64| v * v;
    let e2 = |s: f64| sq((bx + s * ax) / cx) + sq((by + s * ay) / cy);
    let l2 = e2(0.).max(1.);
    let mut s = 1.;
    if e2(1.) > l2 {
        let a = sq(ax / cx) + sq(ay / cy);
        let b = 2. * (bx * ax / (cx * cx) + by * ay / (cy * cy));
        let c = e2(0.) - l2;
        s = clamp01((-b + (b * b - 4. * a * c).max(0.).sqrt()) / (2. * a));
    }
    p.eye_ball_x = clampd(bx + s * ax, -1., 1.);
    p.eye_ball_y = clampd(by + s * ay, -1., 1.);
}

// ---------------------------------------------------------------- talking
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Spring {
    x: f64,
    v: f64,
}
impl Spring {
    fn step(&mut self, k: f64, c: f64, dt: f64) {
        self.v += (-k * self.x - c * self.v) * dt;
        self.x += self.v * dt;
    }
}

/// `TalkMotion`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TalkMotion {
    pub amount: f64,
    pub bounce: bool,
    pub grounded: bool,
    pub pause_blink: bool,
    pub act: f64,
    pub hop: f64,
    armed: bool,
    valley: f64,
    peak: f64,
    quiet: f64,
    since_nod: f64,
    since_brow: f64,
    brow_age: f64,
    t: f64,
    nod: Spring,
    lift: Spring,
    dir: Vec2,
    aim: Vec2,
    phase: [f64; 3],
}
impl TalkMotion {
    pub fn new(random: &mut Random) -> Self {
        let phase = [random.next() * 9., random.next() * 9., random.next() * 9.];
        Self {
            amount: 1.,
            bounce: false,
            grounded: false,
            pause_blink: false,
            act: 0.,
            hop: 0.,
            armed: true,
            valley: 0.,
            peak: 0.,
            quiet: 10.,
            since_nod: 10.,
            since_brow: 10.,
            brow_age: 10.,
            t: 0.,
            nod: Spring::default(),
            lift: Spring::default(),
            dir: [0.; 2],
            aim: [0.; 2],
            phase,
        }
    }
    pub fn update(&mut self, level: f64, dt: f64, p: &Params, random: &mut Random) -> Params {
        self.t += dt;
        self.quiet += dt;
        self.since_nod += dt;
        self.since_brow += dt;
        self.pause_blink = false;
        let was = self.act;
        if level > 0.2 {
            self.quiet = 0.;
        }
        let talking0 = self.quiet < 0.35;
        self.act += ((if talking0 { 1. } else { 0. }) - self.act) * (dt * if talking0 { 6. } else { 1.2 }).min(1.);
        if was > 0.6 && self.act <= 0.6 && self.quiet > 0.4 {
            self.pause_blink = true;
        }
        if !self.armed {
            self.peak = self.peak.max(level);
            if level < self.peak - 0.15 {
                self.armed = true;
                self.valley = level;
            }
        } else {
            self.valley = self.valley.min(level);
            if level - self.valley > 0.25 && level > 0.35 {
                // A syllable starts.
                self.armed = false;
                self.peak = level;
                let phrase = self.act < 0.3;
                if phrase {
                    let x = (random.next() * 2. - 1.) * 5.;
                    self.aim = [x, (random.next() - 0.3) * 2.5];
                }
                if self.since_nod > 0.35 && (phrase || random.next() < 0.35) {
                    self.nod.v -= (if phrase { 70. } else { 35. + random.next() * 30. }) * self.amount;
                    self.since_nod = 0.;
                }
                if self.since_brow > 1.2 && random.next() < if phrase { 0.5 } else { 0.18 } {
                    self.brow_age = 0.;
                    self.since_brow = 0.;
                }
                if self.bounce {
                    self.lift.v += (0.3 + random.next() * 0.12) * self.amount;
                }
            }
        }
        let n = 1.max((dt / (1. / 120.)).ceil() as i32);
        for _ in 0..n {
            self.nod.step(150., 15., dt / f64::from(n));
            self.lift.step(230., 19., dt / f64::from(n));
        }
        self.brow_age += dt;
        let a = self.act * self.amount;
        let talking = self.quiet < 0.35;
        let back = (dt * if talking { 3. } else { 0.45 }).min(1.);
        for i in 0..2 {
            self.dir[i] += ((if talking { self.aim[i] } else { 0. }) - self.dir[i]) * back;
        }
        let mut o = zeros();
        let (t, ph) = (self.t, self.phase);
        o.angle_x = self.dir[0] * self.amount + ((t * 0.9 + ph[0]).sin() * 0.6 + (t * 1.7 + ph[1]).sin() * 0.4) * 3.5 * a;
        o.angle_y = self.nod.x + self.dir[1] * self.amount;
        o.angle_z = ((t * 0.7 + ph[2]).sin() * 0.6 + (t * 1.3 + ph[0]).sin() * 0.4) * 2.5 * a;
        o.body_x = o.angle_x * 0.15;
        o.brow_l_y = ss(0., 0.12, self.brow_age) * (1. - ss(0.3, 0.65, self.brow_age)) * 0.55 * self.amount;
        o.brow_r_y = o.brow_l_y;
        o.eye_ball_x = -p.eye_ball_x * 0.7 * self.act;
        o.eye_ball_y = -p.eye_ball_y * 0.7 * self.act;
        let cap = 0.02 * self.amount;
        let up = cap.min(self.lift.x.max(0.));
        self.hop = if self.bounce {
            if self.grounded { -up } else { up - cap }
        } else {
            0.
        };
        o
    }
    pub fn reset(&mut self) {
        self.act = 0.;
        self.hop = 0.;
        self.armed = true;
        self.valley = 0.;
        self.peak = 0.;
        self.quiet = 10.;
        self.brow_age = 10.;
        self.nod = Spring::default();
        self.lift = Spring::default();
        self.dir = [0.; 2];
        self.aim = [0.; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracks_are_hermite_and_flat_at_the_ends() {
        let k: &[Vec2] = &[[0., 0.], [1., 1.], [2., 0.]];
        assert_eq!(sample_track(k, -1.), 0.);
        assert_eq!(sample_track(k, 3.), 0.);
        assert!((sample_track(k, 1.) - 1.).abs() < 1e-12);
        assert!((sample_track(k, 0.5) - 0.5).abs() < 1e-12);
        assert_eq!(idle_moves().len(), 5);
        assert_eq!(keyed_actions().len(), 26);
        assert_eq!(Actions::names().len(), 32);
    }
    #[test]
    fn a_nod_moves_the_head_down_and_ends() {
        let mut r = Random::new(1);
        let mut a = Actions::default();
        assert!(a.play("nod", 1., &mut r));
        assert!(!a.play("nope", 1., &mut r));
        let mut lowest = 0f64;
        for _ in 0..120 {
            lowest = lowest.min(a.update(1. / 60.).angle_y);
        }
        assert!(lowest < -5.);
        assert!(!a.busy());
    }
}
