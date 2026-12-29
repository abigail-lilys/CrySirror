// SPDX-License-Identifier: MPL-2.0
//! Unity `ParticleSystem` (class 198) and `ParticleSystemRenderer` (199)
//! as engine VFX systems ([`crysirror_vfx::SystemSpec`]).
//!
//! Unity emits along the shape's local +Z; engine spawn shapes and the
//! emission axis use local +Y, so [`ParticleImport::rotation`] carries
//! the Y→Z turn. Modules without an engine equivalent are reported in
//! [`ParticleImport::notes`] instead of being dropped silently.
mod motion;
mod tint;
use crate::{
    PPtr,
    managed::{Fields, Value},
    scene6::Scene6,
    world6::{UnityMaterial, world_matrix},
};
use anyhow::{Result, bail};
use crysirror_vfx::{BlendMode, Burst, ColorCurve, ColorKey, EmitterSpec, FacingMode, InitSpec, Interpolation, Module, RenderSpec, SimulationSpace, SpawnShape, SpawnSpec, SystemSpec};
use glam::{Mat4, Quat, Vec3};

pub const PARTICLE_SYSTEM: i32 = 198;
pub const PARTICLE_SYSTEM_RENDERER: i32 = 199;

/// Unity `Physics.gravity` magnitude (project default).
const GRAVITY: f32 = 9.81;
/// Samples of baked lifetime curves (engine curves take 2..32 keys).


/// A particle system of an active scene node.
pub struct SceneParticles<'a> {
    pub node: usize,
    pub system: &'a Fields,
    pub renderer: Option<&'a Fields>,
}

/// The particle systems of nodes active in the hierarchy.
pub fn scene_particles(scene: &Scene6) -> Vec<SceneParticles<'_>> {
    let mut out = Vec::new();
    for (i, n) in scene.nodes.iter().enumerate() {
        let mut active = n.active;
        let mut p = n.parent;
        while let Some(q) = p {
            active &= scene.nodes[q].active;
            p = scene.nodes[q].parent;
        }
        if !active {
            continue;
        }
        let renderer = n.components.iter().find(|c| c.class_id == PARTICLE_SYSTEM_RENDERER).map(|c| &c.fields);
        for c in n.components.iter().filter(|c| c.class_id == PARTICLE_SYSTEM) {
            out.push(SceneParticles { node: i, system: &c.fields, renderer });
        }
    }
    out
}

/// The first material of a particle renderer, if it draws.
pub fn renderer_material(renderer: &Fields) -> Option<PPtr> {
    if renderer.bool("m_Enabled") == Some(false) {
        return None;
    }
    match renderer.array("m_Materials")?.first()? {
        Value::PPtr(p) if !p.is_null() => Some(*p),
        _ => None,
    }
}

/// A converted particle system.
#[derive(Clone, Debug)]
pub struct ParticleImport {
    pub system: SystemSpec,
    /// Unity world position of the emitter (shape offset applied).
    pub position: [f32; 3],
    /// Unity world rotation of the engine emitter frame (local +Y is the
    /// Unity shape's +Z).
    pub rotation: [f32; 4],
    /// `_MainTex` of the material; the caller fills the render texture.
    pub texture: Option<PPtr>,
    /// Behaviour approximated or not converted.
    pub notes: Vec<String>,
    /// Start values or the emission rate follow a curve over the system
    /// duration, so the conversion depends on its time.
    pub time_dependent: bool,
}

/// The modules of a system a script adds: emission and a cone shape are on,
/// every other module is off.
pub(crate) fn added_system() -> Fields {
    let constant = |v: f64| {
        Value::Struct(Fields(vec![("minMaxState".into(), Value::Int(0)), ("scalar".into(), Value::Float(v)), ("minScalar".into(), Value::Float(v))]))
    };
    let spread = |v: f64| {
        Value::Struct(Fields(vec![("value".into(), Value::Float(v)), ("mode".into(), Value::Int(0)), ("spread".into(), Value::Float(0.)), ("speed".into(), constant(1.))]))
    };
    let white = Value::Struct(Fields(vec![
        ("minMaxState".into(), Value::Int(0)),
        ("minColor".into(), Value::Floats(vec![1.; 4])),
        ("maxColor".into(), Value::Floats(vec![1.; 4])),
    ]));
    let module = |rows: Vec<(&str, Value)>| {
        let mut fields = vec![("enabled".to_owned(), Value::Bool(true))];
        fields.extend(rows.into_iter().map(|(k, v)| (k.to_owned(), v)));
        Value::Struct(Fields(fields))
    };
    Fields(vec![
        ("lengthInSec".into(), Value::Float(5.)),
        ("simulationSpeed".into(), Value::Float(1.)),
        ("looping".into(), Value::Bool(true)),
        ("prewarm".into(), Value::Bool(false)),
        ("playOnAwake".into(), Value::Bool(true)),
        ("useUnscaledTime".into(), Value::Bool(false)),
        ("startDelay".into(), constant(0.)),
        ("moveWithTransform".into(), Value::Int(0)),
        ("scalingMode".into(), Value::Int(1)),
        ("InitialModule".into(), module(vec![
            ("startLifetime", constant(5.)),
            ("startSpeed", constant(5.)),
            ("startColor", white),
            ("startSize", constant(1.)),
            ("startSizeY", constant(1.)),
            ("startSizeZ", constant(1.)),
            ("startRotationX", constant(0.)),
            ("startRotationY", constant(0.)),
            ("startRotation", constant(0.)),
            ("randomizeRotationDirection", Value::Float(0.)),
            ("maxNumParticles", Value::Int(1000)),
            ("size3D", Value::Bool(false)),
            ("rotation3D", Value::Bool(false)),
            ("gravityModifier", constant(0.)),
        ])),
        ("ShapeModule".into(), module(vec![
            ("type", Value::Int(4)),
            ("angle", Value::Float(25.)),
            ("length", Value::Float(5.)),
            ("radiusThickness", Value::Float(1.)),
            ("m_Position", Value::Floats(vec![0.; 3])),
            ("m_Rotation", Value::Floats(vec![0.; 3])),
            ("m_Scale", Value::Floats(vec![1.; 3])),
            ("radius", spread(1.)),
            ("arc", spread(360.)),
        ])),
        ("EmissionModule".into(), module(vec![
            ("rateOverTime", constant(10.)),
            ("rateOverDistance", constant(0.)),
            ("m_BurstCount", Value::Int(0)),
            ("m_Bursts", Value::Array(Vec::new())),
        ])),
    ])
}

fn f(v: &Fields, k: &str) -> f32 {
    v.float(k).unwrap_or(0.) as f32
}

/// A Vector3 serialized as named fields (type trees) or packed floats.
fn vec3(v: Option<&Value>, default: f32) -> Vec3 {
    match v {
        Some(Value::Struct(v)) => Vec3::new(v.float("x").unwrap_or(default as f64) as f32, v.float("y").unwrap_or(default as f64) as f32, v.float("z").unwrap_or(default as f64) as f32),
        Some(Value::Floats(c)) if c.len() >= 3 => Vec3::new(c[0], c[1], c[2]),
        _ => Vec3::splat(default),
    }
}

fn color(v: Option<&Value>) -> [f32; 4] {
    match v {
        Some(Value::Struct(c)) => ["r", "g", "b", "a"].map(|k| c.float(k).unwrap_or(1.) as f32),
        Some(Value::Floats(c)) if c.len() >= 4 => [c[0], c[1], c[2], c[3]],
        _ => [1.; 4],
    }
}

fn enabled(m: &Fields) -> bool {
    m.bool("enabled").unwrap_or(m.int("enabled").unwrap_or(0) != 0)
}

/// Evaluate a type-tree `AnimationCurve` (keyframes `time`, `value`,
/// `inSlope`, `outSlope`; cubic Hermite, infinite slopes step).
pub fn curve(c: &Fields, t: f32) -> Option<f32> {
    let keys: Vec<[f32; 4]> = c
        .array("m_Curve")?
        .iter()
        .filter_map(|k| match k {
            Value::Struct(k) => Some([f(k, "time"), f(k, "value"), f(k, "inSlope"), f(k, "outSlope")]),
            _ => None,
        })
        .collect();
    let first = keys.first()?;
    if t <= first[0] || keys.len() == 1 {
        return Some(first[1]);
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t <= b[0] {
            let dt = b[0] - a[0];
            if dt <= 0. || !a[3].is_finite() || !b[2].is_finite() {
                return Some(if t < b[0] { a[1] } else { b[1] });
            }
            let s = (t - a[0]) / dt;
            let (s2, s3) = (s * s, s * s * s);
            return Some((2. * s3 - 3. * s2 + 1.) * a[1] + (s3 - 2. * s2 + s) * dt * a[3] + (-2. * s3 + 3. * s2) * b[1] + (s3 - s2) * dt * b[2]);
        }
    }
    keys.last().map(|k| k[1])
}

/// A `MinMaxCurve`: `minMaxState` 0 constant, 1 curve, 2 between two
/// curves, 3 between two constants.
#[derive(Clone, Copy)]
pub(crate) struct MinMax<'a>(pub(crate) &'a Fields);

impl MinMax<'_> {
    fn state(&self) -> i64 {
        self.0.int("minMaxState").unwrap_or(0)
    }
    /// The value range at normalized time `t`.
    pub(crate) fn range(&self, t: f32) -> [f32; 2] {
        let s = f(self.0, "scalar");
        match self.state() {
            1 => {
                let v = self.0.fields("maxCurve").and_then(|c| curve(c, t)).unwrap_or(1.) * s;
                [v, v]
            }
            2 => {
                let a = self.0.fields("minCurve").and_then(|c| curve(c, t)).unwrap_or(1.) * s;
                let b = self.0.fields("maxCurve").and_then(|c| curve(c, t)).unwrap_or(1.) * s;
                [a.min(b), a.max(b)]
            }
            3 => {
                let a = f(self.0, "minScalar");
                [a.min(s), a.max(s)]
            }
            _ => [s, s],
        }
    }
    fn mean(&self, t: f32) -> f32 {
        let r = self.range(t);
        (r[0] + r[1]) * 0.5
    }

}

fn minmax<'a>(m: &'a Fields, k: &str) -> Option<MinMax<'a>> {
    m.fields(k).map(MinMax)
}

/// A serialized `Gradient` with alpha keys, at `t`.
fn gradient(g: &Fields, t: f32) -> [f32; 4] {
    let rgb = crate::world6::gradient(g, t).unwrap_or([1.; 3]);
    let n = g.int("m_NumAlphaKeys").unwrap_or(0).clamp(0, 8) as usize;
    let keys: Vec<(f32, f32)> = (0..n).map(|i| (g.int(&format!("atime{i}")).unwrap_or(0) as f32 / 65535., color(g.get(&format!("key{i}")))[3])).collect();
    let a = match keys.as_slice() {
        [] => 1.,
        [k, ..] if t <= k.0 => k.1,
        _ => keys
            .windows(2)
            .find(|w| t <= w[1].0)
            .map(|w| {
                if g.int("m_Mode").unwrap_or(0) == 1 {
                    return w[1].1;
                }
                let d = w[1].0 - w[0].0;
                w[0].1 + (w[1].1 - w[0].1) * if d > 0. { (t - w[0].0) / d } else { 1. }
            })
            .unwrap_or(keys.last().unwrap().1),
    };
    [rgb[0], rgb[1], rgb[2], a]
}

/// A `MinMaxGradient` (state 0 colour, 1 gradient, 2 two colours, 3 two
/// gradients, 4 random colour) as its mean at `t`.
pub(crate) fn minmax_gradient(g: &Fields, t: f32) -> [f32; 4] {
    let max = || g.fields("maxGradient").map_or([1.; 4], |x| gradient(x, t));
    let min = || g.fields("minGradient").map_or([1.; 4], |x| gradient(x, t));
    let mix = |a: [f32; 4], b: [f32; 4]| [0, 1, 2, 3].map(|i| (a[i] + b[i]) * 0.5);
    match g.int("minMaxState").unwrap_or(0) {
        1 | 4 => max(),
        2 => mix(color(g.get("minColor")), color(g.get("maxColor"))),
        3 => mix(min(), max()),
        _ => color(g.get("maxColor")),
    }
}

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0., 1.);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// How a particle shader blends and tints. `None`: not convertible.
/// (blend, tint, soft-depth fade, approximation note).
pub(crate) fn shader_blend(m: &UnityMaterial) -> Option<(BlendMode, [f32; 4], bool, Option<String>)> {
    let s = m.shader.as_str();
    // Legacy particle shaders: `2 · vertex colour · _TintColor · _MainTex`.
    let tint = |k: &str| {
        let c = m.color(k).unwrap_or([0.5, 0.5, 0.5, 0.5]);
        [srgb_to_linear(c[0]) * 2., srgb_to_linear(c[1]) * 2., srgb_to_linear(c[2]) * 2., (c[3] * 2.).min(1.)]
    };
    if !(s.starts_with("Legacy Shaders/Particles/") || s.starts_with("Particles/") || s.contains("[Sky]") && s.contains("Particles")) {
        return custom_blend(m);
    }
    let soft = s.ends_with("(Soft)");
    let blend = if s.contains("Additive") {
        BlendMode::Additive
    } else if s.contains("Premultiply") {
        BlendMode::Premultiplied
    } else if s.contains("Multiply") {
        BlendMode::Multiply
    } else if s.contains("Alpha Blended") || s.contains("Blended") {
        BlendMode::Alpha
    } else {
        return None;
    };
    let tint = if m.color("_TintColor").is_some() { tint("_TintColor") } else { [1.; 4] };
    let note = soft.then(|| format!("{s}: soft additive (One OneMinusSrcColor) drawn additive"));
    Some((blend, tint, soft, note))
}

/// A non-legacy particle shader by its blend state: `_SrcBlend`/`_DstBlend`
/// (UnityEngine.Rendering.BlendMode) when the material declares them,
/// otherwise the shader name. Screen-sampling shaders are not converted.
fn custom_blend(m: &UnityMaterial) -> Option<(BlendMode, [f32; 4], bool, Option<String>)> {
    let s = m.shader.to_ascii_lowercase();
    if s.contains("distort") || s.contains("refract") || s.contains("grab") {
        return None;
    }
    let blend = match (m.floats.get("_SrcBlend").copied(), m.floats.get("_DstBlend").copied()) {
        (Some(src), Some(dst)) => match (src as i32, dst as i32) {
            (1 | 5, 1) => BlendMode::Additive,
            (1, 10) => BlendMode::Premultiplied,
            (5, 10) => BlendMode::Alpha,
            (2, 0) | (0, 3) | (2, 3) => BlendMode::Multiply,
            _ => BlendMode::Alpha,
        },
        _ if s.contains("add") => BlendMode::Additive,
        _ if s.contains("mul") => BlendMode::Multiply,
        _ => BlendMode::Alpha,
    };
    let tint = m
        .color("_TintColor")
        .map(|c| [srgb_to_linear(c[0]) * 2., srgb_to_linear(c[1]) * 2., srgb_to_linear(c[2]) * 2., (c[3] * 2.).min(1.)])
        .or_else(|| m.color("_Color").map(|c| [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), c[3]]))
        .unwrap_or([1.; 4]);
    Some((blend, tint, false, Some(format!("{}: drawn by its blend state and main texture (shader program not executed)", m.shader))))
}

/// Convert one particle system. `material` is the renderer's first
/// material; `seed` replaces Unity's random seed.
pub fn particle_system(scene: &Scene6, p: &SceneParticles<'_>, material: Option<&UnityMaterial>, seed: u32) -> Result<ParticleImport> {
    let mut import = convert(p.system, p.renderer, world_matrix(scene, p.node), material, seed, 0.)?;
    // The player attaches sub-emitter children (native static_world); this
    // offline import does not.
    if p.system.fields("SubModule").is_some_and(enabled) {
        import.notes.push("sub emitters not converted".into());
    }
    Ok(import)
}

/// Convert serialized ParticleSystem (`ps`) and renderer fields at the
/// emitter's Unity world matrix. Values that Unity animates over the
/// system duration (curve start values, rate over time) are taken at the
/// normalized system time `t`.
pub fn convert(ps: &Fields, renderer: Option<&Fields>, world: Mat4, material: Option<&UnityMaterial>, seed: u32, t: f32) -> Result<ParticleImport> {
    convert_pass(ps,renderer,world,material,seed,t,None)
}

pub(crate) fn convert_pass(ps:&Fields, renderer:Option<&Fields>, world:Mat4, material:Option<&UnityMaterial>, seed:u32, t:f32, program:Option<crysirror_vfx::BillboardProgram>) -> Result<ParticleImport> {
    if material.is_none() { bail!("particle renderer without a material") }
    convert_system(ps, renderer, world, material, seed, t, program)
}

/// Scripts can simulate particles and consume them through a CanvasRenderer
/// even when no ParticleSystemRenderer pass or material is active.
pub(crate) fn script_system(ps: &Fields, world: Mat4, seed: u32, t: f32) -> Result<ParticleImport> {
    convert_system(ps, None, world, None, seed, t, None)
}

/// Shared retained/script I/O frame even before a renderer publishes
/// a ParticleSystem. This computes only transforms; no preview emitter.
pub(crate) struct EmitterFrame {
    pub position: Vec3,
    pub rotation: Quat,
    scale: Vec3,
    shape_rotation: Quat,
    shape_scale: Vec3,
}

pub(crate) fn emitter_frame(ps: &Fields, world: Mat4) -> EmitterFrame {
    // Transform: node world × shape offset, then the Y→Z emission turn.
    let (scale, rot, pos) = world.to_scale_rotation_translation();
    let shape = ps.fields("ShapeModule").filter(|m| enabled(m));
    let (shape_pos, shape_rotation, shape_scale) =
        shape.map_or((Vec3::ZERO, Quat::IDENTITY, Vec3::ONE), |s| {
            let r = vec3(s.get("m_Rotation"), 0.);
            (
                vec3(s.get("m_Position"), 0.),
                Quat::from_euler(glam::EulerRot::ZXY, r.z.to_radians(), r.x.to_radians(), r.y.to_radians()),
                vec3(s.get("m_Scale"), 1.),
            )
        });
    let emitter = Mat4::from_scale_rotation_translation(Vec3::ONE, rot, pos)
        * Mat4::from_translation(shape_pos * scale);
    EmitterFrame {
        position: emitter.w_axis.truncate(),
        rotation: rot * shape_rotation * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        scale,
        shape_rotation,
        shape_scale,
    }
}

fn convert_system(ps:&Fields, renderer:Option<&Fields>, world:Mat4, material:Option<&UnityMaterial>, seed:u32, t:f32, program:Option<crysirror_vfx::BillboardProgram>) -> Result<ParticleImport> {
    let mut notes = Vec::new();
    let module = |k: &str| ps.fields(k).filter(|m| enabled(m));
    let Some(init) = ps.fields("InitialModule") else { bail!("ParticleSystem without InitialModule") };
    let (blend, tint, soft, note) = if program.is_some() || material.is_none() {
        // The original material pass consumes the unmodified vertex colour.
        // Applying tint here would multiply it twice.
        (BlendMode::Alpha, [1.; 4], false, None)
    } else {
        let material = material.expect("renderer material");
        shader_blend(material).ok_or_else(|| anyhow::anyhow!("particle shader {} is not converted", material.shader))?
    };
    notes.extend(note);

    let shape = module("ShapeModule");
    let EmitterFrame { position, rotation: frame, scale, shape_rotation: shape_rot, shape_scale } =
        emitter_frame(ps, world);
    let scaling = ps.int("scalingMode").unwrap_or(1);
    // Hierarchy (0) and Local (1) scale sizes and shapes; Shape (2) shapes only.
    let size_scale = if scaling == 2 { 1. } else { scale.max_element() };

    // Shape (in the engine frame: engine y = Unity z).
    let mut spread = 0.;
    let mut radial = false;
    let shape_spec = match shape.map(|s| (s.int("type").unwrap_or(4), s)) {
        None => SpawnShape::Point,
        Some((t, s)) => {
            let radius = s.fields("radius").map_or_else(|| s.float("radius").unwrap_or(1.) as f32, |r| f(r, "value"));
            let thickness = s.float("radiusThickness").unwrap_or(1.) as f32;
            let k = scale * shape_scale;
            match t {
                0..=3 => {
                    radial = true;
                    if t >= 2 {
                        notes.push("hemisphere shapes emit over the full sphere".into());
                    }
                    SpawnShape::Sphere { radius: radius * k.max_element(), surface: thickness == 0. || t == 1 || t == 3 }
                }
                4 | 7 | 8 | 9 => {
                    spread = f(s, "angle").clamp(0., 90.);
                    if t >= 8 {
                        notes.push("cone volume emission from the base disc".into());
                    }
                    SpawnShape::Cone { radius: radius * k.x.max(k.y), height: 0. }
                }
                5 | 15 | 16 => {
                    let h = k * 0.5;
                    SpawnShape::Box { half_extent: [h.x.abs(), h.z.abs(), h.y.abs()] }
                }
                10 | 11 => {
                    // A zero-height cone is the circle's disc (engine XZ =
                    // Unity XY); radial emission keeps it in the plane.
                    radial = true;
                    if t == 11 {
                        notes.push("circle edge emits from the whole disc".into());
                    }
                    SpawnShape::Cone { radius: radius * k.x.max(k.y), height: 0. }
                }
                12 => SpawnShape::Line { end: [2. * radius * k.x, 0., 0.] },
                18 => SpawnShape::Box { half_extent: [k.x * 0.5, 0., k.y * 0.5] },
                other => {
                    notes.push(format!("shape type {other} emits from a point"));
                    SpawnShape::Point
                }
            }
        }
    };

    // Start values.
    let range = |k: &str| minmax(init, k).map_or([1., 1.], |m| m.range(t));
    let lifetime = range("startLifetime");
    let speed = range("startSpeed");
    let start_size = range("startSize").map(|v| (v * size_scale).max(0.));
    let rotation = range("startRotation");
    // Two colours (state 2) are a birth range; gradients use their mean.
    let start_gradient = init.fields("startColor");
    let color_range = start_gradient.filter(|g| g.int("minMaxState").unwrap_or(0) == 2).map(|g| (color(g.get("minColor")), color(g.get("maxColor"))));
    let start_color = match color_range {
        Some(_) => [1.; 4],
        None => start_gradient.map_or([1.; 4], |g| minmax_gradient(g, t)),
    };
    if init.int("size3D").unwrap_or(0) != 0 || init.int("rotation3D").unwrap_or(0) != 0 {
        notes.push("3D start size/rotation use the X axis".into());
    }
    let tinted = |c: [f32; 4]| [0, 1, 2, 3].map(|i| (c[i] * start_color[i] * tint[i]).max(0.)).map(|v| v.min(64.));
    let clamp_a = |mut c: [f32; 4]| {
        c[3] = c[3].clamp(0., 1.);
        c
    };

    // Lifetime modules.
    let mut update = Vec::new();
    let gravity = minmax(init, "gravityModifier").map_or(0., |m| m.mean(0.));
    if gravity != 0. {
        update.push(Module::Acceleration { value: [0., -GRAVITY * gravity, 0.].into() });
    }
    for (name, force) in [("ForceModule", true), ("VelocityModule", false)] {
        if let Some(fields) = module(name) && let Some(module) = motion::convert(fields, shape_rot, force)? {
            update.push(module);
        }
    }
    if let Some(clamp) = module("ClampVelocityModule") {
        if clamp.int("separateAxis").unwrap_or(0) != 0 {
            notes.push("per-axis velocity limits drawn as a speed limit".into());
        }
        let max = minmax(clamp, "magnitude").map_or(1., |m| m.mean(0.)).max(0.);
        update.push(Module::LimitSpeed { max: max.into(), dampen: f(clamp, "dampen").clamp(0., 1.) });
    }
    if let Some(noise) = module("NoiseModule") {
        let strength = minmax(noise, "strength").map_or(1., |m| m.mean(0.));
        update.push(Module::CurlNoise { strength: strength.into(), frequency: f(noise, "frequency").into() });
    }
    if let Some(r) = module("RotationModule") {
        let speed = motion::axis(r, "curve")?;
        update.push(Module::RotateOverLife { speed: speed.into() });
        if r.bool("separateAxes").unwrap_or(false) {
            notes.push("billboards rotate around Z; independent X/Y tilt is unavailable".into());
        }
    }
    if let Some(c) = module("ColorModule").and_then(|m| m.fields("gradient")) {
        update.push(tint::over_life(c)?);
    }
    if let Some(size) = module("SizeModule") && size.fields("curve").is_some() {
        let x = motion::axis(size, "curve")?;
        let y = if size.bool("separateAxes").unwrap_or(false) {
            Some(motion::axis(size, "y")?.into())
        } else { None };
        update.push(Module::ScaleBirthSizeOverLife { x: x.into(), y });
    }
    if let Some(c) = module("CollisionModule") {
        if c.int("type") == Some(1) && c.int("collisionMode") == Some(1) {
            notes.push("2D particle collisions not converted".into());
        } else if c.float("colliderForce").unwrap_or(0.) != 0. {
            notes.push("particle reaction forces on rigidbodies not converted".into());
        }
    }
    for (k, what) in [("TrailModule", "trails"), ("LightsModule", "particle lights"), ("SizeBySpeedModule", "size by speed"), ("ColorBySpeedModule", "colour by speed"), ("RotationBySpeedModule", "rotation by speed"), ("ExternalForcesModule", "external forces"), ("LifetimeByEmitterSpeedModule", "lifetime by emitter speed")] {
        if module(k).is_some() {
            notes.push(format!("{what} not converted"));
        }
    }

    // Emission.
    let emission = module("EmissionModule");
    let rate = emission.and_then(|e| minmax(e, "rateOverTime")).map_or(0., |m| m.mean(t)).max(0.);
    let bursts: Vec<Burst> = emission
        .and_then(|e| e.array("m_Bursts"))
        .unwrap_or(&[])
        .iter()
        .filter_map(|b| match b {
            Value::Struct(b) => Some(Burst { time: f(b, "time").max(0.), count: minmax(b, "countCurve").map_or(f(b, "minCount"), |m| m.mean(0.)).round().clamp(0., 65_536.) as u32 }),
            _ => None,
        })
        .collect();
    let world_space = ps.int("moveWithTransform").unwrap_or(0) == 1;
    let mut movement = crysirror_vfx::EmitterMotion::default();
    if let Some(e) = emission.filter(|e| minmax(e,"rateOverDistance").is_some_and(|m| m.state()!=0 || m.mean(0.)>0.)) {
        movement.per_unit = Some(motion::axis(e,"rateOverDistance")?);
    }
    // Local particles already travel with their transform.
    if world_space && let Some(inherit) = module("InheritVelocityModule") {
        let factor = motion::axis(inherit, "m_Curve")?;
        match inherit.int("m_Mode").unwrap_or(0) {
            0 => movement.initial = Some(factor),
            1 => movement.current = Some(factor),
            mode => bail!("unsupported velocity inheritance mode {mode}"),
        }
    }
    let curve_over_time = |m: Option<MinMax<'_>>| m.is_some_and(|m| matches!(m.state(), 1 | 2));
    let time_dependent = ["startLifetime", "startSpeed", "startSize", "startRotation"].iter().any(|k| curve_over_time(minmax(init, k)))
        || init.fields("startColor").is_some_and(|g| matches!(g.int("minMaxState").unwrap_or(0), 1 | 3))
        || curve_over_time(emission.and_then(|e| minmax(e, "rateOverTime")));
    let delay = minmax(ps, "startDelay").map_or(0., |m| m.mean(0.)).clamp(0., 86_400.);
    let duration = f(ps, "lengthInSec").max(0.05);
    let looping = ps.bool("looping").unwrap_or(true);

    // Renderer.
    let r = renderer;
    let facing = match r.and_then(|r| r.int("m_RenderMode")).unwrap_or(0) {
        1 => FacingMode::Velocity,
        2 => FacingMode::Axis { axis: [0., 1., 0.] },
        0 => FacingMode::Camera,
        other => {
            notes.push(format!("render mode {other} drawn as camera billboards"));
            FacingMode::Camera
        }
    };
    let mut columns=1;
    let mut rows=1;
    let sheet = if let Some(uv) = module("UVModule") {
        if uv.int("mode").unwrap_or(0) != 0 {
            notes.push("sprite-list texture animation requires individual sprite rectangles".into());
            None
        } else {
            columns=uv.int("tilesX").unwrap_or(1).clamp(1,64) as u32;
            rows=uv.int("tilesY").unwrap_or(1).clamp(1,64) as u32;
            let row=match uv.int("animationType").unwrap_or(0) {
                0=>None,
                1 if uv.bool("randomRow").unwrap_or(false)=>Some(-1),
                1=>Some(uv.int("rowIndex").unwrap_or(0).clamp(0,rows as i64-1) as i32),
                ty=>bail!("unsupported grid animation type {ty}"),
            };
            Some(crysirror_vfx::SpriteSheet {
                phase:motion::axis(uv,"frameOverTime")?,
                start:motion::axis(uv,"startFrame")?,
                cycles:uv.float("cycles").unwrap_or(1.).max(0.) as f32,
                row,flip:[f(uv,"flipU"),f(uv,"flipV")],
            })
        }
    } else {None};
    let streamed = program.is_some();
    let mut program = program;
    if let (FacingMode::Velocity, Some(layout), Some(fields)) = (&facing, &mut program, r) {
        // A birth size cannot encode speed: forces change the world velocity
        // throughout the particle lifetime. Supply both factors to the draw.
        layout.velocity_stretch = Some([
            fields.float("m_LengthScale").unwrap_or(2.) as f32,
            fields.float("m_VelocityScale").unwrap_or(0.) as f32,
        ]);
        if fields.float("m_CameraVelocityScale").unwrap_or(0.) != 0. {
            notes.push("camera-relative billboard stretch is not converted".into());
        }
    }
    let animated = (sheet.is_some() || program.is_some()).then(||crysirror_vfx::SpriteCoverage::Animated(Box::new(crysirror_vfx::AnimatedSprite{seed,sheet,program})));
    let render = RenderSpec::Sprite { texture: None, columns, rows, frames:columns*rows, fps:0., soft_distance: if soft { 0.5 } else { 0. }, triplanar_coverage: animated, blend, facing };

    let capacity = init.int("maxNumParticles").unwrap_or(1000).clamp(1, 16_384) as u32;
    let max_life = lifetime[1].max(0.01);
    let needed = ((rate * max_life).ceil() as u32 + bursts.iter().map(|b| b.count).sum::<u32>()).max(1);
    let simulation_speed = f(ps, "simulationSpeed").clamp(0., 16.);
    let emitter_spec = EmitterSpec {
        id: "unity".into(),
        space: if world_space { SimulationSpace::World } else { SimulationSpace::Local },
        capacity: if material.is_none() || movement.per_unit.is_some(){capacity}else{capacity.min(needed.saturating_mul(2)).max(1)},
        motion: (movement!=Default::default()).then(|| Box::new(movement)),
        seed: seed.max(1),
        spawn: SpawnSpec { rate: rate.into(), bursts, duration, looping, delay, burst_looping: looping, auto_start: ps.bool("playOnAwake").unwrap_or(true) },
        initialize: InitSpec {
            shape: shape_spec,
            lifetime: [lifetime[0].max(0.01), max_life],
            speed: [speed[0], speed[1].max(speed[0])],
            direction: [0., 1., 0.].into(),
            spread_degrees: spread,
            radial,
            color: clamp_a(tinted(color_range.map_or([1.; 4], |c| c.0))),
            color_max: color_range.map(|c| clamp_a(tinted(c.1))),
            size: [start_size[0], start_size[0]],
            size_max: (start_size[1] > start_size[0]).then_some([start_size[1], start_size[1]]),
            rotation: [rotation[0], rotation[1].max(rotation[0])],
            ..Default::default()
        },
        update,
        render,
        ..Default::default()
    };
    let system = SystemSpec { emitters: vec![emitter_spec], warmup_seconds: if ps.bool("prewarm").unwrap_or(false) { duration.min(10.) } else { 0. }, time_scale: simulation_speed, ..Default::default() };
    Ok(ParticleImport { system, position: position.to_array(), rotation: frame.to_array(), texture: if streamed {None} else {material.and_then(|m| m.texture("_MainTex")).map(|t| t.texture)}, notes, time_dependent })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(time: f32, value: f32, slope: f32) -> Value {
        Value::Struct(Fields(vec![("time".into(), Value::Float(time.into())), ("value".into(), Value::Float(value.into())), ("inSlope".into(), Value::Float(slope.into())), ("outSlope".into(), Value::Float(slope.into()))]))
    }

    #[test]
    fn hermite_curve_and_steps() {
        let c = Fields(vec![("m_Curve".into(), Value::Array(vec![key(0., 0., 1.), key(1., 1., 1.)]))]);
        assert!((curve(&c, 0.5).unwrap() - 0.5).abs() < 1e-6);
        assert_eq!(curve(&c, -1.), Some(0.));
        assert_eq!(curve(&c, 2.), Some(1.));
        let step = Fields(vec![("m_Curve".into(), Value::Array(vec![key(0., 2., f32::INFINITY), key(1., 3., f32::INFINITY)]))]);
        assert_eq!(curve(&step, 0.5), Some(2.));
    }

    #[test]
    fn minmax_states() {
        let m = Fields(vec![("minMaxState".into(), Value::Int(3)), ("scalar".into(), Value::Float(4.)), ("minScalar".into(), Value::Float(2.))]);
        assert_eq!(MinMax(&m).range(0.), [2., 4.]);
        assert_eq!(MinMax(&m).mean(0.), 3.);
    }

    fn mm(state: i64, scalar: f64, min: f64) -> Value {
        Value::Struct(Fields(vec![("minMaxState".into(), Value::Int(state)), ("scalar".into(), Value::Float(scalar)), ("minScalar".into(), Value::Float(min))]))
    }

    fn module(enabled: bool, mut f: Vec<(&str, Value)>) -> Value {
        f.push(("enabled", Value::Bool(enabled)));
        Value::Struct(Fields(f.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
    }

    #[test]
    fn particle_program_preserves_raw_color_and_publishes_motion_and_sheet() {
        let fields = Fields(vec![
            ("moveWithTransform".into(), Value::Int(1)),
            ("InitialModule".into(), module(true, vec![("maxNumParticles", Value::Int(80))])),
            ("InheritVelocityModule".into(), module(true, vec![("m_Mode", Value::Int(1)), ("m_Curve", mm(0,0.25,0.))])),
            ("EmissionModule".into(), module(true, vec![("rateOverDistance",mm(0,5.,0.))])),
            ("UVModule".into(), module(true, vec![("tilesX",Value::Int(3)), ("tilesY",Value::Int(2)),
                ("cycles",Value::Float(2.)), ("frameOverTime",mm(0,0.25,0.))])),
        ]);
        let mut mat = UnityMaterial::default();
        mat.colors.insert("_TintColor".into(),[0.25,0.125,0.5,0.75]);
        let layout = crysirror_vfx::BillboardProgram {
            entity:2, channels:vec![crysirror_vfx::BillboardChannel::Position], mirror_x:true, velocity_stretch:None
        };
        let import = convert_pass(&fields,None,Mat4::IDENTITY,Some(&mat),3,0.,Some(layout.clone())).unwrap();
        assert!(import.notes.is_empty(),"{:?}",import.notes);
        import.system.validate().unwrap();
        let e=&import.system.emitters[0];
        assert_eq!(e.initialize.color,[1.;4]);
        assert_eq!(e.capacity,80);
        let movement=e.motion.as_ref().unwrap();
        assert_eq!(movement.per_unit.as_ref().unwrap().sample(0.,1,0,0),5.);
        assert_eq!(movement.current.as_ref().unwrap().sample(0.,1,0,0),0.25);
        let RenderSpec::Sprite{triplanar_coverage:Some(crysirror_vfx::SpriteCoverage::Animated(anim)),frames,..}=&e.render else {panic!("animated program")};
        assert_eq!(*frames,6);
        assert_eq!(anim.program.as_ref(),Some(&layout));
        assert_eq!(anim.sheet.as_ref().unwrap().cycles,2.);
        let renderer = Fields(vec![
            ("m_RenderMode".into(), Value::Int(1)),
            ("m_LengthScale".into(), Value::Float(3.)),
            ("m_VelocityScale".into(), Value::Float(0.4)),
        ]);
        let ps = Fields(vec![("InitialModule".into(), module(true, vec![
            ("startSize", mm(0, 2., 0.)), ("startLifetime", mm(0, 1., 0.)),
        ]))]);
        let stretched = convert_pass(&ps, Some(&renderer), Mat4::IDENTITY, Some(&mat), 3, 0., Some(layout)).unwrap();
        let emitter = &stretched.system.emitters[0];
        assert_eq!(emitter.initialize.size, [2., 2.]);
        let RenderSpec::Sprite { facing: FacingMode::Velocity, triplanar_coverage: Some(crysirror_vfx::SpriteCoverage::Animated(animation)), .. } = &emitter.render else {panic!("velocity stream")};
        assert_eq!(animation.program.as_ref().unwrap().velocity_stretch, Some([3., 0.4]));
    }

    #[test]
    fn packed_mono_fields_map_to_engine_ranges_and_modules() {
        let colors = Value::Struct(Fields(vec![
            ("minMaxState".into(), Value::Int(2)),
            ("minColor".into(), Value::Floats(vec![1., 0., 0., 1.])),
            ("maxColor".into(), Value::Floats(vec![0., 0., 1., 1.])),
        ]));
        let ps = Fields(vec![
            ("lengthInSec".into(), Value::Float(5.)),
            ("looping".into(), Value::Bool(true)),
            ("startDelay".into(), mm(0, 2., 0.)),
            ("InitialModule".into(), module(true, vec![("startLifetime", mm(0, 3., 0.)), ("startSpeed", mm(0, 1., 0.)), ("startSize", mm(3, 0.4, 0.2)), ("startColor", colors), ("maxNumParticles", Value::Int(100))])),
            ("ShapeModule".into(), module(true, vec![("type", Value::Int(0)), ("radius", Value::Struct(Fields(vec![("value".into(), Value::Float(2.))]))), ("m_Scale", Value::Floats(vec![1., 1., 1.]))])),
            ("EmissionModule".into(), module(true, vec![("rateOverTime", mm(0, 10., 0.))])),
            ("VelocityModule".into(), module(true, vec![("x", mm(0, 0., 0.)), ("y", mm(0, 1., 0.)), ("z", mm(0, 0., 0.)), ("inWorldSpace", Value::Int(1))])),
            ("ClampVelocityModule".into(), module(true, vec![("magnitude", mm(0, 4., 0.)), ("dampen", Value::Float(0.5))])),
        ]);
        let material = UnityMaterial { shader: "Custom/FX Add".into(), ..Default::default() };
        let import = convert(&ps, None, Mat4::IDENTITY, Some(&material), 7, 0.).unwrap();
        let e = &import.system.emitters[0];
        assert_eq!(e.spawn.delay, 2.);
        assert!(e.initialize.radial);
        assert_eq!(e.initialize.color, [1., 0., 0., 1.]);
        assert_eq!(e.initialize.color_max, Some([0., 0., 1., 1.]));
        assert_eq!(e.initialize.size, [0.2, 0.2]);
        assert!(e.initialize.size_max.is_some_and(|s| (s[0] - 0.4).abs() < 1e-6));
        assert!(e.update.iter().any(|m| matches!(m, Module::VelocityOverLife { field } if field.sample(0.5, 7, 1, 0.) == Vec3::Y)));
        assert!(e.update.iter().any(|m| matches!(m, Module::LimitSpeed { dampen, .. } if *dampen == 0.5)));
        assert!(matches!(e.render, RenderSpec::Sprite { blend: BlendMode::Additive, .. }));
        assert!(!import.time_dependent);
    }
}
