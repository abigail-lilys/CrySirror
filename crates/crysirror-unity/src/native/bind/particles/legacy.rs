// SPDX-License-Identifier: MPL-2.0
//! Legacy particles (Unity ≤ 2017.4): `EllipsoidParticleEmitter` /
//! `MeshParticleEmitter`, `ParticleAnimator` and `ParticleRenderer`.
//! Component properties live in the serialized fields. Each emitter keeps
//! its particles on the CPU in Unity's `Particle` form and is advanced to
//! the clock whenever it is presented or read: emission (rate or one-shot
//! burst over min/max emission), birth values, then the animator (energy,
//! force, random force, damping, rotation axes, size growth, five-key
//! colour animation, autodestruct). Presentation hands the list to the
//! shared VFX renderer as explicit particles.
//!
//! Approximations (no reference implementation available): the ellipsoid
//! extents are radii, random velocity/force/angular terms are uniform in
//! `[-v, v]`, damping is `damping^dt`, size growth `1 + sizeGrow·dt` per
//! step, rotation axes turn positions and velocities about the emitter by
//! `|axis|` radians per second, and tangent velocity uses the ellipsoid
//! normal frame. Particles move without an animator as well.
use super::{on, props};
use crate::managed::{self, Fields};
use crate::native::{Engine, R, Shared, host, math::f32_arg, world::Kind};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Quat, Vec3};
use props::P;

pub(crate) const ANIMATOR: i32 = 12;
pub(crate) const ELLIPSOID_EMITTER: i32 = 15;
pub(crate) const RENDERER: i32 = 26;
pub(crate) const MESH_EMITTER: i32 = 87;

const PE: &str = "UnityEngine.ParticleEmitter";
const PA: &str = "UnityEngine.ParticleAnimator";
const PR: &str = "UnityEngine.ParticleRenderer";

/// One particle in the emitter's simulation space (world when
/// `useWorldSpace`, else the emitter's local space). Degrees, as Unity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Particle {
    pub position: Vec3,
    pub velocity: Vec3,
    pub size: f32,
    pub rotation: f32,
    pub angular_velocity: f32,
    pub energy: f32,
    pub start_energy: f32,
    pub color: [f32; 4],
}

#[derive(Default)]
pub(crate) struct Emitter {
    pub particles: Vec<Particle>,
    time: Option<f64>,
    accumulated: f32,
    last_position: Option<Vec3>,
    rng: u32,
    /// A one-shot burst was emitted and has not died out yet.
    burst_live: bool,
    /// Particles existed since the last autodestruct check.
    had_particles: bool,
    cursor: usize,
    /// Bumped by every change of the particle list.
    pub revision: u64,
    pub uv_tiles: Option<Vec<[f32; 4]>>,
}

impl Emitter {
    fn new(id: i32) -> Self {
        Self { rng: (id as u32).wrapping_mul(0x9e37_79b9) | 1, ..Self::default() }
    }

    fn next(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }

    fn signed(&mut self, v: Vec3) -> Vec3 {
        Vec3::new(self.range(-v.x, v.x), self.range(-v.y, v.y), self.range(-v.z, v.z))
    }
}

fn num(f: &Fields, k: &str, d: f32) -> f32 {
    props::num(props::field(f, k)).map_or(d, |v| v as f32)
}

fn vec(f: &Fields, k: &str) -> Vec3 {
    props::floats(props::field(f, k), 3).map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[1], v[2]))
}

fn flag(f: &Fields, k: &str, d: bool) -> bool {
    num(f, k, f32::from(u8::from(d))) != 0.0
}

const ANIMATION_KEYS: [&str; 5] = ["colorAnimation[0]", "colorAnimation[1]", "colorAnimation[2]", "colorAnimation[3]", "colorAnimation[4]"];

fn color_keys(f: &Fields) -> [[f32; 4]; 5] {
    ANIMATION_KEYS.map(|k| props::floats(props::field(f, k), 4).map_or([1.0; 4], |c| [c[0], c[1], c[2], c[3]]))
}

/// The component of `class` on `id`'s GameObject with its fields and
/// enabled state.
fn sibling(e: &Engine, id: i32, class: i32) -> R<Option<(i32, Fields, bool)>> {
    let w = e.world()?;
    let go = w.owner(id)?;
    for &c in &w.go(go)?.components {
        if let Ok(o) = w.obj(c)
            && o.class == class
            && let Kind::Component(rc) = &o.kind
        {
            let enabled = rc.fields.bool("m_Enabled").unwrap_or(rc.enabled);
            return Ok(Some((c, rc.fields.clone(), enabled)));
        }
    }
    Ok(None)
}

pub(crate) fn is_emitter(class: i32) -> bool {
    matches!(class, ELLIPSOID_EMITTER | MESH_EMITTER)
}

/// Mesh points for a MeshParticleEmitter: (positions, normals, triangles).
type MeshPoints = (Vec<Vec3>, Vec<Vec3>, Vec<[u32; 3]>);

fn mesh_points(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<MeshPoints>> {
    let Some(mid) = props::object_id(e, vm, id, "m_Mesh")? else { return Ok(None) };
    let m = super::super::mesh::mesh(e, mid)?;
    let tris = m.submeshes.iter().flat_map(|s| s.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]])).collect();
    Ok(Some((m.positions.clone(), m.normals.clone(), tris)))
}

/// Birth of one particle in the simulation space.
#[allow(clippy::too_many_arguments)]
fn birth(em: &mut Emitter, f: &Fields, class: i32, mesh: Option<&MeshPoints>, world: Mat4, world_space: bool, emitter_velocity: Vec3) -> Particle {
    let (_, rot, _) = world.to_scale_rotation_translation();
    let mut local_pos = Vec3::ZERO;
    let mut local_vel = vec(f, "localVelocity");
    if class == MESH_EMITTER {
        if let Some((pos, normals, tris)) = mesh.filter(|m| !m.0.is_empty()) {
            let systematic = flag(f, "m_Systematic", false);
            let (p, n) = if flag(f, "m_InterpolateTriangles", false) && !tris.is_empty() {
                let t = if systematic { em.cursor % tris.len() } else { (em.next() * tris.len() as f32) as usize % tris.len() };
                em.cursor += 1;
                let [a, b, c] = tris[t].map(|i| i as usize);
                let (mut u, mut v) = (em.next(), em.next());
                if u + v > 1.0 {
                    (u, v) = (1.0 - u, 1.0 - v);
                }
                let at = |s: &[Vec3], i: usize| s.get(i).copied().unwrap_or(Vec3::ZERO);
                (at(pos, a) + (at(pos, b) - at(pos, a)) * u + (at(pos, c) - at(pos, a)) * v, (at(normals, a) + at(normals, b) + at(normals, c)).normalize_or_zero())
            } else {
                let i = if systematic { em.cursor % pos.len() } else { (em.next() * pos.len() as f32) as usize % pos.len() };
                em.cursor += 1;
                (pos[i], normals.get(i).copied().unwrap_or(Vec3::ZERO))
            };
            local_pos = p;
            local_vel += n * em.range(num(f, "m_MinNormalVelocity", 0.0), num(f, "m_MaxNormalVelocity", 0.0));
        }
    } else {
        // A point of the ellipsoid shell between the minimum range and 1.
        let extents = vec(f, "m_Ellipsoid");
        let min = num(f, "m_MinEmitterRange", 0.0).clamp(0.0, 1.0);
        let dir = loop {
            let d = Vec3::new(em.range(-1.0, 1.0), em.range(-1.0, 1.0), em.range(-1.0, 1.0));
            let l = d.length_squared();
            if l > 1e-6 && l <= 1.0 {
                break d / l.sqrt();
            }
        };
        let r = (min.powi(3) + em.next() * (1.0 - min.powi(3))).cbrt();
        local_pos = dir * r * extents;
        let tangent = vec(f, "tangentVelocity");
        if tangent != Vec3::ZERO {
            let n = (local_pos / extents.max(Vec3::splat(1e-6))).normalize_or_zero();
            let t1 = n.cross(if n.y.abs() < 0.99 { Vec3::Y } else { Vec3::X }).normalize_or_zero();
            let t2 = n.cross(t1);
            local_vel += t1 * tangent.x + t2 * tangent.y + n * tangent.z;
        }
    }
    let world_vel = vec(f, "worldVelocity");
    let rnd = em.signed(vec(f, "rndVelocity"));
    let inherited = emitter_velocity * num(f, "emitterVelocityScale", 0.05);
    let (position, velocity) = if world_space {
        (world.transform_point3(local_pos), rot * local_vel + world_vel + rnd + inherited)
    } else {
        let inv = rot.inverse();
        (local_pos, local_vel + inv * (world_vel + rnd + inherited))
    };
    let energy = em.range(num(f, "minEnergy", 3.0), num(f, "maxEnergy", 3.0)).max(0.0);
    let rnd_angular = num(f, "rndAngularVelocity", 0.0);
    Particle {
        position,
        velocity,
        size: em.range(num(f, "minSize", 0.1), num(f, "maxSize", 0.1)),
        rotation: if flag(f, "rndRotation", false) { em.range(0.0, 360.0) } else { 0.0 },
        angular_velocity: num(f, "angularVelocity", 0.0) + em.range(-rnd_angular, rnd_angular),
        energy,
        start_energy: energy,
        color: [1.0; 4],
    }
}

/// Advance emitter `id` to the clock (or by `explicit` seconds).
pub(crate) fn step(e: &Engine, vm: &mut Runtime, id: i32, explicit: Option<f32>) -> R<()> {
    let now = e.clock()?.time;
    let (class, f, enabled, world, go) = {
        let w = e.world()?;
        let o = w.obj(id)?;
        let Kind::Component(rc) = &o.kind else { return Err(host("ParticleEmitter is not a component")) };
        let go = w.owner(id)?;
        let enabled = rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) && w.active_in_hierarchy(go);
        (o.class, rc.fields.clone(), enabled, w.world_matrix(w.transform_of(go)?)?, go)
    };
    let dt = {
        let mut s = e.particles()?;
        let em = s.legacy.entry(id).or_insert_with(|| Emitter::new(id));
        let dt = match explicit {
            Some(dt) => dt.max(0.0),
            None => em.time.map_or(0.0, |t| (now - t).max(0.0) as f32),
        };
        if explicit.is_none() {
            em.time = Some(now);
        }
        dt
    };
    if dt <= 0.0 || !enabled {
        return Ok(());
    }
    let world_space = flag(&f, "Simulate in Worldspace?", true);
    let mesh = if class == MESH_EMITTER { mesh_points(e, vm, id)? } else { None };
    let animator = sibling(e, id, ANIMATOR)?.filter(|(_, _, on)| *on).map(|(_, f, _)| f);
    let origin = world.w_axis.truncate();
    let (_, rot, _) = world.to_scale_rotation_translation();

    let mut destroy = false;
    {
        let mut s = e.particles()?;
        let em = s.legacy.entry(id).or_insert_with(|| Emitter::new(id));
        let emitter_velocity = em.last_position.map_or(Vec3::ZERO, |p| (origin - p) / dt);
        em.last_position = Some(origin);

        // Age, integrate and animate the existing particles.
        let before = em.particles.len();
        let mut list = std::mem::take(&mut em.particles);
        list.retain_mut(|p| {
            p.energy -= dt;
            p.energy > 0.0
        });
        if let Some(a) = &animator {
            let to_sim = |v: Vec3| if world_space { v } else { rot.inverse() * v };
            let force = to_sim(vec(a, "force"));
            let rnd_force = vec(a, "rndForce");
            let damping = num(a, "damping", 1.0).clamp(0.0, 1.0).powf(dt);
            let grow = (1.0 + num(a, "sizeGrow", 0.0) * dt).max(0.0);
            let keys = flag(a, "Does Animate Color?", true).then(|| color_keys(a));
            // Rotation axes turn about the emitter origin.
            let mut turn = Quat::IDENTITY;
            for (axis, local) in [(vec(a, "worldRotationAxis"), false), (vec(a, "localRotationAxis"), true)] {
                let len = axis.length();
                if len > 0.0 {
                    let axis = if local == !world_space { axis } else if local { rot * axis } else { rot.inverse() * axis };
                    turn = Quat::from_axis_angle(axis / len, len * dt) * turn;
                }
            }
            let center = if world_space { origin } else { Vec3::ZERO };
            for p in &mut list {
                p.velocity += (force + to_sim(em.signed(rnd_force))) * dt;
                p.velocity *= damping;
                if turn != Quat::IDENTITY {
                    p.position = center + turn * (p.position - center);
                    p.velocity = turn * p.velocity;
                }
                p.size *= grow;
                if let Some(keys) = &keys {
                    let t = if p.start_energy > 0.0 { (1.0 - p.energy / p.start_energy).clamp(0.0, 1.0) } else { 1.0 } * 4.0;
                    let i = (t.floor() as usize).min(3);
                    let k = t - i as f32;
                    p.color = [0, 1, 2, 3].map(|c| keys[i][c] + (keys[i + 1][c] - keys[i][c]) * k);
                }
            }
        }
        for p in &mut list {
            p.position += p.velocity * dt;
            p.rotation += p.angular_velocity * dt;
        }

        // Emission.
        if flag(&f, "m_Emit", true) {
            let (lo, hi) = (num(&f, "minEmission", 50.0), num(&f, "maxEmission", 50.0));
            let count = if flag(&f, "m_OneShot", false) {
                if em.burst_live && !list.is_empty() {
                    0
                } else {
                    em.burst_live = true;
                    em.range(lo, hi).round().max(0.0) as usize
                }
            } else {
                em.accumulated += em.range(lo, hi).max(0.0) * dt;
                let n = em.accumulated.floor();
                em.accumulated -= n;
                n as usize
            };
            for _ in 0..count.min(16_384) {
                let mut p = birth(em, &f, class, mesh.as_ref(), world, world_space, emitter_velocity);
                // Spread births over the step.
                let back = em.next() * dt;
                p.energy -= back;
                p.position += p.velocity * back;
                if p.energy > 0.0 {
                    list.push(p);
                }
            }
        }
        if before != 0 || !list.is_empty() {
            em.revision += 1;
        }
        if !list.is_empty() {
            em.had_particles = true;
        } else if em.had_particles && animator.as_ref().is_some_and(|a| flag(a, "autodestruct", false)) {
            destroy = true;
        }
        em.particles = list;
    }
    if destroy {
        e.schedule()?.destroy.push((go, now));
    }
    Ok(())
}

/// Emit `count` particles now (`Emit(int)`).
fn emit_now(e: &Engine, vm: &mut Runtime, id: i32, count: usize) -> R<()> {
    step(e, vm, id, None)?;
    let (class, f, world) = {
        let w = e.world()?;
        let o = w.obj(id)?;
        let Kind::Component(rc) = &o.kind else { return Err(host("ParticleEmitter is not a component")) };
        (o.class, rc.fields.clone(), w.world_matrix(w.transform_of(w.owner(id)?)?)?)
    };
    let mesh = if class == MESH_EMITTER { mesh_points(e, vm, id)? } else { None };
    let world_space = flag(&f, "Simulate in Worldspace?", true);
    let mut s = e.particles()?;
    let em = s.legacy.entry(id).or_insert_with(|| Emitter::new(id));
    for _ in 0..count.min(16_384) {
        let p = birth(em, &f, class, mesh.as_ref(), world, world_space, Vec3::ZERO);
        em.particles.push(p);
    }
    em.revision += 1;
    Ok(())
}

fn with_emitter<T>(e: &Engine, id: i32, f: impl FnOnce(&mut Emitter) -> T) -> R<T> {
    let mut s = e.particles()?;
    Ok(f(s.legacy.entry(id).or_insert_with(|| Emitter::new(id))))
}

fn to_managed(e: &Engine, vm: &mut Runtime, p: &Particle) -> R<Value> {
    let position = e.layouts.new_vec3(vm, p.position)?;
    let velocity = e.layouts.new_vec3(vm, p.velocity)?;
    let color = e.layouts.make(vm, "UnityEngine.Color", &p.color)?;
    super::super::text::make_struct(e, vm, "UnityEngine.Particle", &[
        ("m_Position", position),
        ("m_Velocity", velocity),
        ("m_Size", Value::F32(p.size)),
        ("m_Rotation", Value::F32(p.rotation)),
        ("m_AngularVelocity", Value::F32(p.angular_velocity)),
        ("m_Energy", Value::F32(p.energy)),
        ("m_StartEnergy", Value::F32(p.start_energy)),
        ("m_Color", color),
    ])
}

fn from_managed(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Particle> {
    let get = |vm: &Runtime, n: &str| super::super::extras::get_field(vm, v, n);
    let pos = get(vm, "m_Position")?;
    let vel = get(vm, "m_Velocity")?;
    let col = get(vm, "m_Color")?;
    let c = e.layouts.read(vm, "UnityEngine.Color", &col)?;
    Ok(Particle {
        position: e.layouts.vec3(vm, &pos)?,
        velocity: e.layouts.vec3(vm, &vel)?,
        size: f32_arg(&get(vm, "m_Size")?)?,
        rotation: f32_arg(&get(vm, "m_Rotation")?)?,
        angular_velocity: f32_arg(&get(vm, "m_AngularVelocity")?)?,
        energy: f32_arg(&get(vm, "m_Energy")?)?,
        start_energy: f32_arg(&get(vm, "m_StartEnergy")?)?,
        color: [c[0], c[1], c[2], c[3]],
    })
}

/// UV rectangles of an `x`×`y` sheet, row-major from the top-left tile in
/// UV space (bottom-up rows).
fn uv_grid(x: i32, y: i32) -> Vec<[f32; 4]> {
    let (x, y) = (x.max(1), y.max(1));
    let (w, h) = (1.0 / x as f32, 1.0 / y as f32);
    (0..y).flat_map(|r| (0..x).map(move |c| [c as f32 * w, 1.0 - (r + 1) as f32 * h, w, h])).collect()
}

/// A frame of an emitter for presentation: particles in the VFX engine
/// frame (local to `transform` when not world-space) and its renderer.
pub(crate) struct Frame {
    pub particles: Vec<crysirror_vfx::Particle>,
    pub world_space: bool,
    /// Unity world matrix of the emitter.
    pub world: Mat4,
    pub renderer: i32,
    pub renderer_fields: Fields,
    pub mean_energy: f32,
}

// Unity 2.6.1 ParticleRenderer::Render (0x4de7cd..0x4de859).
// Each renderer has one set of curves. Sample them on presentation so
// rendering repeatedly never changes the emitter's source particles.
#[derive(Default)]
struct SpriteCurves {
    width: super::super::values::Curve,
    height: super::super::values::Curve,
    rotation: super::super::values::Curve,
}

impl SpriteCurves {
    fn read(f: &Fields) -> Self {
        let channel = |name| f.fields(name)
            .map(super::super::values::curve_from_fields).unwrap_or_default();
        Self {
            width: channel("m_WidthCurve"),
            height: channel("m_HeightCurve"),
            rotation: channel("m_RotationCurve"),
        }
    }

    fn sample(&self, p: &Particle) -> ([f32; 2], f32) {
        let t = if p.start_energy > 0. {
            (1. - p.energy / p.start_energy).clamp(0., 1.)
        } else {
            1.
        };
        let eval = |curve: &super::super::values::Curve, default| {
            if curve.keys.len() < 2 { default } else { curve.evaluate(t) }
        };
        let width = eval(&self.width, 1.);
        // With no independent height curve the renderer uses the width.
        let height = eval(&self.height, width);
        let rotation = p.rotation + eval(&self.rotation, 0.);
        ([width * p.size, height * p.size], -rotation.to_radians())
    }
}

#[test]
fn legacy_billboard_curves_sample_age_and_share_width() {
    use super::super::values::{Curve, Key};
    let linear = |end: f32| Curve {
        keys: vec![Key { out_tangent: end, ..Default::default() },
                   Key { time: 1., value: end, in_tangent: end, ..Default::default() }],
        ..Default::default()
    };
    let mut c = SpriteCurves {
        width: linear(4.), rotation: linear(90.), ..Default::default()
    };
    let p = Particle { size: 3., rotation: 15., energy: 2., start_energy: 4., ..Default::default() };
    assert_eq!(c.sample(&p).0, [6., 6.]);
    assert!((c.sample(&p).1 + std::f32::consts::FRAC_PI_3).abs() < 1e-5);
    c.height = linear(2.);
    assert_eq!(c.sample(&p).0, [6., 3.]);
    assert_eq!(c.sample(&Particle {energy: 0., ..p}).0, [12., 6.]);
    c.height.keys.truncate(1);
    assert_eq!(c.sample(&p).0, [6., 6.]);
    assert_eq!(SpriteCurves::default().sample(&p), ([3., 3.], -15f32.to_radians()));
}

/// Step emitter `id` and return its presentation, if it has an enabled
/// ParticleRenderer.
pub(crate) fn frame(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Frame>> {
    let Some((renderer, renderer_fields, true)) = sibling(e, id, RENDERER)? else { return Ok(None) };
    step(e, vm, id, None)?;
    let (f, world) = {
        let w = e.world()?;
        let Kind::Component(rc) = &w.obj(id)?.kind else { return Ok(None) };
        (rc.fields.clone(), w.world_matrix(w.transform_of(w.owner(id)?)?)?)
    };
    let world_space = flag(&f, "Simulate in Worldspace?", true);
    let (_, rot, pos) = world.to_scale_rotation_translation();
    let engine = Mat4::from_rotation_translation(Quat::from_array(crate::gltf::mirror_quat(rot.to_array())), Vec3::from(crate::gltf::mirror_point(pos.to_array())));
    let to_engine = |v: Vec3, point: bool| -> Vec3 {
        let mirror = |v: Vec3| Vec3::from(crate::gltf::mirror_point(v.to_array()));
        if world_space {
            return mirror(v);
        }
        let w = if point { world.transform_point3(v) } else { world.transform_vector3(v) };
        let inv = engine.inverse();
        if point { inv.transform_point3(mirror(w)) } else { inv.transform_vector3(mirror(w)) }
    };
    let s = e.particles()?;
    let Some(em) = s.legacy.get(&id) else { return Ok(None) };
    let lin = |c: f32| crate::particles::srgb_to_linear(c.clamp(0.0, 1.0));
    let curves = SpriteCurves::read(&renderer_fields);
    let particles = em
        .particles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (size, rotation) = curves.sample(p);
            crysirror_vfx::Particle {
            id: i as u64,
            position: to_engine(p.position, true).to_array(),
            previous_position: to_engine(p.position - p.velocity * (1.0 / 60.0), true).to_array(),
            velocity: to_engine(p.velocity, false).to_array(),
            age: (p.start_energy - p.energy).max(0.0),
            lifetime: p.start_energy.max(1e-3),
            color: [lin(p.color[0]), lin(p.color[1]), lin(p.color[2]), p.color[3].clamp(0.0, 1.0)],
            size,
            rotation,
            ribbon_id: 0,
            }
        })
        .collect::<Vec<_>>();
    let mean_energy = if em.particles.is_empty() { 1.0 } else { em.particles.iter().map(|p| p.start_energy).sum::<f32>() / em.particles.len() as f32 };
    Ok(Some(Frame { particles, world_space, world, renderer, renderer_fields, mean_energy }))
}

/// The VFX render spec of a ParticleRenderer: billboard facing by render
/// mode and the UV animation sheet over the mean particle energy.
pub(crate) fn render_mode(f: &Fields, mean_energy: f32) -> (crysirror_vfx::FacingMode, u32, u32, u32, f32) {
    use crysirror_vfx::FacingMode;
    let facing = match num(f, "m_StretchParticles", 0.0) as i32 {
        3 => FacingMode::Velocity,
        4 => FacingMode::Axis { axis: [0.0, 1.0, 0.0] },
        5 => FacingMode::Axis { axis: [1.0, 0.0, 0.0] },
        _ => FacingMode::Camera,
    };
    let columns = num(f, "UV Animation.x Tile", 1.0).clamp(1.0, 64.0) as u32;
    let rows = num(f, "UV Animation.y Tile", 1.0).clamp(1.0, 64.0) as u32;
    let frames = columns * rows;
    let cycles = num(f, "UV Animation.cycles", 1.0).max(0.0);
    let fps = if frames > 1 { frames as f32 * cycles / mean_energy.max(0.01) } else { 0.0 };
    (facing, columns, rows, frames, fps)
}

/// Add one particle: `values` are position, velocity and colour,
/// `scalars` size, energy, rotation and angular velocity.
fn emit_one(e: &Engine, vm: &mut Runtime, id: i32, values: [&Value; 3], scalars: [f32; 4]) -> R<()> {
    step(e, vm, id, None)?;
    let c = e.layouts.read(vm, "UnityEngine.Color", values[2])?;
    let [size, energy, rotation, angular_velocity] = scalars;
    let p = Particle {
        position: e.layouts.vec3(vm, values[0])?,
        velocity: e.layouts.vec3(vm, values[1])?,
        size,
        rotation,
        angular_velocity,
        energy,
        start_energy: energy,
        color: [c[0], c[1], c[2], c[3]],
    };
    with_emitter(e, id, |em| {
        em.particles.push(p);
        em.revision += 1;
    })?;
    Ok(())
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    props::table(vm, e, PE, &[
        ("emit", "m_Emit", P::Bool(true)),
        ("minSize", "minSize", P::Float(0.1)),
        ("maxSize", "maxSize", P::Float(0.1)),
        ("minEnergy", "minEnergy", P::Float(3.0)),
        ("maxEnergy", "maxEnergy", P::Float(3.0)),
        ("minEmission", "minEmission", P::Float(50.0)),
        ("maxEmission", "maxEmission", P::Float(50.0)),
        ("emitterVelocityScale", "emitterVelocityScale", P::Float(0.05)),
        ("worldVelocity", "worldVelocity", P::Vec3([0.0; 3])),
        ("localVelocity", "localVelocity", P::Vec3([0.0; 3])),
        ("rndVelocity", "rndVelocity", P::Vec3([0.0; 3])),
        ("useWorldSpace", "Simulate in Worldspace?", P::Bool(true)),
        ("rndRotation", "rndRotation", P::Bool(false)),
        ("angularVelocity", "angularVelocity", P::Float(0.0)),
        ("rndAngularVelocity", "rndAngularVelocity", P::Float(0.0)),
        ("enabled", "m_Enabled", P::Bool(true)),
    ]);
    on(vm, e, PE, &["get_particleCount"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        step(e, vm, id, None)?;
        Ok(Some(Value::I32(with_emitter(e, id, |em| em.particles.len())? as i32)))
    });
    on(vm, e, PE, &["get_particles"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        step(e, vm, id, None)?;
        let list = with_emitter(e, id, |em| em.particles.clone())?;
        let ty = e.layouts.get(vm, "UnityEngine.Particle")?.ty;
        let mut items = Vec::with_capacity(list.len());
        for p in &list {
            items.push(to_managed(e, vm, p)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, PE, &["set_particles"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut list = Vec::with_capacity(items.len());
        for v in &items {
            let p = from_managed(e, vm, v)?;
            // Particles with no energy left are removed, as in Unity.
            if p.energy > 0.0 {
                list.push(p);
            }
        }
        with_emitter(e, id, |em| {
            em.particles = list;
            em.revision += 1;
        })?;
        Ok(None)
    });
    on(vm, e, PE, &["INTERNAL_CALL_ClearParticles"], 1, true, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        with_emitter(e, id, |em| {
            em.particles.clear();
            em.burst_live = false;
            em.revision += 1;
        })?;
        Ok(None)
    });
    on(vm, e, PE, &["Emit2"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        emit_now(e, vm, id, a[1].as_i32()?.max(0) as usize)?;
        Ok(None)
    });
    on(vm, e, PE, &["Emit3"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let args = crate::native::math::deref(vm, &a[1])?;
        let get = |vm: &Runtime, n: &str| super::super::extras::get_field(vm, &args, n);
        let scalars = [f32_arg(&get(vm, "size")?)?, f32_arg(&get(vm, "energy")?)?, f32_arg(&get(vm, "rotation")?)?, f32_arg(&get(vm, "angularVelocity")?)?];
        let (pos, vel, col) = (get(vm, "pos")?, get(vm, "velocity")?, get(vm, "color")?);
        emit_one(e, vm, id, [&pos, &vel, &col], scalars)?;
        Ok(None)
    });
    // Through 2.6 particles have no rotation and the operands are passed
    // by value: position, velocity, size, energy, colour.
    on(vm, e, PE, &["Emit3"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        emit_one(e, vm, id, [&a[1], &a[2], &a[5]], [f32_arg(&a[3])?, f32_arg(&a[4])?, 0.0, 0.0])?;
        Ok(None)
    });
    on(vm, e, PE, &["Simulate"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        step(e, vm, id, Some(f32_arg(&a[1])?))?;
        Ok(None)
    });

    props::table(vm, e, PA, &[
        ("doesAnimateColor", "Does Animate Color?", P::Bool(true)),
        ("worldRotationAxis", "worldRotationAxis", P::Vec3([0.0; 3])),
        ("localRotationAxis", "localRotationAxis", P::Vec3([0.0; 3])),
        ("sizeGrow", "sizeGrow", P::Float(0.0)),
        ("rndForce", "rndForce", P::Vec3([0.0; 3])),
        ("force", "force", P::Vec3([0.0; 3])),
        ("damping", "damping", P::Float(1.0)),
        ("autodestruct", "autodestruct", P::Bool(false)),
    ]);
    on(vm, e, PA, &["get_colorAnimation"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let ty = e.layouts.get(vm, "UnityEngine.Color")?.ty;
        let mut items = Vec::new();
        for c in color_keys(&f) {
            items.push(e.layouts.make(vm, "UnityEngine.Color", &c)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, PA, &["set_colorAnimation"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        if items.len() != 5 {
            return Err(host("ParticleAnimator.colorAnimation needs 5 colours"));
        }
        let mut colors = Vec::new();
        for v in &items {
            colors.push(e.layouts.read(vm, "UnityEngine.Color", v)?);
        }
        props::update_fields(e, id, |f| {
            for (k, c) in ANIMATION_KEYS.iter().zip(colors) {
                props::set_field(f, k, managed::Value::Floats(c));
            }
        })?;
        Ok(None)
    });

    props::table(vm, e, PR, &[
        ("cameraVelocityScale", "m_CameraVelocityScale", P::Float(0.0)),
        ("particleRenderMode", "m_StretchParticles", P::Int(0)),
        ("lengthScale", "m_LengthScale", P::Float(2.0)),
        ("velocityScale", "m_VelocityScale", P::Float(0.0)),
        ("maxParticleSize", "m_MaxParticleSize", P::Float(0.25)),
        ("uvAnimationXTile", "UV Animation.x Tile", P::Int(1)),
        ("uvAnimationYTile", "UV Animation.y Tile", P::Int(1)),
        ("uvAnimationCycles", "UV Animation.cycles", P::Float(1.0)),
    ]);
    on(vm, e, PR, &["get_uvTiles"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let stored = with_emitter(e, id, |em| em.uv_tiles.clone())?;
        let tiles = match stored {
            Some(t) => t,
            None => {
                let (f, _) = props::component_fields(e, id)?;
                uv_grid(num(&f, "UV Animation.x Tile", 1.0) as i32, num(&f, "UV Animation.y Tile", 1.0) as i32)
            }
        };
        let ty = e.layouts.get(vm, "UnityEngine.Rect")?.ty;
        let mut items = Vec::new();
        for r in tiles {
            items.push(e.layouts.make(vm, "UnityEngine.Rect", &r)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, items)?)))
    });
    on(vm, e, PR, &["set_uvTiles"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut tiles = Vec::new();
        for v in &items {
            let r = e.layouts.read(vm, "UnityEngine.Rect", v)?;
            tiles.push([r[0], r[1], r[2], r[3]]);
        }
        // Custom tiles are kept for scripts; drawing uses the x/y grid.
        with_emitter(e, id, |em| em.uv_tiles = (!items.is_empty()).then_some(tiles))?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uv_grid_rows_from_top() {
        let g = uv_grid(2, 2);
        assert_eq!(g[0], [0.0, 0.5, 0.5, 0.5]);
        assert_eq!(g[3], [0.5, 0.0, 0.5, 0.5]);
    }

    #[test]
    fn ellipsoid_births_inside_extents() {
        let mut em = Emitter::new(7);
        let f = Fields(vec![
            ("m_Ellipsoid".into(), managed::Value::Floats(vec![2.0, 1.0, 1.0])),
            ("m_MinEmitterRange".into(), managed::Value::Float(0.5)),
            ("minEnergy".into(), managed::Value::Float(1.0)),
            ("maxEnergy".into(), managed::Value::Float(2.0)),
            ("worldVelocity".into(), managed::Value::Floats(vec![0.0, 1.0, 0.0])),
        ]);
        for _ in 0..200 {
            let p = birth(&mut em, &f, ELLIPSOID_EMITTER, None, Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)), true, Vec3::ZERO);
            let local = p.position - Vec3::new(10.0, 0.0, 0.0);
            let r = (local / Vec3::new(2.0, 1.0, 1.0)).length();
            assert!((0.5 - 1e-4..=1.0 + 1e-4).contains(&r), "{r}");
            assert!((1.0..=2.0).contains(&p.energy));
            assert_eq!(p.velocity, Vec3::Y);
        }
    }
}
