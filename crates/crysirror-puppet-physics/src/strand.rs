// SPDX-License-Identifier: MPL-2.0
//! Cubism 4 physics (`physics3.json`) after `CubismPhysics` of the shipped
//! Cubism Web Framework build (2019, `live2dframework.js`): pendulum
//! strands driven by normalised input parameters, written back to output
//! parameters.
//!
//! That build's behaviour is kept as is:
//! - inputs normalise around the middle of the parameter range (not the
//!   parameter default) and all use the first input's `Reflect`;
//! - the input translation and each strand segment's direction are rotated
//!   in place (the y component uses the already rotated x);
//! - outputs of type X/Y scale by a translation scale the build never sets
//!   (0), so they write 0 at their weight; only angle outputs move;
//! - gravity (0, −1) and wind (0, 0) are the runtime options, not the
//!   file's `EffectiveForces`.
//!
//! It computes in doubles over the store's parameters.
use crate::{
    ParameterStore,
    normalize::{Range, about_middle},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const AIR_RESISTANCE: f64 = 5.;
const MAXIMUM_WEIGHT: f64 = 100.;
const MOVEMENT_THRESHOLD: f64 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    X,
    Y,
    Angle,
}

#[derive(Clone, Debug)]
struct Input {
    id: String,
    weight: f64,
    kind: Kind,
    reflect: bool,
}

#[derive(Clone, Debug)]
struct Output {
    id: String,
    vertex: usize,
    angle_scale: f64,
    weight: f64,
    kind: Kind,
    reflect: bool,
}

/// One strand vertex: its constants and running state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Particle {
    pub mobility: f64,
    pub delay: f64,
    pub acceleration: f64,
    pub radius: f64,
    pub position: [f64; 2],
    pub last_position: [f64; 2],
    pub last_gravity: [f64; 2],
    pub velocity: [f64; 2],
}

#[derive(Clone, Debug)]
struct Setting {
    position: Range,
    angle: Range,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
    particles: Vec<Particle>,
}

/// The running strands of a model, by setting.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StrandSnapshot {
    pub strands: Vec<Vec<Particle>>,
}

/// A parsed `physics3.json` with its running strands.
#[derive(Clone, Debug)]
pub struct Strands {
    settings: Vec<Setting>,
    pub gravity: [f64; 2],
    pub wind: [f64; 2],
}

fn kind(v: Option<&Value>) -> Result<Kind> {
    Ok(match v.and_then(Value::as_str) {
        Some("X") => Kind::X,
        Some("Y") => Kind::Y,
        Some("Angle") => Kind::Angle,
        t => anyhow::bail!("physics3 type {t:?}"),
    })
}
fn f(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or(0.)
}

impl Strands {
    pub fn parse(json: &[u8]) -> Result<Self> {
        let root: Value = serde_json::from_slice(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json)).context("physics3.json")?;
        let list = root.get("PhysicsSettings").and_then(Value::as_array).context("physics3 PhysicsSettings")?;
        ensure!(list.len() <= 4096, "physics3 setting count");
        let mut settings = Vec::with_capacity(list.len());
        for s in list {
            let norm = |key: &str| -> Range {
                let n = s.get("Normalization").and_then(|n| n.get(key));
                n.map_or(Range::default(), |n| Range { minimum: f(n, "Minimum"), maximum: f(n, "Maximum"), default: f(n, "Default") })
            };
            let empty = Vec::new();
            let inputs = s
                .get("Input")
                .and_then(Value::as_array)
                .unwrap_or(&empty)
                .iter()
                .map(|i| {
                    Ok(Input {
                        id: i.get("Source").and_then(|x| x.get("Id")).and_then(Value::as_str).unwrap_or("").to_owned(),
                        weight: f(i, "Weight"),
                        kind: kind(i.get("Type"))?,
                        reflect: i.get("Reflect").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let outputs = s
                .get("Output")
                .and_then(Value::as_array)
                .unwrap_or(&empty)
                .iter()
                .map(|o| {
                    Ok(Output {
                        id: o.get("Destination").and_then(|x| x.get("Id")).and_then(Value::as_str).unwrap_or("").to_owned(),
                        vertex: o.get("VertexIndex").and_then(Value::as_u64).unwrap_or(0) as usize,
                        angle_scale: f(o, "Scale"),
                        weight: f(o, "Weight"),
                        kind: kind(o.get("Type"))?,
                        reflect: o.get("Reflect").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let mut particles: Vec<Particle> = s
                .get("Vertices")
                .and_then(Value::as_array)
                .unwrap_or(&empty)
                .iter()
                .map(|v| Particle {
                    mobility: f(v, "Mobility"),
                    delay: f(v, "Delay"),
                    acceleration: f(v, "Acceleration"),
                    radius: f(v, "Radius"),
                    position: v.get("Position").map_or([0.; 2], |p| [f(p, "X"), f(p, "Y")]),
                    ..Default::default()
                })
                .collect();
            ensure!(particles.len() <= 4096 && inputs.len() <= 4096 && outputs.len() <= 4096, "physics3 setting size");
            // `initialize`: a vertical strand of the vertex radii from (0, 0).
            if let Some(first) = particles.first_mut() {
                first.last_position = [0., 0.];
                first.last_gravity = [0., 1.];
            }
            let mut previous = [0f64; 2];
            for (i, p) in particles.iter_mut().enumerate() {
                if i == 0 {
                    continue;
                }
                let initial = [previous[0], previous[1] + p.radius];
                p.position = initial;
                p.last_position = initial;
                p.last_gravity = [0., 1.];
                p.velocity = [0., 0.];
                previous = initial;
            }
            settings.push(Setting { position: norm("Position"), angle: norm("Angle"), inputs, outputs, particles });
        }
        Ok(Self { settings, gravity: [0., -1.], wind: [0., 0.] })
    }

    pub fn snapshot(&self) -> StrandSnapshot {
        StrandSnapshot { strands: self.settings.iter().map(|s| s.particles.clone()).collect() }
    }
    /// Restores a snapshot of the same file; a different shape fails.
    pub fn restore(&mut self, snapshot: &StrandSnapshot) -> Result<()> {
        ensure!(
            snapshot.strands.len() == self.settings.len() && snapshot.strands.iter().zip(&self.settings).all(|(a, s)| a.len() == s.particles.len()),
            "physics3 snapshot does not match the strands"
        );
        for (s, p) in self.settings.iter_mut().zip(&snapshot.strands) {
            s.particles.clone_from(p);
        }
        Ok(())
    }

    /// `CubismPhysics.evaluate`.
    pub fn evaluate(&mut self, model: &mut impl ParameterStore, dt: f64) {
        let (gravity, wind) = (self.gravity, self.wind);
        for s in &mut self.settings {
            let mut angle = 0f64;
            let mut translation = [0f64; 2];
            let reflect0 = s.inputs.first().is_some_and(|i| i.reflect);
            for input in &s.inputs {
                let weight = input.weight / MAXIMUM_WEIGHT;
                // A missing source reads undefined in the original (NaN).
                let (value, min, max) = match model.index(&input.id) {
                    Some(i) => {
                        let (min, max) = model.range(i);
                        (model.value(i), min, max)
                    }
                    None => (f64::NAN, f64::NAN, f64::NAN),
                };
                let norm = if input.kind == Kind::Angle { s.angle } else { s.position };
                let v = about_middle(value, min, max, norm, reflect0) * weight;
                match input.kind {
                    Kind::X => translation[0] += v,
                    Kind::Y => translation[1] += v,
                    Kind::Angle => angle += v,
                }
            }
            let rad = -angle / 180. * std::f64::consts::PI;
            translation[0] = translation[0] * rad.cos() - translation[1] * rad.sin();
            translation[1] = translation[0] * rad.sin() + translation[1] * rad.cos();
            update_particles(&mut s.particles, translation, angle, wind, MOVEMENT_THRESHOLD * s.position.maximum, dt);
            for o in &s.outputs {
                let i = o.vertex;
                if i < 1 || i >= s.particles.len() {
                    break;
                }
                let Some(index) = model.index(&o.id) else { continue };
                let t = [s.particles[i].position[0] - s.particles[i - 1].position[0], s.particles[i].position[1] - s.particles[i - 1].position[1]];
                let mut value = match o.kind {
                    Kind::X => t[0],
                    Kind::Y => t[1],
                    Kind::Angle => {
                        let parent = if i >= 2 {
                            [s.particles[i - 1].position[0] - s.particles[i - 2].position[0], s.particles[i - 1].position[1] - s.particles[i - 2].position[1]]
                        } else {
                            [-gravity[0], -gravity[1]]
                        };
                        direction_to_radian(parent, t)
                    }
                };
                if o.reflect {
                    value *= -1.;
                }
                let scale = if o.kind == Kind::Angle { o.angle_scale } else { 0. };
                let (min, max) = model.range(index);
                let mut v = value * scale;
                if v < min {
                    v = min;
                } else if v > max {
                    v = max;
                }
                let weight = o.weight / MAXIMUM_WEIGHT;
                let out = if weight >= 1. { v } else { model.value(index) * (1. - weight) + v * weight };
                model.set(index, out);
            }
        }
    }
}

/// Signed angle from `from` to `to` in -π..π (`directionToRadian`).
pub fn direction_to_radian(from: [f64; 2], to: [f64; 2]) -> f64 {
    let mut r = to[1].atan2(to[0]) - from[1].atan2(from[0]);
    while r < -std::f64::consts::PI {
        r += std::f64::consts::PI * 2.;
    }
    while r > std::f64::consts::PI {
        r -= std::f64::consts::PI * 2.;
    }
    r
}

fn update_particles(strand: &mut [Particle], translation: [f64; 2], angle: f64, wind: [f64; 2], threshold: f64, dt: f64) {
    let Some(first) = strand.first_mut() else { return };
    first.position = translation;
    let radian = angle / 180. * std::f64::consts::PI;
    let mut gravity = [radian.sin(), radian.cos()];
    let len = (gravity[0] * gravity[0] + gravity[1] * gravity[1]).powf(0.5);
    gravity = [gravity[0] / len, gravity[1] / len];
    for i in 1..strand.len() {
        let previous = strand[i - 1].position;
        let p = &mut strand[i];
        let force = [gravity[0] * p.acceleration + wind[0], gravity[1] * p.acceleration + wind[1]];
        p.last_position = p.position;
        let delay = p.delay * dt * 30.;
        let mut direction = [p.position[0] - previous[0], p.position[1] - previous[1]];
        let r = direction_to_radian(p.last_gravity, gravity) / AIR_RESISTANCE;
        direction[0] = r.cos() * direction[0] - direction[1] * r.sin();
        direction[1] = r.sin() * direction[0] + direction[1] * r.cos();
        p.position = [previous[0] + direction[0], previous[1] + direction[1]];
        let velocity = [p.velocity[0] * delay, p.velocity[1] * delay];
        let f = [force[0] * delay * delay, force[1] * delay * delay];
        p.position = [p.position[0] + velocity[0] + f[0], p.position[1] + velocity[1] + f[1]];
        let mut nd = [p.position[0] - previous[0], p.position[1] - previous[1]];
        let l = (nd[0] * nd[0] + nd[1] * nd[1]).powf(0.5);
        nd = [nd[0] / l, nd[1] / l];
        p.position = [previous[0] + nd[0] * p.radius, previous[1] + nd[1] * p.radius];
        if p.position[0].abs() < threshold {
            p.position[0] = 0.;
        }
        if delay != 0. {
            p.velocity = [(p.position[0] - p.last_position[0]) / delay * p.mobility, (p.position[1] - p.last_position[1]) / delay * p.mobility];
        }
        p.last_gravity = gravity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parameters stored in f32, as the Cubism core keeps them.
    struct Store {
        ids: Vec<&'static str>,
        values: Vec<f32>,
        ranges: Vec<(f32, f32)>,
    }
    impl ParameterStore for Store {
        fn index(&self, id: &str) -> Option<usize> {
            self.ids.iter().position(|x| *x == id)
        }
        fn value(&self, i: usize) -> f64 {
            f64::from(self.values[i])
        }
        fn range(&self, i: usize) -> (f64, f64) {
            (f64::from(self.ranges[i].0), f64::from(self.ranges[i].1))
        }
        fn set(&mut self, i: usize, v: f64) {
            self.values[i] = v as f32;
        }
    }
    const JSON: &[u8] = br#"{"Version":3,"PhysicsSettings":[{"Id":"S1",
        "Input":[{"Source":{"Id":"ANGLE_X"},"Weight":60,"Type":"X","Reflect":false},
                 {"Source":{"Id":"ANGLE_Z"},"Weight":60,"Type":"Angle","Reflect":false}],
        "Output":[{"Destination":{"Id":"HAIR"},"VertexIndex":1,"Scale":1.5,"Weight":100,"Type":"Angle","Reflect":false},
                  {"Destination":{"Id":"HAIR_X"},"VertexIndex":1,"Scale":1,"Weight":100,"Type":"X","Reflect":false}],
        "Vertices":[{"Position":{"X":0,"Y":0},"Mobility":1,"Delay":1,"Acceleration":1,"Radius":0},
                    {"Position":{"X":0,"Y":10},"Mobility":0.95,"Delay":0.9,"Acceleration":1.5,"Radius":10}],
        "Normalization":{"Position":{"Minimum":-10,"Default":0,"Maximum":10},"Angle":{"Minimum":-10,"Default":0,"Maximum":10}}}]}"#;

    fn store() -> Store {
        Store { ids: vec!["ANGLE_X", "ANGLE_Z", "HAIR", "HAIR_X"], values: vec![0.; 4], ranges: vec![(-30., 30.), (-30., 30.), (-1., 1.), (-1., 1.)] }
    }

    #[test]
    fn a_head_turn_swings_the_hair_and_xy_outputs_write_zero() {
        let mut p = Strands::parse(JSON).unwrap();
        let mut m = store();
        m.values[3] = 0.7;
        p.evaluate(&mut m, 1. / 60.);
        assert_eq!(m.values[2], 0.);
        m.values[0] = 30.;
        for _ in 0..4 {
            p.evaluate(&mut m, 1. / 60.);
        }
        assert!(m.values[2] != 0. && m.values[2].abs() <= 1.);
        // The build's translation scale is 0.
        assert_eq!(m.values[3], 0.);
    }

    #[test]
    fn snapshots_resume_the_same_motion() {
        let mut p = Strands::parse(JSON).unwrap();
        let mut m = store();
        m.values[0] = 30.;
        for _ in 0..3 {
            p.evaluate(&mut m, 1. / 60.);
        }
        let snap = p.snapshot();
        let json = serde_json::to_string(&snap).unwrap();
        let mut q = Strands::parse(JSON).unwrap();
        q.restore(&serde_json::from_str(&json).unwrap()).unwrap();
        let mut n = Store { values: m.values.clone(), ..store() };
        p.evaluate(&mut m, 1. / 60.);
        q.evaluate(&mut n, 1. / 60.);
        assert_eq!(m.values, n.values);
        assert!(q.restore(&StrandSnapshot::default()).is_err());
    }
}
