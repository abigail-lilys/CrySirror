// SPDX-License-Identifier: MPL-2.0
//! Cubism 4 motions (`motion3.json`) and expressions (`exp3.json`) on the
//! framework's motion queue, following `CubismMotion`,
//! `CubismExpressionMotion`, `ACubismMotion`, `CubismMotionQueueManager`
//! and `CubismMotionManager` of the shipped Cubism Web Framework build.
//!
//! Behaviour kept from that build: curves are applied in target-type runs
//! (Model, then Parameter, then PartOpacity) and a run ends at the first
//! curve of another type; `PartOpacity` curves write the parameter with
//! that id; starting a motion fades out every queued one; fades use the
//! sine easing; a looping motion restarts (and fades in again) at its end.
use crate::framework::{FrameworkModel, easing_sine};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Model,
    Parameter,
    PartOpacity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SegmentKind {
    Linear,
    Bezier,
    Stepped,
    InverseStepped,
}

#[derive(Clone, Debug)]
struct Segment {
    kind: SegmentKind,
    base_point: usize,
}

#[derive(Clone, Debug)]
pub struct Curve {
    pub target: Target,
    pub id: String,
    pub fade_in: f64,
    pub fade_out: f64,
    segments: std::ops::Range<usize>,
}

#[derive(Clone, Debug)]
pub struct Motion3 {
    pub duration: f64,
    pub fps: f64,
    pub curves: Vec<Curve>,
    segments: Vec<Segment>,
    points: Vec<(f64, f64)>,
    pub events: Vec<(f64, String)>,
    pub is_loop: bool,
    pub is_loop_fade_in: bool,
    pub eye_blink_ids: Vec<String>,
    pub lip_sync_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionBlend {
    Add,
    Multiply,
    Overwrite,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub parameters: Vec<(String, ExpressionBlend, f64)>,
}

impl Expression {
    /// Apply expression parameters once, without starting or fading a track.
    pub fn apply(&self, model: &mut FrameworkModel, weight: f64) {
        for (id, blend, value) in &self.parameters {
            match blend {
                ExpressionBlend::Add => model.add_id(id, *value, weight),
                ExpressionBlend::Multiply => model.multiply_id(id, *value, weight),
                ExpressionBlend::Overwrite => model.set_id(id, *value, weight),
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum Kind {
    Curves(Motion3),
    Expression(Expression),
}

/// A motion or an expression with the `ACubismMotion` settings.
#[derive(Clone, Debug)]
pub struct Motion {
    pub kind: Kind,
    pub fade_in: f64,
    pub fade_out: f64,
    pub weight: f64,
    pub offset: f64,
}

fn number(v: Option<&Value>, what: &str) -> Result<f64> {
    v.and_then(Value::as_f64).with_context(|| format!("motion3 {what}"))
}

impl Motion {
    /// `CubismMotion.create` over motion3.json text.
    pub fn motion3(json: &[u8]) -> Result<Self> {
        let root: Value = serde_json::from_slice(strip_bom(json)).context("motion3.json")?;
        let meta = root.get("Meta").context("motion3 Meta")?;
        let duration = number(meta.get("Duration"), "Duration")?;
        let fps = meta.get("Fps").and_then(Value::as_f64).unwrap_or(30.);
        let fade = |key: &str| meta.get(key).and_then(Value::as_f64).map_or(1., |v| if v < 0. { 1. } else { v });
        let curve_count = meta.get("CurveCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        let list = root.get("Curves").and_then(Value::as_array).context("motion3 Curves")?;
        ensure!(curve_count <= list.len() && list.len() <= 1 << 16, "motion3 curve count");
        let mut curves = Vec::with_capacity(curve_count);
        let (mut segments, mut points) = (Vec::new(), Vec::new());
        for c in &list[..curve_count] {
            let target = match c.get("Target").and_then(Value::as_str) {
                Some("Model") => Target::Model,
                Some("Parameter") => Target::Parameter,
                Some("PartOpacity") => Target::PartOpacity,
                t => bail!("motion3 curve target {t:?}"),
            };
            let id = c.get("Id").and_then(Value::as_str).context("motion3 curve Id")?.to_owned();
            let s: Vec<f64> = c.get("Segments").and_then(Value::as_array).context("motion3 Segments")?.iter().map(|v| v.as_f64().unwrap_or(0.)).collect();
            ensure!(s.len() >= 2 && s.len() <= 1 << 22, "motion3 segments");
            let first = segments.len();
            let mut at = 0;
            while at < s.len() {
                let base = if at == 0 {
                    points.push((s[0], s[1]));
                    at = 2;
                    points.len() - 1
                } else {
                    points.len() - 1
                };
                if at >= s.len() {
                    break;
                }
                let need = |n: usize| -> Result<()> {
                    ensure!(at + n < s.len() + 1, "motion3 segment truncated");
                    Ok(())
                };
                let kind = match s[at] as i64 {
                    0 => SegmentKind::Linear,
                    1 => SegmentKind::Bezier,
                    2 => SegmentKind::Stepped,
                    3 => SegmentKind::InverseStepped,
                    k => bail!("motion3 segment type {k}"),
                };
                if kind == SegmentKind::Bezier {
                    need(7)?;
                    points.extend([(s[at + 1], s[at + 2]), (s[at + 3], s[at + 4]), (s[at + 5], s[at + 6])]);
                    at += 7;
                } else {
                    need(3)?;
                    points.push((s[at + 1], s[at + 2]));
                    at += 3;
                }
                segments.push(Segment { kind, base_point: base });
            }
            curves.push(Curve {
                target,
                id,
                fade_in: c.get("FadeInTime").and_then(Value::as_f64).unwrap_or(-1.),
                fade_out: c.get("FadeOutTime").and_then(Value::as_f64).unwrap_or(-1.),
                segments: first..segments.len(),
            });
        }
        let events = root
            .get("UserData")
            .and_then(Value::as_array)
            .map(|u| u.iter().map(|e| (e.get("Time").and_then(Value::as_f64).unwrap_or(0.), e.get("Value").and_then(Value::as_str).unwrap_or("").to_owned())).collect())
            .unwrap_or_default();
        Ok(Self {
            kind: Kind::Curves(Motion3 {
                duration,
                fps,
                curves,
                segments,
                points,
                events,
                is_loop: false,
                is_loop_fade_in: true,
                eye_blink_ids: Vec::new(),
                lip_sync_ids: Vec::new(),
            }),
            fade_in: fade("FadeInTime"),
            fade_out: fade("FadeOutTime"),
            weight: 1.,
            offset: 0.,
        })
    }

    /// `CubismExpressionMotion.create` over exp3.json text.
    pub fn expression(json: &[u8]) -> Result<Self> {
        let root: Value = serde_json::from_slice(strip_bom(json)).context("exp3.json")?;
        let time = |key: &str| root.get(key).and_then(Value::as_f64).unwrap_or(1.);
        let parameters = root
            .get("Parameters")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(|p| {
                        let blend = match p.get("Blend").and_then(Value::as_str) {
                            Some("Multiply") => ExpressionBlend::Multiply,
                            Some("Overwrite") => ExpressionBlend::Overwrite,
                            _ => ExpressionBlend::Add,
                        };
                        (p.get("Id").and_then(Value::as_str).unwrap_or("").to_owned(), blend, p.get("Value").and_then(Value::as_f64).unwrap_or(0.))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self { kind: Kind::Expression(Expression { parameters }), fade_in: time("FadeInTime"), fade_out: time("FadeOutTime"), weight: 1., offset: 0. })
    }

    /// `getDuration`: −1 for looping motions and expressions.
    pub fn duration(&self) -> f64 {
        match &self.kind {
            Kind::Curves(m) if !m.is_loop => m.duration,
            _ => -1.,
        }
    }
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)
}

impl Motion3 {
    fn evaluate(&self, curve: &Curve, time: f64) -> f64 {
        let mut position = 0;
        let mut target = None;
        for i in curve.segments.clone() {
            let s = &self.segments[i];
            position = s.base_point + if s.kind == SegmentKind::Bezier { 3 } else { 1 };
            if self.points[position].0 > time {
                target = Some(i);
                break;
            }
        }
        let Some(i) = target else { return self.points[position].1 };
        let s = &self.segments[i];
        let p = &self.points[s.base_point..];
        match s.kind {
            SegmentKind::Linear => {
                let mut t = (time - p[0].0) / (p[1].0 - p[0].0);
                if t < 0. {
                    t = 0.;
                }
                p[0].1 + (p[1].1 - p[0].1) * t
            }
            SegmentKind::Bezier => {
                let mut t = (time - p[0].0) / (p[3].0 - p[0].0);
                if t < 0. {
                    t = 0.;
                }
                let lerp = |a: (f64, f64), b: (f64, f64)| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let (p01, p12, p23) = (lerp(p[0], p[1]), lerp(p[1], p[2]), lerp(p[2], p[3]));
                let (p012, p123) = (lerp(p01, p12), lerp(p12, p23));
                lerp(p012, p123).1
            }
            SegmentKind::Stepped => p[0].1,
            SegmentKind::InverseStepped => p[1].1,
        }
    }
}

/// `CubismMotionQueueEntry`.
#[derive(Clone, Debug)]
pub struct Entry {
    pub motion: Arc<Motion>,
    started: bool,
    finished: bool,
    start: f64,
    fade_in_start: f64,
    end: f64,
    last_event_check: f64,
    pub fade_weight: f64,
}

impl Entry {
    fn new(motion: Arc<Motion>) -> Self {
        Self { motion, started: false, finished: false, start: -1., fade_in_start: 0., end: -1., last_event_check: 0., fade_weight: 0. }
    }
    fn start_fadeout(&mut self, seconds: f64, now: f64) {
        let end = now + seconds;
        if self.end < 0. || end < self.end {
            self.end = end;
        }
    }
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// `ACubismMotion.updateParameters`.
    fn update(&mut self, model: &mut FrameworkModel, now: f64, events: &mut Vec<String>, additive:bool) {
        if self.finished {
            return;
        }
        let motion = self.motion.clone();
        if !self.started {
            self.started = true;
            self.start = now - motion.offset;
            self.fade_in_start = now;
            let duration = motion.duration();
            if self.end < 0. {
                self.end = if duration <= 0. { -1. } else { self.start + duration };
            }
        }
        let fade_in = if motion.fade_in == 0. { 1. } else { easing_sine((now - self.fade_in_start) / motion.fade_in) };
        let fade_out = if motion.fade_out == 0. || self.end < 0. { 1. } else { easing_sine((self.end - now) / motion.fade_out) };
        let weight = motion.weight * fade_in * fade_out;
        self.fade_weight = weight;
        match &motion.kind {
            Kind::Curves(m) => self.update_curves(&motion, m, model, now, weight, additive),
            Kind::Expression(e) => e.apply(model, weight),
        }
        if self.end > 0. && self.end < now {
            self.finished = true;
        }
        if let Kind::Curves(m) = &motion.kind {
            let (before, at) = (self.last_event_check - self.start, now - self.start);
            events.extend(m.events.iter().filter(|e| e.0 > before && e.0 <= at).map(|e| e.1.clone()));
        }
        self.last_event_check = now;
    }

    /// `CubismMotion.doUpdateParameters`.
    fn update_curves(&mut self, motion: &Motion, m: &Motion3, model: &mut FrameworkModel, now: f64, fade_weight: f64, additive:bool) {
        let mut offset = now - self.start;
        if offset < 0. {
            offset = 0.;
        }
        let (mut lip, mut blink) = (f64::MAX, f64::MAX);
        let (mut lip_flags, mut blink_flags) = (0u64, 0u64);
        let tmp_fade_in = if motion.fade_in <= 0. { 1. } else { easing_sine((now - self.fade_in_start) / motion.fade_in) };
        let tmp_fade_out = if motion.fade_out <= 0. || self.end < 0. { 1. } else { easing_sine((self.end - now) / motion.fade_out) };
        let mut time = offset;
        if m.is_loop {
            while time > m.duration {
                time -= m.duration;
            }
        }
        let mut c = 0;
        while c < m.curves.len() && m.curves[c].target == Target::Model {
            let value = m.evaluate(&m.curves[c], time);
            match m.curves[c].id.as_str() {
                "EyeBlink" => blink = value,
                "LipSync" => lip = value,
                _ => {}
            }
            c += 1;
        }
        while c < m.curves.len() && m.curves[c].target == Target::Parameter {
            let curve = &m.curves[c];
            c += 1;
            let Some(index) = model.parameter_index(&curve.id) else { continue };
            let source = model.get(index);
            let mut value = m.evaluate(curve, time);
            if blink != f64::MAX {
                if let Some(i) = m.eye_blink_ids.iter().take(64).position(|id| *id == curve.id) {
                    value *= blink;
                    blink_flags |= 1 << i;
                }
            }
            if lip != f64::MAX {
                if let Some(i) = m.lip_sync_ids.iter().take(64).position(|id| *id == curve.id) {
                    value += lip;
                    lip_flags |= 1 << i;
                }
            }
            if additive { value += source; }
            let v = if curve.fade_in < 0. && curve.fade_out < 0. {
                source + (value - source) * fade_weight
            } else {
                let fin = if curve.fade_in < 0. {
                    tmp_fade_in
                } else if curve.fade_in == 0. {
                    1.
                } else {
                    easing_sine((now - self.fade_in_start) / curve.fade_in)
                };
                let fout = if curve.fade_out < 0. {
                    tmp_fade_out
                } else if curve.fade_out == 0. || self.end < 0. {
                    1.
                } else {
                    easing_sine((self.end - now) / curve.fade_out)
                };
                let w = motion.weight * fin * fout;
                source + (value - source) * w
            };
            model.set(index, v, 1.);
        }
        if blink != f64::MAX {
            for (i, id) in m.eye_blink_ids.iter().take(64).enumerate() {
                if blink_flags >> i & 1 == 0 {
                    let s = model.get_id(id);
                    model.set_id(id, s + (blink - s) * fade_weight, 1.);
                }
            }
        }
        if lip != f64::MAX {
            for (i, id) in m.lip_sync_ids.iter().take(64).enumerate() {
                if lip_flags >> i & 1 == 0 {
                    let s = model.get_id(id);
                    model.set_id(id, s + (lip - s) * fade_weight, 1.);
                }
            }
        }
        while c < m.curves.len() && m.curves[c].target == Target::PartOpacity {
            let curve = &m.curves[c];
            c += 1;
            let Some(index) = model.parameter_index(&curve.id) else { continue };
            let value = m.evaluate(curve, time);
            model.set(index, value, 1.);
        }
        if offset >= m.duration {
            if m.is_loop {
                self.start = now;
                if m.is_loop_fade_in {
                    self.fade_in_start = now;
                }
            } else {
                self.finished = true;
            }
        }
    }
}

/// `CubismMotionQueueManager` plus the priorities of `CubismMotionManager`.
#[derive(Clone, Debug, Default)]
pub struct MotionManager {
    pub entries: Vec<Entry>,
    pub time: f64,
    pub current_priority: i32,
    pub reserve_priority: i32,
    /// User data strings fired since the last `take_events`.
    pub events: Vec<String>,
}

impl MotionManager {
    /// `startMotion`: every queued entry fades out over its motion's fade-out.
    pub fn start(&mut self, motion: Arc<Motion>) {
        let now = self.time;
        for e in &mut self.entries {
            e.start_fadeout(e.motion.fade_out, now);
        }
        self.entries.push(Entry::new(motion));
    }
    pub fn start_priority(&mut self, motion: Arc<Motion>, priority: i32) {
        if priority == self.reserve_priority {
            self.reserve_priority = 0;
        }
        self.current_priority = priority;
        self.start(motion);
    }
    pub fn reserve(&mut self, priority: i32) -> bool {
        if priority <= self.reserve_priority || priority <= self.current_priority {
            return false;
        }
        self.reserve_priority = priority;
        true
    }
    pub fn stop_all(&mut self) {
        self.entries.clear();
    }
    /// `isFinished`: no entry is still playing.
    pub fn finished(&self) -> bool {
        self.entries.iter().all(|e| e.finished)
    }
    /// `updateMotion`: advance the clock and apply every entry in order.
    pub fn update(&mut self, model: &mut FrameworkModel, dt: f64) -> bool {
        self.update_layer(model,dt,false)
    }
    pub(crate) fn update_layer(&mut self, model:&mut FrameworkModel, dt:f64, additive:bool)->bool{
        self.time += dt;
        let now = self.time;
        let mut updated = false;
        let mut events = std::mem::take(&mut self.events);
        self.entries.retain_mut(|e| {
            e.update(model, now, &mut events, additive);
            updated = true;
            !e.finished
        });
        self.events = events;
        if self.finished() {
            self.current_priority = 0;
        }
        updated
    }
}
