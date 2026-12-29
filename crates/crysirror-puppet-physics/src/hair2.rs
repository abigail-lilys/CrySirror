// SPDX-License-Identifier: MPL-2.0
//! Cubism 2 hair physics after the 2.1 core's `PhysicsHair` (a two-point
//! pendulum) and the 2.1 sample framework's `L2DPhysics` (`physics_hair`),
//! timed from its creation. Arithmetic is in doubles; the minimum step is
//! the core's 0.033 s.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Parameter access of a Cubism 2 model (`ALive2DModel`).
pub trait Hair2Store {
    /// `getParamFloat` (a missing parameter is created at 0).
    fn read(&mut self, id: &str) -> f64;
    /// `setParamFloat(id, value, weight)`.
    fn blend(&mut self, id: &str, value: f64, weight: f64);
}

/// One mass point of a pendulum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub mass: f64,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub ax: f64,
    pub ay: f64,
    pub fx: f64,
    pub fy: f64,
    pub last_x: f64,
    pub last_y: f64,
    pub last_vx: f64,
    pub last_vy: f64,
}
impl Point {
    fn remember(&mut self) {
        (self.last_x, self.last_y, self.last_vx, self.last_vy) = (self.x, self.y, self.vx, self.vy);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    X,
    Y,
    Angle,
}

/// The running state of one `PhysicsHair`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HairState {
    pub p1: Point,
    pub p2: Point,
    pub length: f64,
    pub angle_g: f64,
    pub angle: f64,
    pub last_angle: f64,
    pub angle_v: f64,
    pub init_time: f64,
    pub last_time: f64,
}

/// `PhysicsHair`: a two-point pendulum.
#[derive(Clone, Debug)]
struct Hair {
    s: HairState,
    resist: f64,
    srcs: Vec<(Src, String, f64, f64)>,
    targets: Vec<(bool, String, f64, f64)>,
}
impl Hair {
    fn new(length: f64, resist: f64, mass: f64) -> Self {
        let mut h = Self {
            s: HairState { p1: Point { mass: 1., ..Default::default() }, p2: Point { mass: 1., ..Default::default() }, ..Default::default() },
            resist: 0.,
            srcs: Vec::new(),
            targets: Vec::new(),
        };
        // The constructor's setup(0.3, 0.5, 0.1), then the file's values.
        for (l, r, m) in [(0.3, 0.5, 0.1), (length, resist, mass)] {
            h.s.last_angle = h.direction();
            h.s.p2.remember();
            h.s.length = l;
            h.resist = r;
            h.s.p1.mass = m;
            h.s.p2.mass = m;
            h.s.p2.y = l;
            h.s.last_angle = h.direction();
            h.s.p2.remember();
        }
        h
    }
    fn direction(&self) -> f64 {
        let (p1, p2) = (&self.s.p1, &self.s.p2);
        -180. * (p1.x - p2.x).atan2(-(p1.y - p2.y)) / std::f64::consts::PI
    }
    fn update(&mut self, m: &mut impl Hair2Store, time: f64) {
        if self.s.init_time == 0. {
            self.s.init_time = time;
            self.s.last_time = time;
            let (p1, p2) = (&self.s.p1, &self.s.p2);
            self.s.length = ((p1.x - p2.x) * (p1.x - p2.x) + (p1.y - p2.y) * (p1.y - p2.y)).sqrt();
            return;
        }
        let dt = (time - self.s.last_time) / 1000.;
        if dt != 0. {
            for (src, id, scale, weight) in self.srcs.iter().rev() {
                let v = scale * m.read(id);
                match src {
                    Src::X => self.s.p1.x += (v - self.s.p1.x) * weight,
                    Src::Y => self.s.p1.y += (v - self.s.p1.y) * weight,
                    Src::Angle => self.s.angle_g += (v - self.s.angle_g) * weight,
                }
            }
            self.simulate(dt);
            self.s.angle = self.direction();
            self.s.angle_v = (self.s.angle - self.s.last_angle) / dt;
            self.s.last_angle = self.s.angle;
        }
        for (velocity, id, scale, weight) in self.targets.iter().rev() {
            let v = if *velocity { self.s.angle_v } else { self.s.angle };
            m.blend(id, scale * v, *weight);
        }
        self.s.last_time = time;
    }
    /// `_$oo`.
    fn simulate(&mut self, dt: f64) {
        let dt = if dt < 0.033 { 0.033 } else { dt };
        let inv = 1. / dt;
        let s = &mut self.s;
        let p1 = &mut s.p1;
        p1.vx = (p1.x - p1.last_x) * inv;
        p1.vy = (p1.y - p1.last_y) * inv;
        p1.ax = (p1.vx - p1.last_vx) * inv;
        p1.ay = (p1.vy - p1.last_vy) * inv;
        p1.fx = p1.ax * p1.mass;
        p1.fy = p1.ay * p1.mass;
        p1.remember();
        let a = -(s.p1.y - s.p2.y).atan2(s.p1.x - s.p2.x);
        let (cos, sin) = (a.cos(), a.sin());
        let g = 9.8 * s.p2.mass;
        let ga = s.angle_g * (std::f64::consts::PI / 180.);
        let f = g * (a - ga).cos();
        let (fl, fv) = (f * sin, f * cos);
        let ak = -s.p1.fx * sin * sin;
        let at = -s.p1.fy * sin * cos;
        let aj = -s.p2.vx * self.resist;
        let as_ = -s.p2.vy * self.resist;
        let p2 = &mut s.p2;
        p2.fx = fl + ak + aj;
        p2.fy = fv + at + as_;
        p2.ax = p2.fx / p2.mass;
        p2.ay = p2.fy / p2.mass;
        p2.vx += p2.ax * dt;
        p2.vy += p2.ay * dt;
        p2.x += p2.vx * dt;
        p2.y += p2.vy * dt;
        let d = ((s.p1.x - s.p2.x) * (s.p1.x - s.p2.x) + (s.p1.y - s.p2.y) * (s.p1.y - s.p2.y)).sqrt();
        let p2 = &mut s.p2;
        p2.x = s.p1.x + s.length * (p2.x - s.p1.x) / d;
        p2.y = s.p1.y + s.length * (p2.y - s.p1.y) / d;
        p2.vx = (p2.x - p2.last_x) * inv;
        p2.vy = (p2.y - p2.last_y) * inv;
        p2.remember();
    }
}

/// The running pendulums with the clock origin.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hair2Snapshot {
    pub hairs: Vec<HairState>,
    pub start: f64,
}

/// `L2DPhysics` (`physics_hair`), timed from its creation.
#[derive(Clone, Debug)]
pub struct Hairs2 {
    hairs: Vec<Hair>,
    start: f64,
}
impl Hairs2 {
    /// `now` is the creation time on the caller's millisecond clock.
    pub fn parse(json: &[u8], now: f64) -> Result<Self> {
        let v: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("Live2D 2 physics json")?;
        let num = |x: Option<&Value>| x.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(f64::NAN);
        let mut hairs = Vec::new();
        for p in v.get("physics_hair").and_then(Value::as_array).context("physics_hair")? {
            let s = p.get("setup");
            let mut h = Hair::new(num(s.and_then(|s| s.get("length"))), num(s.and_then(|s| s.get("regist"))), num(s.and_then(|s| s.get("mass"))));
            for src in p.get("src").and_then(Value::as_array).into_iter().flatten() {
                // The framework maps an unknown type to x after a warning.
                let kind = match src.get("ptype").and_then(Value::as_str) {
                    Some("y") => Src::Y,
                    Some("angle") => Src::Angle,
                    _ => Src::X,
                };
                h.srcs.push((kind, src.get("id").and_then(Value::as_str).unwrap_or("").to_owned(), num(src.get("scale")), num(src.get("weight"))));
            }
            for t in p.get("targets").and_then(Value::as_array).into_iter().flatten() {
                let velocity = matches!(t.get("ptype").and_then(Value::as_str), Some("angle_v"));
                h.targets.push((velocity, t.get("id").and_then(Value::as_str).unwrap_or("").to_owned(), num(t.get("scale")), num(t.get("weight"))));
            }
            hairs.push(h);
        }
        Ok(Self { hairs, start: now })
    }
    /// Source and target types that the framework would warn about.
    pub fn unknown_types(json: &[u8]) -> Vec<String> {
        let Ok(v) = serde_json::from_slice::<Value>(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)) else { return vec![] };
        let mut out = vec![];
        for p in v.get("physics_hair").and_then(Value::as_array).into_iter().flatten() {
            for (key, ok) in [("src", &["x", "y", "angle"][..]), ("targets", &["angle", "angle_v"][..])] {
                for e in p.get(key).and_then(Value::as_array).into_iter().flatten() {
                    let t = e.get("ptype").and_then(Value::as_str);
                    if !t.is_some_and(|t| ok.contains(&t)) {
                        out.push(format!("{key} {t:?}"));
                    }
                }
            }
        }
        out
    }
    pub fn update(&mut self, m: &mut impl Hair2Store, now: f64) {
        let t = now - self.start;
        for h in &mut self.hairs {
            h.update(m, t);
        }
    }
    pub fn snapshot(&self) -> Hair2Snapshot {
        Hair2Snapshot { hairs: self.hairs.iter().map(|h| h.s).collect(), start: self.start }
    }
    pub fn restore(&mut self, snapshot: &Hair2Snapshot) -> Result<()> {
        anyhow::ensure!(snapshot.hairs.len() == self.hairs.len(), "Live2D 2 physics snapshot does not match the pendulums");
        for (h, s) in self.hairs.iter_mut().zip(&snapshot.hairs) {
            h.s = *s;
        }
        self.start = snapshot.start;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Store(BTreeMap<String, f32>);
    impl Hair2Store for Store {
        fn read(&mut self, id: &str) -> f64 {
            f64::from(*self.0.entry(id.into()).or_default())
        }
        fn blend(&mut self, id: &str, v: f64, w: f64) {
            let cur = self.read(id);
            self.0.insert(id.into(), (cur * (1. - w) + v * w) as f32);
        }
    }
    const JSON: &[u8] = br#"{"physics_hair":[{"setup":{"length":20,"regist":0.5,"mass":1},
        "src":[{"id":"PARAM_ANGLE_X","ptype":"x","scale":0.1,"weight":0.5},{"id":"PARAM_ANGLE_Z","ptype":"angle","scale":10,"weight":0.5}],
        "targets":[{"id":"PARAM_HAIR_FRONT","ptype":"angle","scale":0.005,"weight":0.3},{"id":"PARAM_HAIR_V","ptype":"angle_v","scale":0.001,"weight":1},{"id":"Q","ptype":"bogus","scale":0,"weight":0}]}]}"#;

    #[test]
    fn motion_swings_and_snapshots_resume() {
        let mut h = Hairs2::parse(JSON, 1000.).unwrap();
        assert_eq!(Hairs2::unknown_types(JSON), vec![r#"targets Some("bogus")"#.to_string()]);
        let mut m = Store::default();
        h.update(&mut m, 1016.);
        m.0.insert("PARAM_ANGLE_X".into(), 30.);
        for i in 2..6 {
            h.update(&mut m, 1000. + 16. * f64::from(i));
        }
        assert!(m.0["PARAM_HAIR_FRONT"] != 0.);
        let snap: Hair2Snapshot = serde_json::from_str(&serde_json::to_string(&h.snapshot()).unwrap()).unwrap();
        let mut g = Hairs2::parse(JSON, 0.).unwrap();
        g.restore(&snap).unwrap();
        let mut n = Store(m.0.clone());
        h.update(&mut m, 1200.);
        g.update(&mut n, 1200.);
        assert_eq!(m.0, n.0);
    }
}
