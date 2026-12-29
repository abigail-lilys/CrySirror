// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! One character's frame: caller values → idle → lip motion → actions →
//! expressions → puppet. Adaptation of krkrlivliv 167b98e4
//! `src/core/Character.{h,cpp}` (LivLiv Player `base.ts`, `follow.ts`,
//! `voice.ts`; Apache-2.0, see the module notice).
use super::model::{Keyforms, ModelDef};
use super::motion::{Actions, Idle, TalkMotion, add_gaze};
use super::params::{BLINK_HOLD, PARAM_INFOS, Params, TUNING_INFOS, patch_alpha};
use super::puppet::{Fit, LayerImages, Puppet};
use super::{INF, Random, Vec2, clamp01, clampd};
use anyhow::Result;
use std::sync::Arc;

fn factor(v: f64) -> f64 {
    if v.is_finite() { v.max(0.) } else { 1. }
}
fn in_range(p: &mut Params) {
    let def = Params::default();
    for i in &PARAM_INFOS {
        let v = (i.get)(p);
        *(i.field)(p) = if v == v { clampd(v, i.lo, i.hi) } else { (i.get)(&def) };
    }
}
fn add(p: &mut Params, o: &Params) {
    for i in &PARAM_INFOS {
        let v = (i.get)(o);
        if v != 0. {
            let f = (i.field)(p);
            *f = clampd(*f + v, i.lo, i.hi);
        }
    }
}
fn finite(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
}

/// `Character`.
#[derive(Clone)]
pub struct Character {
    pub puppet: Puppet,
    /// The caller's values; while idle runs, their difference from the
    /// defaults adds to the idle motion.
    pub params: Params,
    pub idle: bool,
    /// Body motion amount (0..1).
    pub body_motion: f64,
    /// Head motion while talking (0: mouth only).
    pub talk_motion: f64,
    pub talk_bounce: bool,
    /// Picture offset (fraction of the screen, y up) and scale.
    pub move_xy: Vec2,
    pub move_scale: f64,
    random: Random,
    idler: Idle,
    actions: Actions,
    talk: TalkMotion,
    clock: f64,
    was_mouth: f64,
    mouth_level: f64,
    mouth_vowel: f64,
    idle_gap: bool,
    held: bool,
    expr_id: String,
    expr_prev: String,
    expr_going: String,
    expr_weight: f64,
    expr_delay: f64,
    expr_hold: f64,
    expr_rate: f64,
}

impl Character {
    pub fn new(seed: u32) -> Self {
        let mut random = Random::new(seed);
        let mut idler = Idle::new(&mut random);
        let actions = Actions::default();
        let talk = TalkMotion::new(&mut random);
        idler.blink_hold = BLINK_HOLD;
        let mut puppet = Puppet::default();
        puppet.parts_seed = Some(seed ^ 0x9e37_79b9);
        Self {
            puppet,
            params: Params::default(),
            idle: true,
            body_motion: 1.,
            talk_motion: 1.,
            talk_bounce: false,
            move_xy: [0.; 2],
            move_scale: 1.,
            random,
            idler,
            actions,
            talk,
            clock: 0.,
            was_mouth: 0.,
            mouth_level: 0.,
            mouth_vowel: 0.,
            idle_gap: false,
            held: false,
            expr_id: String::new(),
            expr_prev: String::new(),
            expr_going: String::new(),
            expr_weight: 0.,
            expr_delay: 0.,
            expr_hold: 0.,
            expr_rate: 8.,
        }
    }
    pub fn load(&mut self, model: ModelDef, images: &[LayerImages], keyforms: Option<Arc<Keyforms>>) -> Result<()> {
        self.puppet.expr.clear();
        self.expr_id.clear();
        self.expr_prev.clear();
        self.expr_going.clear();
        self.expr_weight = 0.;
        self.expr_delay = 0.;
        self.expr_hold = 0.;
        self.expr_rate = 8.;
        self.puppet.tuning = model.tuning;
        self.puppet.load(model, images, keyforms)
    }
    pub fn time(&self) -> f64 {
        self.clock
    }
    pub fn set_mouth(&mut self, level: f64, vowel: f64) {
        self.mouth_level = level;
        self.mouth_vowel = vowel;
    }
    pub fn expression(&self) -> &str {
        &self.expr_id
    }
    pub fn act(&mut self, id: &str, strength: f64) -> bool {
        self.actions.play(id, strength, &mut self.random)
    }
    pub fn action_names() -> Vec<&'static str> {
        Actions::names()
    }
    pub fn set_away(&mut self, on: bool) {
        self.actions.away = on;
    }
    pub fn away(&self) -> bool {
        self.actions.away
    }
    pub fn acting(&self) -> bool {
        self.actions.busy()
    }
    pub fn blink(&mut self) {
        self.idler.blink(self.clock - 1e-3);
    }
    pub fn set_attend(&mut self, on: bool) {
        self.idler.attend = on;
    }
    pub fn attend(&self) -> bool {
        self.idler.attend
    }
    /// Idle amounts: small moves, wander, gaze follow, smile chance.
    pub fn idle_mut(&mut self) -> &mut Idle {
        &mut self.idler
    }
    pub fn shown(&self) -> &Params {
        &self.puppet.params
    }

    pub fn set_tuning(&mut self, name: &str, v: f64) -> bool {
        for i in &TUNING_INFOS {
            if name == i.name || name == i.snake {
                let model = self.puppet.model().tuning;
                let f = (i.field)(&mut self.puppet.tuning);
                let was = *f;
                *f = if v.is_finite() {
                    v
                } else {
                    let mut m = model;
                    *(i.field)(&mut m)
                };
                let now = *f;
                if now == was {
                    return true;
                }
                if i.name == "blink" {
                    self.idler.rescale_blink(self.clock, factor(was), factor(now));
                }
                if matches!(i.name, "turn" | "nod" | "fringe") {
                    self.puppet.retune();
                }
                return true;
            }
        }
        false
    }
    pub fn tuning(&self, name: &str) -> Option<f64> {
        TUNING_INFOS.iter().find(|i| name == i.name || name == i.snake).map(|i| {
            let mut t = self.puppet.tuning;
            *(i.field)(&mut t)
        })
    }

    // ------------------------------------------------------------ gaze target
    fn look(&mut self, x: f64, y: f64, on: bool) {
        if self.idler.hold || self.puppet.touching() {
            return;
        }
        let f = self.puppet.fit_box(Fit::Frame);
        let (w, h) = ((f[2] - f[0]).max(1.), (f[3] - f[1]).max(1.));
        let a = &self.puppet.model().anchors;
        self.idler.pointer = super::motion::Pointer {
            x: clampd((x - a.cx) / w * 2., -1., 1.),
            y: clampd(-(y - a.cy) / h * 1.6, -1., 1.),
            d: ((x - a.cx) / a.rx).hypot((y - a.cy) / a.ry),
            on,
            keep: false,
        };
        if on {
            self.idler.turn = [clampd(((x - f[0]) / w - 0.5) * 2., -1., 1.), clampd(-((y - f[1]) / h - 0.3) * 1.6, -1., 1.)];
        }
    }
    /// Look at a model-space point.
    pub fn pointer(&mut self, x: f64, y: f64, on: bool) {
        if !self.held {
            self.look(x, y, on);
        }
    }
    /// Keep looking at ±1 from the frame centre (y up).
    pub fn look_at(&mut self, x: f64, y: f64) {
        let x = clampd(finite(x, 0.), -1., 1.);
        let y = clampd(finite(y, 0.), -1., 1.);
        let f = self.puppet.fit_box(Fit::Frame);
        self.look(f[0] + (x + 1.) / 2. * (f[2] - f[0]), f[1] + (1. - y) / 2. * (f[3] - f[1]), true);
        self.idler.pointer.keep = true;
        self.held = true;
        self.idler.turn = [x, y];
    }
    pub fn look_away(&mut self) {
        self.held = false;
        self.idler.pointer.on = false;
        self.idler.pointer.keep = false;
        self.idler.turn = [0., 0.];
    }

    // ------------------------------------------------------------ expressions
    /// `speed` is the switch speed (0: at once); `blink` inserts a blink.
    pub fn set_expression(&mut self, id: &str, weight: f64, speed: f64, want_blink: bool) -> bool {
        if !id.is_empty() && !self.puppet.model().expressions.iter().any(|e| e.id == id) {
            return false;
        }
        let w = clamp01(finite(weight, 1.));
        let e = &self.puppet.expr;
        let shown_of = |k: &str| e.get(k).copied().unwrap_or(0.);
        let was = if self.expr_id == "smile" { self.expr_weight > 0.02 } else { !self.expr_id.is_empty() && shown_of(&self.expr_id) > 0.02 };
        let instant = speed == 0.;
        let next = if w > 0. { id.to_string() } else { String::new() };
        self.expr_rate = if instant { INF } else { 8. * if speed.is_finite() && speed > 0. { clampd(speed, 0.25, 4.) } else { 1. } };
        // From one expression to another, keep the old picture until the new one shows.
        if !instant && was && self.expr_id != "smile" && !next.is_empty() && next != "smile" && next != self.expr_id && w > 0.02 {
            self.expr_hold = 0.12;
            self.expr_prev = self.expr_id.clone();
            self.expr_going.clear();
        } else {
            self.expr_hold = 0.;
            self.expr_prev.clear();
        }
        self.expr_delay = 0.;
        if want_blink && !instant && self.idle && !self.actions.away {
            if !was && !next.is_empty() && w > 0.02 {
                self.blink();
                self.expr_delay = 0.08;
            } else if was && (next.is_empty() || w <= 0.02) {
                self.blink();
            }
        }
        self.expr_weight = if next.is_empty() { 0. } else { w };
        self.expr_id = next;
        true
    }
    fn step_expressions(&mut self, dt: f64, delayed: bool, suppress: f64) {
        let active = if delayed || self.expr_id == "smile" { String::new() } else { self.expr_id.clone() };
        let active_w = if active.is_empty() { 0. } else { self.expr_weight };
        let e = &mut self.puppet.expr;
        if !active.is_empty() {
            e.entry(active.clone()).or_insert(0.);
        }
        if self.expr_hold > 0. {
            self.expr_hold = (self.expr_hold - dt).max(0.);
            let ready = active.is_empty() || e[&active] >= 0.72f64.min(active_w * 0.9);
            if ready || self.expr_hold == 0. || suppress > 0.05 {
                self.expr_going = std::mem::take(&mut self.expr_prev);
                self.expr_hold = 0.;
            }
        }
        let held = if self.expr_hold > 0. { self.expr_prev.clone() } else { String::new() };
        let coming = if held.is_empty() { String::new() } else { active.clone() };
        let rate = self.expr_rate;
        let mut going = self.expr_going.clone();
        e.retain(|k, v| {
            let target = *k == active;
            if !held.is_empty() && *k == held && !target {
                return true;
            }
            let goal = if target { active_w * (1. - suppress) } else { 0. };
            let r = if !coming.is_empty() && *k == coming {
                3.
            } else if *k == going && !target {
                2.
            } else {
                1.
            };
            let next = *v + (goal - *v) * if rate == INF { 1. } else { (dt * rate * r).min(1.) };
            if *k == going && (next < 0.3 || target) {
                going.clear();
            }
            if !target && next < 0.002 {
                return false;
            }
            *v = next;
            true
        });
        self.expr_going = going;
    }

    // ------------------------------------------------------------ one frame
    pub fn update(&mut self, dt: f64) {
        let dt = if dt.is_finite() { clampd(dt, 0., 0.1) } else { 0. };
        self.clock += dt;
        let mut p = self.params;
        in_range(&mut p);
        self.idler.blink_rate = factor(self.puppet.tuning.blink);
        self.idler.hold = self.puppet.touching();
        if self.idle {
            if self.idle_gap {
                self.idler.resume(&Params::default(), self.clock);
                self.idle_gap = false;
            }
            let showing = self.puppet.expr.values().any(|v| *v > 0.02);
            self.idler.busy = self.actions.busy() || self.was_mouth > 0.05;
            self.idler.face_free = self.expr_id.is_empty() && !showing && !self.puppet.reacting();
            self.idler.apply(&mut p, self.clock, dt, &mut self.random);
        } else {
            self.idle_gap = true;
        }

        // Lip motion: the mouth and the head, brows and gaze while talking.
        let level = clamp01(finite(self.mouth_level, 0.) * factor(self.puppet.tuning.mouth));
        let mut hop = 0.;
        p.mouth_open = p.mouth_open.max(level);
        if level > 0. || self.mouth_vowel != 0. {
            p.vowel = clampd(finite(self.mouth_vowel, 0.), -1., 1.);
        }
        if self.talk_motion > 0. {
            self.talk.amount = self.talk_motion.min(2.);
            self.talk.bounce = self.talk_bounce;
            self.talk.grounded = self.puppet.grounded();
            let off = self.talk.update(level, dt, &p, &mut self.random);
            add(&mut p, &off);
            if self.talk.pause_blink {
                self.blink();
            }
            hop = self.talk.hop;
        } else if self.talk.act != 0. || self.talk.hop != 0. {
            self.talk.reset();
        }
        self.was_mouth = p.mouth_open;

        self.actions.grounded = self.puppet.grounded();
        self.actions.speaking = self.was_mouth > 0.05;
        let mut moved = self.actions.update(dt);
        moved.eye_ball_x -= self.actions.gaze[0];
        moved.eye_ball_y -= self.actions.gaze[1];
        add(&mut p, &moved);
        add_gaze(&mut p, self.actions.gaze[0], self.actions.gaze[1]);
        let body = if self.body_motion.is_finite() { clamp01(self.body_motion) } else { 1. };
        p.body_x *= body;
        p.body_z *= body;

        self.expr_delay = (self.expr_delay - dt).max(0.);
        let delayed = self.expr_delay > 0.;
        let smile_target = (if delayed || self.expr_id != "smile" { 0. } else { self.expr_weight }) * (1. - self.actions.face_w);
        // Pull the smile back as far as an expression picture shows.
        let cover = self.puppet.expr.values().fold(0f64, |c, v| c.max(patch_alpha(*v)));
        p.smile *= 1. - cover;
        if smile_target > 0. {
            p.smile = p.smile.max(smile_target);
        }
        self.puppet.smile_chosen = smile_target > 0.02;
        self.puppet.away = self.actions.away_w;
        self.actions.apply_away(&mut p, self.clock);
        in_range(&mut p);
        let suppress = self.actions.away_w.max(self.actions.face_w);
        self.step_expressions(dt, delayed, suppress);

        self.puppet.params = p;
        let (a, mv) = (&self.actions, self.move_xy);
        let (ay, as_) = (a.y, a.s);
        self.puppet.set_move(finite(mv[0], 0.), finite(self.move_scale, 1.) * as_, hop, ay, finite(mv[1], 0.), as_);
        self.puppet.update(dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::livliv::{Image, ImagePtr};
    use crate::livliv::model::read_model;
    use crate::livliv::puppet::{DrawList, Stencil};

    const MODEL: &[u8] = br#"{
        "format":"livliv-model","version":4,"name":"t","canvas":[256,256],
        "anchors":{"head":{"cx":128,"cy":80,"rx":40,"ry":48},"face":[88,40,168,130],
            "neck_y":130,"top_y":20,"bottom_y":250,"hair_root_y":40,
            "eyes":[[100,70,120,84],[136,70,156,84]]},
        "rig":{"chains":[{"id":"tail","points":[[128,140],[128,180],[128,220]],"k":[60,30],
            "damp":3,"drive":0.02,"hang":0.5,"wind":0,"attach":"body"}]},
        "layers":[
            {"id":"back","texture":"textures/t.png","group":"hair_back","x":64,"y":30,"w":128,"h":200},
            {"id":"tail","texture":"textures/t.png","group":"body","bones":["tail"],"x":108,"y":140,"w":40,"h":90},
            {"id":"face","group":"head","texture":"textures/t.png","x":88,"y":40,"w":80,"h":90},
            {"id":"eyeL","group":"head","texture":"textures/t.png","mask":"textures/m.png","role":"eye_L","x":100,"y":70,"w":20,"h":14,"pivot":[110,77]},
            {"id":"irisL","group":"head","texture":"textures/t.png","role":"iris_L","clip":"eyeL","x":104,"y":71,"w":12,"h":12,"pivot":[110,77],"range":[4,3]}]
    }"#;

    fn solid(w: i32, h: i32) -> Option<ImagePtr> {
        Some(Arc::new(Image { w, h, rgba: Arc::new(vec![200; (w * h * 4) as usize]) }))
    }

    #[test]
    fn a_character_moves_talks_and_draws_its_eyes_through_the_stencil() {
        let model = read_model(MODEL, "en").unwrap();
        let images: Vec<LayerImages> = model
            .layers
            .iter()
            .map(|l| LayerImages { main: solid(l.w as i32, l.h as i32), mask: if l.mask.is_empty() { None } else { solid(l.w as i32, l.h as i32) }, ..Default::default() })
            .collect();
        let mut c = Character::new(7);
        c.load(model, &images, None).unwrap();
        c.params.angle_x = 20.;
        assert!(c.act("nod", 1.));
        assert!(!c.act("nope", 1.));
        for i in 0..240 {
            c.set_mouth(if i % 20 < 10 { 0.8 } else { 0. }, 0.);
            c.update(1. / 60.);
        }
        let s = c.shown();
        assert!(s.angle_x > 5., "{s:?}");
        let mut o = DrawList::default();
        c.puppet.draw(&mut o);
        assert!(o.positions.iter().all(|v| v.is_finite()));
        assert!(o.items.iter().any(|it| it.stencil == Stencil::Write && it.index_count > 0));
        assert!(o.items.iter().any(|it| it.stencil == Stencil::Test));
        let tail = c.puppet.meshes().into_iter().find(|m| m.def.id == "tail").unwrap();
        let moved = tail.rest.iter().zip(tail.out).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(moved > 0.5, "{moved}");
        assert!(c.puppet.anchor("eyes").is_some());
        assert!(c.puppet.layers_at(128., 60.).contains(&"face".to_string()));
        assert!(c.set_tuning("turn", 0.5) && c.tuning("turn") == Some(0.5));
        assert!(c.set_expression("", 1., 1., false));
    }
}
