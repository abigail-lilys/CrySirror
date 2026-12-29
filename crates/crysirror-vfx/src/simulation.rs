// SPDX-License-Identifier: MPL-2.0
//! Deterministic fixed-step CPU oracle and engine-owned particle frames.
use crate::drifting_atlas::{CompiledDriftingAtlas, DriftingAtlasState};
use crate::falling_atlas::{
    CompiledFallingAtlas, FallingAtlasState, SequenceExchange, SequenceRng, SimulationClock,
    SystemSequenceState,
};
use crate::orbit_atlas::{CompiledOrbitAtlas, OrbitAtlasState};
use crate::*;
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
/// Device-independent particle attributes; size is full world width/height.
pub struct Particle {
    pub id: u64,
    pub position: [f32; 3],
    pub previous_position: [f32; 3],
    pub velocity: [f32; 3],
    pub age: f32,
    pub lifetime: f32,
    pub color: [f32; 4],
    pub size: [f32; 2],
    pub rotation: f32,
    pub ribbon_id: u32,
}
#[derive(Clone, Debug, PartialEq)]
/// One client-authorized authored system at an immutable affine transform.
pub struct SystemInstance {
    pub key: u64,
    pub client: u32,
    pub transform: [[f32; 4]; 4],
    pub spec: SystemSpec,
}
#[derive(Clone, Debug, PartialEq)]
/// Immutable CPU particle snapshot. The renderer owns all device resources.
pub struct EmitterFrame {
    pub draw_stage:crate::ParticleDrawStage,
    pub root_priority:Option<crate::ParticleRootPriority>,
    pub system_key: u64,
    pub key: u64,
    pub client: u32,
    pub emitter_id: String,
    pub transform: [[f32; 4]; 4],
    pub space: SimulationSpace,
    pub render: RenderSpec,
    pub particles: Arc<[Particle]>,
    /// Optional client-scoped CPU screen-layer publication declaration.
    pub screen: Option<crate::screen::ScreenSpriteTarget>,
    /// Explicit normalized atlas UV rectangles, in particle snapshot order.
    pub screen_uvs: Option<Arc<[[f32; 4]]>>,
}
#[derive(Clone, Debug, PartialEq)]
/// One fixed-clock GPU command, retaining historical parameters and transform.
pub struct TickSpawn {
    pub tick: u64,
    pub count: u32,
    pub first_id: u64,
    pub seed: u32,
    pub dt: f32,
    pub time: f32,
    pub transform: [[f32; 4]; 4],
    pub parameters: ParameterMap,
}
#[derive(Clone, Debug, PartialEq)]
/// GPU execution plan and submitted-progress receipt for one emitter lifetime.
pub struct GpuEmitterFrame {
    pub system_key: u64,
    pub key: u64,
    pub client: u32,
    pub generation: u64,
    pub emitter: CompiledEmitter,
    pub transform: [[f32; 4]; 4],
    pub steps: Vec<TickSpawn>,
    pub tick: u64,
    pub progress: GpuProgress,
}
/// Submission receipt, never project/save state or a device pointer. The owner
/// uses it to release only commands actually submitted by a renderer.
#[derive(Clone, Debug, Default)]
pub struct GpuProgress(Arc<AtomicU64>);
impl PartialEq for GpuProgress {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl GpuProgress {
    pub fn submitted_tick(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
    pub fn mark_submitted(&self, tick: u64) {
        self.0.fetch_max(tick, Ordering::Release);
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
/// Client-scoped CPU event with world-space coordinates and logical identities.
pub struct ParticleEvent {
    pub client: u32,
    pub system_key: u64,
    pub key: u64,
    pub emitter_id: String,
    pub particle_id: u64,
    pub kind: EventKind,
    /// Event coordinates are always world space, even for local simulations.
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub tick: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
/// Bounded simulation diagnostics; GPU live counts are reported by its executor.
pub struct VfxStats {
    pub systems: usize,
    pub emitters: usize,
    pub reserved_particles: usize,
    pub live_particles: usize,
    pub spawned: u64,
    pub dropped_spawns: u64,
    pub events: usize,
    pub dropped_events: u64,
    pub simulated_ticks: u64,
    pub pending_seconds: f64,
    pub gpu_history_dropped: u64,
}
#[derive(Clone, Debug, Default, PartialEq)]
/// Published immutable CPU particle and GPU command resources for one owner result.
pub struct FrameSnapshot {
    /// Shared sequence state acknowledged by this completed CPU result.
    pub sequence_states: Vec<SystemSequenceState>,
    pub emitters: Vec<EmitterFrame>,
    pub gpu_emitters: Vec<GpuEmitterFrame>,
    pub events: Vec<ParticleEvent>,
    pub stats: VfxStats,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
/// Strict reservation and queue limits checked before new particle pools allocate.
pub struct WorldBudget {
    pub max_particles: usize,
    pub max_emitters: usize,
    pub max_systems: usize,
    pub max_events: usize,
    pub max_pending_seconds: f64,
}
impl Default for WorldBudget {
    fn default() -> Self {
        Self {
            max_particles: 200_000,
            max_emitters: 256,
            max_systems: 128,
            max_events: 4096,
            max_pending_seconds: 60.,
        }
    }
}
impl WorldBudget {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=2_000_000).contains(&self.max_particles)
                && (1..=4096).contains(&self.max_emitters)
                && (1..=1024).contains(&self.max_systems)
                && (1..=65536).contains(&self.max_events)
                && self.max_pending_seconds.is_finite()
                && (0.0..=86400.).contains(&self.max_pending_seconds),
            "VFX world budget limits"
        );
        Ok(())
    }
}

/// Pure integer random oracle; dimensions are independent of allocation order.
pub fn random_u32(seed: u32, id: u64, dimension: u32) -> u32 {
    let mut x = seed
        ^ (id as u32).wrapping_mul(747796405)
        ^ ((id >> 32) as u32).wrapping_mul(2891336453)
        ^ dimension.wrapping_mul(277803737);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277803737);
    (x >> 22) ^ x
}
pub fn random_f32(seed: u32, id: u64, dimension: u32) -> f32 {
    (random_u32(seed, id, dimension) >> 8) as f32 / 16777216.
}
pub fn sample_shape(shape: &SpawnShape, seed: u32, id: u64) -> [f32; 3] {
    let a = random_f32(seed, id, 4);
    let b = random_f32(seed, id, 5);
    let c = random_f32(seed, id, 6);
    let out = match shape {
        SpawnShape::Point => Vec3::ZERO,
        SpawnShape::ScheduledBoxes { births } => {
            if let Some(k)=births.get(id as usize).or_else(||births.last()) {
                Vec3::from_array(k.offset)+Vec3::from_array(k.half_extent)*Vec3::new(2.*a-1.,2.*b-1.,2.*c-1.)
            } else { Vec3::ZERO }
        }
        SpawnShape::Sphere { radius, surface } => {
            let y = 1. - 2. * a;
            let r = (1. - y * y).max(0.).sqrt();
            let phi = std::f32::consts::TAU * b;
            let length = radius * if *surface { 1. } else { c.cbrt() };
            Vec3::new(r * phi.cos(), y, r * phi.sin()) * length
        }
        SpawnShape::Box { half_extent } => {
            Vec3::from_array(*half_extent) * Vec3::new(2. * a - 1., 2. * b - 1., 2. * c - 1.)
        }
        SpawnShape::Cone { radius, height } => {
            let y = height * a.cbrt();
            let r = radius * if *height > 0. { y / height } else { 1. } * b.sqrt();
            let phi = std::f32::consts::TAU * c;
            Vec3::new(r * phi.cos(), y, r * phi.sin())
        }
        SpawnShape::Line { end } => Vec3::from_array(*end) * a,
    };
    out.to_array()
}
/// Birth dimensions: life 0, speed 1, cone 2/3, shape 4/5/6, rotation 7.
/// Local-store shape/launch kernel translated from real volume births.
pub fn sample_volume_motion(m:&VolumeMotion,extent:Vec3,mut state:u16)->(Vec3,Vec3){
    let mut random=||{let a=f32::from(state)/65536.;state=state.wrapping_mul(25173).wrapping_add(13849);a};
    let u=random();let v=random();let w=random();
    let local=match m.shape{
        VolumeProfile::Cylinder=>{let (ss,cc)=(u*std::f32::consts::TAU).sin_cos();Vec3::new(v*cc,2.*w-1.,v*ss)}
        VolumeProfile::Ball=>{let (ss,cc)=(u*m.sweep).sin_cos();let(s,c)=(std::f32::consts::PI*(v-0.5)).sin_cos();w*Vec3::new(c*cc,s,c*ss)}
    };
    let rotation=Quat::from_array(m.rotation);let pos=rotation*(extent*local);
    let mut term=|n:f32|if n==0.{0.}else{n+(random()-0.5)*m.jitter};
    let speed=Vec3::from_array(m.direction)*term(m.directional) + pos.normalize_or_zero()*term(m.radial)
        + Vec3::new(pos.x,0.,pos.z).normalize_or_zero()*term(m.horizontal) + Vec3::Y*term(m.upward);
    (pos,rotation*speed)
}
pub fn spawn_particle(
    emitter: &CompiledEmitter,
    id: u64,
    transform: [[f32; 4]; 4],
) -> Result<Particle> {
    let s = &emitter.spec;
    let p = &emitter.parameters;
    let init = &s.initialize;
    let child=s.render.density_children().and_then(|c|c.get(id as usize));
    let life=child.map_or_else(||init.lifetime[0]+(init.lifetime[1]-init.lifetime[0])*random_f32(s.seed,id,0),|c|c.lifetime);
    let speed = init.speed[0] + (init.speed[1] - init.speed[0]) * random_f32(s.seed, id, 1);
    let cosine = 1. - random_f32(s.seed, id, 2) * (1. - init.spread_degrees.to_radians().cos());
    let sine = (1. - cosine * cosine).max(0.).sqrt();
    let phi = std::f32::consts::TAU * random_f32(s.seed, id, 3);
    let axis = Vec3::from_array(init.direction.resolve(p)?).normalize();
    let direction = Quat::from_rotation_arc(Vec3::Y, axis)
        * Vec3::new(sine * phi.cos(), cosine, sine * phi.sin());
    let mut position = Vec3::from_array(sample_shape(&init.shape, s.seed, id));
    let direction = if init.radial && position.length_squared() > 1e-12 { position.normalize() } else { direction };
    let mut velocity = direction * speed;
    if let Some(m)=&init.volume_motion {
        if let SpawnShape::ScheduledBoxes{births}=&init.shape
            && let Some(k)=births.get(id as usize).or_else(||births.last()){
            let (offset,vel)=sample_volume_motion(m,Vec3::from_array(k.half_extent)*2.,random_u32(s.seed,id,29) as u16);
            position=Vec3::from_array(k.offset)+offset;
            velocity=vel;
        }
    }
    if s.space == SimulationSpace::World {
        let matrix = Mat4::from_cols_array_2d(&transform);
        position = matrix.transform_point3(position);
        velocity = if init.volume_motion.is_some(){matrix.transform_vector3(velocity)}
            else{matrix.transform_vector3(direction).normalize_or(Vec3::Y)*speed};
    }
    let (color,size)=child.map_or_else(||(birth_color(emitter,id),birth_size(emitter,id)),|c|{
        let [r,g,b,a,x,y,..]=c.samples[0];([r,g,b,a],[x,y])
    });
    Ok(Particle {
        id,
        position: position.to_array(),
        previous_position: position.to_array(),
        velocity: velocity.to_array(),
        age: 0.,
        lifetime: life,
        color,
        size,
        rotation: init.rotation[0]
            + (init.rotation[1] - init.rotation[0]) * random_f32(s.seed, id, 7),
        ribbon_id: init.ribbon_id,
    })
}
fn birth_color(emitter: &CompiledEmitter, id: u64) -> [f32; 4] {
    let s = &emitter.spec;
    let init = &s.initialize;
    let p = &emitter.parameters;
    let color = init
        .color_parameter
        .as_ref()
        .and_then(|n| p.get(n))
        .and_then(|p| {
            if let ParameterValue::Color(v) = p {
                Some(*v)
            } else {
                None
            }
        })
        .unwrap_or(init.color);
    match init.color_max {
        Some(b) => {
            let t = random_f32(s.seed, id, 9);
            std::array::from_fn(|i| color[i] + (b[i] - color[i]) * t)
        }
        None => color,
    }
}
fn birth_size(emitter: &CompiledEmitter, id: u64) -> [f32; 2] {
    let s = &emitter.spec;
    let init = &s.initialize;
    let p = &emitter.parameters;
    let size = init
        .size_parameter
        .as_ref()
        .and_then(|n| p.get(n))
        .and_then(|p| {
            if let ParameterValue::Vector(v) = p {
                Some([v[0], v[1]])
            } else {
                None
            }
        })
        .unwrap_or(init.size);
    match init.size_max {
        Some(b) => {
            let t = random_f32(s.seed, id, 10);
            [size[0] + (b[0] - size[0]) * t, size[1] + (b[1] - size[1]) * t]
        }
        None => size,
    }
}
/// One simulation tick: ordered forces, integration, then ordered responses and
/// attributes. Newborn particles take this same tick; dead slots free next tick.
pub fn update_particle(
    particle: &mut Particle,
    emitter: &CompiledEmitter,
    transform: [[f32; 4]; 4],
    dt: f32,
    time: f32,
) -> Result<(bool, bool)> {
    // Direct step callers use the authored initialization. CpuWorld retains the
    // actual birth size and color even if parameters are subsequently animated.
    update_particle_with_birth(particle, None, None, emitter, transform, dt, time, Vec3::ZERO)
}

fn update_particle_with_birth(
    particle: &mut Particle, retained_birth_size: Option<[f32; 2]>, retained_color: Option<[f32; 4]>, emitter: &CompiledEmitter,
    transform: [[f32; 4]; 4], dt: f32, time: f32, emitter_velocity: Vec3,
) -> Result<(bool, bool)> {
    ensure!(
        dt.is_finite() && (0.0..=1.).contains(&dt) && time.is_finite(),
        "invalid VFX update clock"
    );
    if dt == 0. {
        return Ok((particle.age < particle.lifetime, false));
    }
    let mut p = Vec3::from_array(particle.position);
    let mut v = Vec3::from_array(particle.velocity);
    particle.previous_position = particle.position;
    let origin = if emitter.spec.space == SimulationSpace::World {
        Mat4::from_cols_array_2d(&transform).w_axis.truncate()
    } else {
        Vec3::ZERO
    };
    for module in &emitter.spec.update {
        match module {
            Module::Acceleration { value } => {
                v += Vec3::from_array(value.resolve(&emitter.parameters)?) * dt
            }
            Module::Drag { coefficient } => {
                v *= (-coefficient.resolve(&emitter.parameters)? * dt).exp()
            }
            Module::CurlNoise {
                strength,
                frequency,
            } => {
                let f = frequency.resolve(&emitter.parameters)?;
                let a = strength.resolve(&emitter.parameters)?;
                let phase = random_f32(emitter.spec.seed, particle.id, 8) * std::f32::consts::TAU;
                v += Vec3::new(
                    -(p.z * f + time * 1.37 + phase).cos(),
                    -(p.x * f + time * 0.73 + phase).cos(),
                    -(p.y * f + time + phase).cos(),
                ) * (f * a * dt);
            }
            Module::Attractor {
                point,
                strength,
                radius,
            } => {
                let delta = Vec3::from_array(point.resolve(&emitter.parameters)?) - p;
                let distance = delta.length();
                let r = radius.resolve(&emitter.parameters)?;
                if distance < r && distance > 1e-6 {
                    v += delta / distance
                        * strength.resolve(&emitter.parameters)?
                        * (1. - distance / r).powi(2)
                        * dt;
                }
            }
            Module::Orbit { axis, speed } => {
                let q = Quat::from_axis_angle(
                    Vec3::from_array(axis.resolve(&emitter.parameters)?).normalize(),
                    speed.resolve(&emitter.parameters)? * dt,
                );
                p = origin + q * (p - origin);
                v = q * v;
            }
            Module::RotateOverLife { speed } => {
                let age = ((particle.age + dt * 0.5) / particle.lifetime).clamp(0., 1.);
                particle.rotation += speed.sample(age, emitter.spec.seed, particle.id, 45) * dt;
            }
            Module::Rotate { radians_per_second } => {
                particle.rotation += radians_per_second.resolve(&emitter.parameters)? * dt
            }
            Module::VelocityOverLife { field } | Module::AccelerationOverLife { field } => {
                let age = ((particle.age + 0.5 * dt) / particle.lifetime).clamp(0., 1.);
                let mut motion = field.sample(age, emitter.spec.seed, particle.id, time);
                if field.space != emitter.spec.space {
                    let (_, rotation, _) = Mat4::from_cols_array_2d(&transform).to_scale_rotation_translation();
                    motion = if field.space == SimulationSpace::Local {
                        rotation * motion
                    } else {
                        rotation.inverse() * motion
                    };
                }
                if matches!(module, Module::AccelerationOverLife { .. }) {
                    v += motion * dt;
                } else {
                    p += motion * dt;
                }
            }
            Module::Velocity { value } => {
                p += Vec3::from_array(value.resolve(&emitter.parameters)?) * dt
            }
            Module::LimitSpeed { max, dampen } => {
                let limit = max.resolve(&emitter.parameters)?;
                let speed = v.length();
                if speed > limit && speed > 1e-12 {
                    v *= (speed - (speed - limit) * dampen) / speed;
                }
            }
            _ => {}
        }
    }
    if emitter.spec.space == SimulationSpace::World
        && let Some(curve) = emitter.spec.motion.as_ref().and_then(|m|m.current.as_ref())
    {
        p += emitter_velocity * (dt * curve.sample(particle.age / particle.lifetime, emitter.spec.seed, particle.id, 49));
    }
    p += v * dt;
    let mut collision = false;
    let mut killed = false;
    let age = particle.age + dt;
    let normalized = (age / particle.lifetime).clamp(0., 1.);
    for module in &emitter.spec.update {
        match module {
            Module::TintOverLife { first, second, random_time } => {
                let time = if *random_time { random_f32(emitter.spec.seed, particle.id, 46) } else { normalized };
                let low = first.sample(time);
                let color = if let Some(second) = second {
                    let high = second.sample(time);
                    let mix = random_f32(emitter.spec.seed, particle.id, 47);
                    std::array::from_fn(|i| low[i] + (high[i] - low[i]) * mix)
                } else { low };
                let birth = retained_color.unwrap_or_else(|| birth_color(emitter, particle.id));
                particle.color = std::array::from_fn(|i| birth[i] * color[i]);
            }
            Module::ColorOverLife { curve } => particle.color = curve.sample(normalized),
            Module::SizeOverLife { curve } => particle.size = curve.sample(normalized),
            Module::ScaleBirthSizeOverLife { x, y } => {
                let birth_size = retained_birth_size.unwrap_or_else(|| birth_size(emitter, particle.id));
                let scale = x.sample(normalized, emitter.spec.seed, particle.id, 43);
                let height = y.as_ref().map_or(scale, |axis| axis.sample(normalized, emitter.spec.seed, particle.id, 44));
                particle.size = [birth_size[0] * scale.max(0.), birth_size[1] * height.max(0.)];
            }
            Module::CollisionPlane {
                normal,
                offset,
                restitution,
                friction,
                kill,
            } => {
                let n = Vec3::from_array(normal.resolve(&emitter.parameters)?).normalize();
                let depth = offset.resolve(&emitter.parameters)? - n.dot(p);
                if depth > 0. {
                    collision = true;
                    p += n * depth;
                    let vn = v.dot(n);
                    if vn < 0. {
                        v = (v - n * vn) * (1. - friction) - n * vn * *restitution;
                    }
                    killed |= *kill;
                }
            }
            Module::CollisionSphere {
                center,
                radius,
                restitution,
                kill,
            } => {
                let center = Vec3::from_array(center.resolve(&emitter.parameters)?);
                let r = radius.resolve(&emitter.parameters)?;
                let delta = p - center;
                if delta.length_squared() < r * r {
                    collision = true;
                    let n = delta.normalize_or(Vec3::Y);
                    p = center + n * r;
                    let vn = v.dot(n);
                    if vn < 0. {
                        v -= n * vn * (1. + restitution);
                    }
                    killed |= *kill;
                }
            }
            _ => {}
        }
    }
    if let Some(c)=emitter.spec.render.density_children().and_then(|v|v.get(particle.id as usize)){
        let [r,g,b,a,x,y,..]=c.at(age);particle.color=[r,g,b,a];particle.size=[x,y];
    }
    particle.age = age;
    particle.position = p.to_array();
    particle.velocity = v.to_array();
    ensure!(
        p.is_finite() && v.is_finite() && particle.rotation.is_finite(),
        "nonfinite VFX particle after update"
    );
    Ok((!killed && age < particle.lifetime, collision))
}

#[derive(Clone, Debug)]
struct EmitterState {
    drifting: Option<CompiledDriftingAtlas>,
    drifting_states: Vec<Option<DriftingAtlasState>>,
    retained_scales: Vec<f32>,
    falling: Option<CompiledFallingAtlas>,
    orbit: Option<CompiledOrbitAtlas>,
    orbit_states: Vec<Option<OrbitAtlasState>>,
    atlas_states: Vec<Option<FallingAtlasState>>,
    atlas_uvs: Vec<Option<[f32; 4]>>,
    client: u32,
    transform: [[f32; 4]; 4],
    system_key: u64,
    key: u64,
    generation: u64,
    spec: EmitterSpec,
    slots: Vec<Option<Particle>>,
    birth_sizes: Vec<[f32; 2]>,
    birth_colors: Vec<[f32; 4]>,
    next_id: u64,
    spawn_fraction: f64,
    travel: f64,
    displacement: Vec3,
    velocity: Vec3,
    distance_step: f64,
    step_origin: Vec3,
    age: f64,
    tick: u64,
    history: VecDeque<TickSpawn>,
    progress: GpuProgress,
    initialized: bool,
    /// Client emission counter (`EmitterSpec::emitted`) already spawned.
    emitted_seen: u64,
}
impl EmitterState {
    // Capacity is charged before admission. Materialize only slots needed for
    // births, including associated streams. Keep slot order and atlas scale
    // history across reuse. Dropping a system drops all its backing storage.
    fn grow_pool(&mut self, len: usize) -> Result<()> {
        fn grow<T: Clone>(v: &mut Vec<T>, len: usize, limit: usize, fill: T) -> Result<()> {
            if v.len() < len {
                if v.capacity() < len {
                    let target = len.max(v.capacity().saturating_mul(2)).min(limit);
                    v.try_reserve_exact(target - v.len()).context("VFX particle pool allocation")?;
                }
                v.resize(len, fill);
            }
            Ok(())
        }
        let limit = self.spec.capacity as usize;
        ensure!(len <= limit, "VFX particle pool exceeds reservation");
        if self.spec.initialize.color_parameter.is_some() {
            grow(&mut self.birth_colors, len, limit, [0.; 4])?;
        }
        if self.spec.initialize.size_parameter.is_some() {
            grow(&mut self.birth_sizes, len, limit, [0.; 2])?;
        }
        if self.drifting.is_some() {
            grow(&mut self.drifting_states, len, limit, None)?;
        }
        if self.orbit.is_some() {
            grow(&mut self.orbit_states, len, limit, None)?;
        }
        if self.falling.is_some() {
            grow(&mut self.atlas_states, len, limit, None)?;
        }
        if self.drifting.is_some() || self.orbit.is_some() || self.falling.is_some() {
            grow(&mut self.atlas_uvs, len, limit, None)?;
            grow(&mut self.retained_scales, len, limit, 1.)?;
        }
        grow(&mut self.slots, len, limit, None)
    }
}

#[derive(Clone, Debug)]
struct SystemState {
    sequence_rng: Option<SequenceRng>,
    last_exchange: Option<SequenceExchange>,
    external_tick: u64,
    completed_tick: u64,
    client: u32,
    spec: SystemSpec,
    pending: f64,
    emitters: BTreeMap<String, EmitterState>,
    pending_events: Vec<(String, Particle, EventKind)>,
}
#[derive(Clone, Debug)]
/// Movable safe CPU reference simulator and GPU fixed-tick command planner.
pub struct CpuWorld {
    budget: WorldBudget,
    systems: BTreeMap<u64, SystemState>,
    next_emitter_key: u32,
    last: FrameSnapshot,
}
impl Default for CpuWorld {
    fn default() -> Self {
        Self::new(WorldBudget::default()).expect("default VFX budget")
    }
}
impl CpuWorld {
    pub fn new(budget: WorldBudget) -> Result<Self> {
        budget.validate()?;
        Ok(Self {
            budget,
            systems: BTreeMap::new(),
            next_emitter_key: 1,
            last: Default::default(),
        })
    }
    pub fn clear(&mut self) {
        self.systems.clear();
        self.last = Default::default();
    }
    pub fn snapshot(&self) -> &FrameSnapshot {
        &self.last
    }
    pub fn is_caught_up(&self) -> bool {
        self.systems.values().all(|s| {
            s.spec.paused
                || s.spec.time_scale == 0.
                || s.pending + 1e-10 < 1. / s.spec.fixed_step_hz as f64
        })
    }
    pub fn pending_seconds(&self) -> f64 {
        self.systems
            .values()
            .filter(|s| !s.spec.paused && s.spec.time_scale > 0.)
            .map(|s| s.pending)
            .sum()
    }
    pub fn budget(&self) -> &WorldBudget {
        &self.budget
    }
    pub fn advance(
        &mut self,
        instances: &[SystemInstance],
        delta_ms: u64,
    ) -> Result<FrameSnapshot> {
        self.advance_seconds(instances, delta_ms as f64 / 1000.)
    }
    pub fn advance_seconds(
        &mut self,
        instances: &[SystemInstance],
        delta: f64,
    ) -> Result<FrameSnapshot> {
        self.advance_seconds_with_contacts(instances, delta, None)
    }

    /// Resolve external scene contacts after each CPU motion step and before
    /// events, retirement and publication. Coordinates use the emitter's
    /// simulation space. Return true for contact, set age to lifetime to kill.
    pub fn advance_seconds_with_contacts(
        &mut self,
        instances: &[SystemInstance],
        delta: f64,
        mut contacts: Option<&mut dyn FnMut(u64, &str, &mut Particle) -> Result<bool>>,
    ) -> Result<FrameSnapshot> {
        ensure!(
            delta.is_finite() && delta >= 0. && delta <= self.budget.max_pending_seconds,
            "VFX input delta exceeds explicit backlog budget"
        );
        ensure!(
            instances.len() <= self.budget.max_systems,
            "VFX global system budget"
        );
        let mut keys = std::collections::BTreeSet::new();
        let mut emitters = 0usize;
        let mut reserved = 0usize;
        for input in instances {
            ensure!(keys.insert(input.key), "duplicate VFX system key");
            input.spec.validate()?;
            if let Some(old) = self.systems.get(&input.key) {
                ensure!(
                    old.client == input.client,
                    "VFX system cannot transfer client authority"
                );
            }
            let matrix = Mat4::from_cols_array_2d(&input.transform);
            ensure!(
                matrix.is_finite() && matrix.determinant().abs() > 1e-12,
                "VFX transform is nonfinite/singular"
            );
            ensure!(
                matrix.x_axis.w.abs() < 1e-6
                    && matrix.y_axis.w.abs() < 1e-6
                    && matrix.z_axis.w.abs() < 1e-6
                    && (matrix.w_axis.w - 1.).abs() < 1e-6,
                "VFX simulation transform must be affine"
            );
            emitters = emitters
                .checked_add(input.spec.emitters.len())
                .ok_or_else(|| anyhow::anyhow!("VFX emitter budget overflow"))?;
            for e in &input.spec.emitters {
                reserved = reserved
                    .checked_add(e.capacity as usize)
                    .ok_or_else(|| anyhow::anyhow!("VFX capacity overflow"))?;
            }
            let old = self.systems.get(&input.key);
            let added_delta = input_delta(old, input, delta)?;
            let old_pending = if restarting(old, input) {
                input.spec.warmup_seconds as f64
            } else {
                old.unwrap().pending
            };
            let added = if input.spec.paused {
                0.
            } else {
                added_delta * input.spec.time_scale as f64
            };
            ensure!(
                old_pending + added <= self.budget.max_pending_seconds,
                "VFX backlog budget exceeded; explicit reset/seek required"
            );
        }
        ensure!(
            emitters <= self.budget.max_emitters && reserved <= self.budget.max_particles,
            "VFX global emitter/particle reservation budget exceeded before allocation"
        );
        self.systems.retain(|key, _| keys.contains(key));
        let mut frame = FrameSnapshot::default();
        frame.stats.systems = instances.len();
        frame.stats.emitters = emitters;
        frame.stats.reserved_particles = reserved;
        for input in instances {
            let reset = restarting(self.systems.get(&input.key), input);
            let added_delta = input_delta(self.systems.get(&input.key), input, delta)?;
            let state = self
                .systems
                .entry(input.key)
                .or_insert_with(|| SystemState {
                    sequence_rng: input.spec.sequence_rng.clone(),
                    last_exchange: None,
                    external_tick: 0,
                    completed_tick: 0,
                    client: input.client,
                    spec: input.spec.clone(),
                    pending: input.spec.warmup_seconds as f64,
                    emitters: BTreeMap::new(),
                    pending_events: Vec::new(),
                });
            ensure!(
                state.client == input.client,
                "VFX system cannot transfer client authority"
            );
            if reset {
                state.emitters.clear();
                state.pending_events.clear();
                state.pending = input.spec.warmup_seconds as f64;
                state.sequence_rng = input.spec.sequence_rng.clone();
                state.last_exchange = None;
                state.external_tick = 0;
                state.completed_tick = 0;
            }
            if let Some(exchange) = &input.spec.sequence_exchange {
                if state
                    .last_exchange
                    .as_ref()
                    .is_none_or(|old| old.epoch < exchange.epoch)
                {
                    state.sequence_rng = Some(exchange.state.clone());
                    state.last_exchange = Some(exchange.clone());
                }
            }
            if let SimulationClock::External { tick, .. } = input.spec.clock {
                state.external_tick = tick;
            }
            if state.spec != input.spec {
                state.spec = input.spec.clone();
            }
            let names = input
                .spec
                .emitters
                .iter()
                .map(|e| e.id.clone())
                .collect::<std::collections::BTreeSet<_>>();
            state.emitters.retain(|name, _| names.contains(name));
            state
                .pending_events
                .retain(|(source, _, _)| names.contains(source));
            for spec in &input.spec.emitters {
                let reset = state
                    .emitters
                    .get(&spec.id)
                    .is_some_and(|old| !same_template(&old.spec, spec));
                let previous = if reset {
                    state
                        .pending_events
                        .retain(|(source, _, _)| source != &spec.id);
                    state.emitters.remove(&spec.id)
                } else {
                    None
                };
                if !state.emitters.contains_key(&spec.id) {
                    let serial = self.next_emitter_key;
                    self.next_emitter_key = self
                        .next_emitter_key
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("VFX identity space exhausted"))?;
                    let mut previous = previous;
                    let mut retained_scales = previous.as_mut()
                        .map(|old| std::mem::take(&mut old.retained_scales))
                        .unwrap_or_default();
                    retained_scales.truncate(spec.capacity as usize);
                    let emitted_seen = previous.as_ref().map_or(0, |old| old.emitted_seen);
                    let (key, generation) = previous.map_or(
                        ((u64::from(input.client) << 32) | u64::from(serial), 1),
                        |old| (old.key, old.generation + 1),
                    );
                    state.emitters.insert(
                        spec.id.clone(),
                        EmitterState {
                            drifting: spec
                                .drifting_atlas
                                .clone()
                                .map(CompiledDriftingAtlas::compile)
                                .transpose()?,
                            drifting_states: Vec::new(),
                            retained_scales,
                            orbit: spec
                                .orbit_atlas
                                .clone()
                                .map(CompiledOrbitAtlas::compile)
                                .transpose()?,
                            orbit_states: Vec::new(),
                            falling: spec
                                .falling_atlas
                                .clone()
                                .map(CompiledFallingAtlas::compile)
                                .transpose()?,
                            atlas_states: Vec::new(),
                            atlas_uvs: Vec::new(),
                            client: input.client,
                            transform: input.transform,
                            system_key: input.key,
                            key,
                            generation,
                            spec: spec.clone(),
                            birth_colors: Vec::new(),
                            birth_sizes: Vec::new(),
                            slots: Vec::new(),
                            next_id: 0,
                            travel: 0.,
                            displacement: Vec3::ZERO,
                            velocity: Vec3::ZERO,
                            distance_step: 0.,
                            step_origin: Vec3::ZERO,
                            spawn_fraction: 0.,
                            age: 0.,
                            tick: 0,
                            history: VecDeque::new(),
                            progress: GpuProgress::default(),
                            initialized: false,
                            emitted_seen,
                        },
                    );
                }
                if let (Some(node), Some(declaration)) = (
                    &mut state.emitters.get_mut(&spec.id).unwrap().falling,
                    &spec.falling_atlas,
                ) {
                    node.update_spawn_window(declaration.spawn_window.clone())?;
                }
                if let (Some(node), Some(declaration)) = (
                    &mut state.emitters.get_mut(&spec.id).unwrap().drifting,
                    &spec.drifting_atlas,
                ) {
                    node.update_window(declaration.spawn_window.clone())?;
                }
                if let (Some(node), Some(declaration)) = (
                    &mut state.emitters.get_mut(&spec.id).unwrap().orbit,
                    &spec.orbit_atlas,
                ) {
                    node.update_control(declaration.control.clone())?;
                }
                let emitter = state.emitters.get_mut(&spec.id).unwrap();
                if !emitter.slots.is_empty() {
                    let has_tint = |s: &EmitterSpec| s.update.iter().any(|m| matches!(m, Module::TintOverLife { .. }));
                    let has_size = |s: &EmitterSpec| s.update.iter().any(|m| matches!(m, Module::ScaleBirthSizeOverLife { .. }));
                    let restore_color = has_tint(&emitter.spec) && !has_tint(spec);
                    let restore_size = has_size(&emitter.spec) && !has_size(spec);
                    if restore_color || restore_size {
                        let compiled = spec.compile(&input.spec.parameters)?.specialize()?;
                        for (slot, particle) in emitter.slots.iter_mut().enumerate() {
                            let Some(particle) = particle else { continue };
                            if restore_color {
                                particle.color = emitter.birth_colors.get(slot).copied().unwrap_or_else(|| birth_color(&compiled, particle.id));
                            }
                            if restore_size {
                                particle.size = emitter.birth_sizes.get(slot).copied().unwrap_or_else(|| birth_size(&compiled, particle.id));
                            }
                        }
                    }
                }
                if emitter.spec != *spec {
                    emitter.spec = spec.clone();
                }
                if spec.motion.is_some() && !input.spec.paused && !spec.paused && input.spec.time_scale > 0. {
                    let delta = Mat4::from_cols_array_2d(&input.transform).w_axis.truncate()
                        - Mat4::from_cols_array_2d(&emitter.transform).w_axis.truncate();
                    ensure!(delta.is_finite(), "nonfinite emitter translation");
                    emitter.travel += delta.as_dvec3().length();
                    emitter.displacement += delta;
                } else {
                    emitter.travel = 0.;
                    emitter.displacement = Vec3::ZERO;
                }
                emitter.transform = input.transform;
            }
            let gpu_bootstrap = initialize_system(state, input, &self.budget, &mut frame)?;
            if !input.spec.paused && input.spec.time_scale > 0. {
                state.pending += added_delta * input.spec.time_scale as f64;
            }
            let dt = 1. / input.spec.fixed_step_hz as f64;
            let mut steps = 0;
            let gpu_budget = if input
                .spec
                .emitters
                .iter()
                .any(|e| e.target == SimulationTarget::Gpu)
            {
                32 - u32::from(gpu_bootstrap)
            } else {
                4096
            };
            while !input.spec.paused
                && input.spec.time_scale > 0.
                && state.pending + 1e-10 >= dt
                && steps < input.spec.max_steps_per_advance.min(gpu_budget)
            {
                tick_system(state, input, dt as f32, &self.budget, &mut frame, &mut contacts)?;
                state.completed_tick = state
                    .completed_tick
                    .checked_add(1)
                    .context("VFX completed tick exhausted")?;
                state.pending = (state.pending - dt).max(0.);
                steps += 1;
                frame.stats.simulated_ticks += 1;
            }
            if !input.spec.paused && input.spec.time_scale > 0. {
                frame.stats.pending_seconds += state.pending;
            }
            for spec in &input.spec.emitters {
                let emitter = state.emitters.get(&spec.id).unwrap();
                if spec.target == SimulationTarget::Cpu {
                    let particles = match &spec.explicit {
                        Some(list) => list.clone(),
                        None => emitter.slots.iter().flatten().cloned().collect::<Vec<_>>(),
                    };
                    frame.stats.live_particles += particles.len();
                    frame.emitters.push(EmitterFrame {
                        draw_stage:spec.draw_stage,root_priority:spec.root_priority,
                        system_key: input.key,
                        key: emitter.key,
                        client: input.client,
                        emitter_id: spec.id.clone(),
                        transform: input.transform,
                        space: spec.space,
                        render: spec.render.clone(),
                        particles: Arc::from(particles),
                        screen: if spec.paused {
                            None
                        } else {
                            spec.screen.clone()
                        },
                        screen_uvs: if emitter.falling.is_some() || emitter.orbit.is_some() {
                            Some(
                                emitter
                                    .slots
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(index, p)| {
                                        p.as_ref().map(|_| {
                                            emitter.atlas_uvs[index]
                                                .context("VFX falling source UV missing")
                                        })
                                    })
                                    .collect::<Result<Vec<_>>>()?
                                    .into(),
                            )
                        } else {
                            None
                        },
                    });
                } else {
                    frame.gpu_emitters.push(GpuEmitterFrame {
                        system_key: input.key,
                        key: emitter.key,
                        client: input.client,
                        generation: emitter.generation,
                        emitter: spec.compile(&input.spec.parameters)?,
                        transform: input.transform,
                        steps: emitter.history.iter().cloned().collect(),
                        tick: emitter.tick,
                        progress: emitter.progress.clone(),
                    });
                }
            }
            if state.emitters.values().all(|emitter| emitter.initialized) {
                if let Some(sequence) = &state.sequence_rng {
                    frame.sequence_states.push(SystemSequenceState {
                        client: input.client,
                        system_key: input.key,
                        revision: input.spec.revision,
                        completed_tick: state.completed_tick,
                        exchange_epoch: state.last_exchange.as_ref().map_or(0, |e| e.epoch),
                        sequence_rng: sequence.clone(),
                    });
                }
            }
        }
        frame.stats.events = frame.events.len();
        self.last = frame.clone();
        Ok(frame)
    }
}
fn same_template(a: &EmitterSpec, b: &EmitterSpec) -> bool {
    if a == b {
        return true;
    }
    let (mut a, mut b) = (a.clone(), b.clone());
    // A lifetime field is sampled from the current specification on each tick.
    // Editing it must preserve existing particles and their random identities.
    for spec in [&mut a, &mut b] {
        spec.update.retain(|module| !matches!(module,
            Module::VelocityOverLife { .. } | Module::AccelerationOverLife { .. } | Module::TintOverLife { .. } | Module::RotateOverLife { .. } | Module::ScaleBirthSizeOverLife { .. }));
    }
    // The CPU renderer reads the live grid and vertex layout from the
    // current frame. Editing either must not reset simulation or RNG state.
    let live_sprite = |s: &EmitterSpec| {
        s.target == SimulationTarget::Cpu && matches!(s.render, RenderSpec::Sprite {
            triplanar_coverage: None | Some(SpriteCoverage::Animated(_)), ..
        })
    };
    if live_sprite(&a) && live_sprite(&b)
        && [&a, &b].iter().any(|s| matches!(s.render, RenderSpec::Sprite {
            triplanar_coverage: Some(SpriteCoverage::Animated(_)), ..
        }))
    {
        a.render = b.render.clone();
    }
    a.motion = None;
    b.motion = None;
    a.explicit = None;
    b.explicit = None;
    a.emitted = 0;
    b.emitted = 0;
    a.enabled = true;
    b.enabled = true;
    a.paused = false;
    b.paused = false;
    a.enabled_parameter = None;
    b.enabled_parameter = None;
    a.spawn.rate = 0.0.into();
    b.spawn.rate = 0.0.into();
    if let Some(node) = &mut a.falling_atlas {
        node.spawn_window = None;
    }
    if let Some(node) = &mut b.falling_atlas {
        node.spawn_window = None;
    }
    if let Some(node) = &mut a.drifting_atlas {
        node.spawn_window = None;
    }
    if let Some(node) = &mut b.drifting_atlas {
        node.spawn_window = None;
    }
    if let Some(node) = &mut a.orbit_atlas {
        node.control = Default::default();
    }
    if let Some(node) = &mut b.orbit_atlas {
        node.control = Default::default();
    }
    a == b
}
fn restarting(old: Option<&SystemState>, input: &SystemInstance) -> bool {
    old.is_none_or(|state| {
        state.spec.revision != input.spec.revision
            || state.spec.fixed_step_hz != input.spec.fixed_step_hz
            || state.spec.sequence_rng != input.spec.sequence_rng
            || std::mem::discriminant(&state.spec.clock)
                != std::mem::discriminant(&input.spec.clock)
    })
}
fn input_delta(old: Option<&SystemState>, input: &SystemInstance, delta: f64) -> Result<f64> {
    let reset = restarting(old, input);
    if let Some(old) = old.filter(|old| old.spec.revision == input.spec.revision) {
        for emitter in &input.spec.emitters {
            if let Some(previous) = old
                .spec
                .emitters
                .iter()
                .find(|previous| previous.id == emitter.id)
            {
                ensure!(
                    emitter.revision >= previous.revision,
                    "VFX stale emitter restart epoch"
                );
            }
        }
        if old.spec.sequence_rng.is_some() || input.spec.sequence_rng.is_some() {
            let pool_restart = input.spec.emitters.iter().any(|emitter| {
                old.spec.emitters.iter().any(|previous| {
                    previous.id == emitter.id && emitter.revision > previous.revision
                })
            });
            if pool_restart {
                let prior = old
                    .last_exchange
                    .as_ref()
                    .map_or(0, |exchange| exchange.epoch);
                ensure!(
                    input
                        .spec
                        .sequence_exchange
                        .as_ref()
                        .is_some_and(|exchange| exchange.epoch > prior),
                    "VFX shared-sequence pool restart requires a fresh fenced stream exchange"
                );
            }
            ensure!(
                !reset
                    && old.spec.emitters.len() == input.spec.emitters.len()
                    && old
                        .spec
                        .emitters
                        .iter()
                        .zip(&input.spec.emitters)
                        .all(|(a, b)| same_template(a, b)
                            || (a.id == b.id && b.revision > a.revision)),
                "VFX shared-sequence template changes require an explicit system/emitter restart epoch"
            );
        }
    }
    if let Some(exchange) = &input.spec.sequence_exchange {
        let old = old
            .filter(|_| !reset)
            .context("VFX sequence exchange requires completed initialization")?;
        let previous = old.last_exchange.as_ref().map_or(0, |e| e.epoch);
        ensure!(
            exchange.epoch >= previous,
            "VFX stale sequence exchange epoch"
        );
        if exchange.epoch == previous {
            ensure!(
                old.last_exchange.as_ref() == Some(exchange),
                "VFX repeated exchange epoch changed payload"
            );
        } else {
            ensure!(
                old.pending < 1e-9
                    && old.completed_tick == exchange.base_tick
                    && old.external_tick == exchange.base_tick
                    && old.emitters.values().all(|e| e.initialized),
                "VFX sequence exchange requires an acknowledged idle base tick"
            );
            ensure!(
                matches!(input.spec.clock,SimulationClock::External{tick,..} if tick==exchange.base_tick),
                "VFX sequence exchange cannot advance clock before acknowledgement"
            );
        }
    }
    Ok(match input.spec.clock {
        SimulationClock::Engine => delta,
        SimulationClock::External { tick, .. } => {
            let previous = if reset { 0 } else { old.unwrap().external_tick };
            ensure!(
                !(input.spec.paused || input.spec.time_scale == 0.) || tick == previous,
                "VFX external ticks cannot advance while the system is paused"
            );
            tick.checked_sub(previous)
                .context("VFX external clock moved backwards without a new revision")?
                as f64
                / input.spec.fixed_step_hz as f64
        }
    })
}
fn event(
    frame: &mut FrameSnapshot,
    budget: &WorldBudget,
    e: &EmitterState,
    particle: &Particle,
    kind: EventKind,
) {
    if frame.events.len() < budget.max_events {
        let (position, velocity) = if e.spec.space == SimulationSpace::Local {
            let matrix = Mat4::from_cols_array_2d(&e.transform);
            (
                matrix
                    .transform_point3(Vec3::from_array(particle.position))
                    .to_array(),
                matrix
                    .transform_vector3(Vec3::from_array(particle.velocity))
                    .to_array(),
            )
        } else {
            (particle.position, particle.velocity)
        };
        frame.events.push(ParticleEvent {
            client: e.client,
            system_key: e.system_key,
            key: e.key,
            emitter_id: e.spec.id.clone(),
            particle_id: particle.id,
            kind,
            position,
            velocity,
            tick: e.tick,
        });
    } else {
        frame.stats.dropped_events += 1;
    }
}
fn spawn_count(e: &mut EmitterState, spec: &SystemSpec, dt: f64) -> Result<u32> {
    let enabled = emission_enabled(spec, &e.spec);
    let end = e.age + dt;
    let mut count = 0u64;
    // The schedule runs on local time after the start delay.
    let delay = f64::from(e.spec.spawn.delay);
    let (age, local_end) = (e.age - delay, end - delay);
    if enabled && e.spec.spawn.auto_start && local_end > 0. {
        let dt = local_end - age.max(0.);
        let duration = e.spec.spawn.duration as f64;
        let active = if e.spec.spawn.looping {
            dt
        } else {
            (duration - age.max(0.)).max(0.).min(dt)
        };
        e.spawn_fraction += e.spec.spawn.rate.resolve(&spec.parameters)? as f64 * active;
        if let Some(curve) = e.spec.motion.as_ref().and_then(|m|m.per_unit.as_ref()) {
            let phase = age.max(0.) / duration;
            let density = curve.sample(phase.fract() as f32,e.spec.seed,phase.floor() as u64,48);
            ensure!(density.is_finite(), "nonfinite distance emission");
            e.spawn_fraction += f64::from(density.max(0.)) * e.distance_step * (active / (end-e.age));
        }
        count = e.spawn_fraction.floor() as u64;
        e.spawn_fraction = e.spawn_fraction.fract();
        for b in &e.spec.spawn.bursts {
            let time = b.time as f64;
            let first = (((age - time) / duration).floor() + 1.).max(0.) as u64;
            let last = if local_end < time {
                None
            } else {
                Some(((local_end - time) / duration).floor() as u64)
            };
            if let Some(last) = last {
                let repetitions = if e.spec.spawn.looping && e.spec.spawn.burst_looping {
                    if last >= first {
                        last.saturating_sub(first).saturating_add(1)
                    } else {
                        0
                    }
                } else {
                    u64::from(first == 0 && last >= first)
                };
                count = count.saturating_add(repetitions.saturating_mul(u64::from(b.count)));
            }
        }
    }
    count = count.saturating_add(e.spec.emitted.saturating_sub(e.emitted_seen));
    e.emitted_seen = e.spec.emitted;
    e.age = end;
    Ok(count.min(u64::from(u32::MAX)) as u32)
}
fn initialize_system(
    state: &mut SystemState,
    input: &SystemInstance,
    budget: &WorldBudget,
    frame: &mut FrameSnapshot,
) -> Result<bool> {
    if input.spec.paused {
        return Ok(false);
    }
    let mut gpu_bootstrap = false;
    for spec in &input.spec.emitters {
        let e = state.emitters.get_mut(&spec.id).unwrap();
        if e.initialized {
            continue;
        }
        e.initialized = true;
        // A delayed schedule fires its time-zero bursts when the delay ends.
        let enabled = emission_enabled(&input.spec, spec) && spec.spawn.auto_start && spec.spawn.delay == 0.;
        let count = if enabled {
            spec.spawn
                .bursts
                .iter()
                .filter(|b| b.time == 0.)
                .map(|b| u64::from(b.count))
                .sum::<u64>()
                .min(u64::from(u32::MAX)) as u32
        } else {
            0
        };
        if count == 0 {
            continue;
        }
        let first = e.next_id;
        e.next_id = e
            .next_id
            .checked_add(u64::from(count))
            .ok_or_else(|| anyhow::anyhow!("VFX particle identity exhausted"))?;
        e.tick += 1;
        if spec.target == SimulationTarget::Gpu {
            gpu_bootstrap = true;
            let bounded = count.min(spec.capacity);
            frame.stats.dropped_spawns += u64::from(count - bounded);
            e.history.push_back(TickSpawn {
                tick: e.tick,
                count: bounded,
                first_id: first,
                seed: spec.seed,
                dt: 0.,
                time: 0.,
                transform: input.transform,
                parameters: input.spec.parameters.clone(),
            });
        } else {
            let compiled = spec.compile(&input.spec.parameters)?.specialize()?;
            let mut next = vec![];
            spawn_into(
                e,
                &compiled,
                input.transform,
                count,
                first,
                None,
                budget,
                frame,
                &mut next,
                state.sequence_rng.as_mut(),
            )?;
            for event in next {
                if state.pending_events.len() < budget.max_events {
                    state.pending_events.push(event);
                } else {
                    frame.stats.dropped_events += 1;
                }
            }
        }
    }
    Ok(gpu_bootstrap)
}
fn tick_system(
    state: &mut SystemState,
    input: &SystemInstance,
    dt: f32,
    budget: &WorldBudget,
    frame: &mut FrameSnapshot,
    contacts: &mut Option<&mut dyn FnMut(u64, &str, &mut Particle) -> Result<bool>>,
) -> Result<()> {
    let mut spawned_events = std::mem::take(&mut state.pending_events);
    for spec in &input.spec.emitters {
        let e = state.emitters.get_mut(&spec.id).unwrap();
        if spec.paused || spec.explicit.is_some() {
            continue;
        }
        e.tick += 1;
        if spec.motion.is_some() {
            // Preserve sub-tick path length across input frames. Divide a long
            // movement across fixed ticks, including deferred catch-up ticks.
            let ratio = (f64::from(dt) / state.pending).min(1.);
            e.distance_step = e.travel * ratio;
            e.travel -= e.distance_step;
            let delta = e.displacement * ratio as f32;
            e.velocity = delta / dt;
            e.step_origin = Mat4::from_cols_array_2d(&input.transform).w_axis.truncate() - e.displacement;
            e.displacement -= delta;
        }
        let requested = spawn_count(e, &input.spec, dt as f64)?;
        let first = e.next_id;
        e.next_id = e
            .next_id
            .checked_add(u64::from(requested))
            .ok_or_else(|| anyhow::anyhow!("VFX particle identity exhausted"))?;
        if spec.target == SimulationTarget::Gpu {
            if e.history.len() == 32 {
                e.history.pop_front();
                frame.stats.gpu_history_dropped += 1;
            }
            e.history.push_back(TickSpawn {
                tick: e.tick,
                count: requested.min(spec.capacity),
                first_id: first,
                seed: spec.seed,
                dt,
                time: e.age as f32,
                transform: input.transform,
                parameters: input.spec.parameters.clone(),
            });
            frame.stats.dropped_spawns += u64::from(requested.saturating_sub(spec.capacity));
            continue;
        }
        let compiled = spec.compile(&input.spec.parameters)?.specialize()?;
        spawn_into(
            e,
            &compiled,
            input.transform,
            requested,
            first,
            None,
            budget,
            frame,
            &mut spawned_events,
            state.sequence_rng.as_mut(),
        )?;
        for slot in 0..e.slots.len() {
            if let Some(mut particle) = e.slots[slot].take() {
                let (alive, collision) = if let Some(node) = &e.falling {
                    let wall_ms = match input.spec.clock {
                        SimulationClock::External { wall_time_ms, .. } => wall_time_ms,
                        _ => anyhow::bail!("VFX falling clock unavailable"),
                    };
                    let result = node.step(
                        &mut particle,
                        e.atlas_states[slot]
                            .as_mut()
                            .context("VFX falling attributes missing")?,
                        state
                            .sequence_rng
                            .as_mut()
                            .context("VFX falling sequence missing")?,
                        wall_ms,
                        emission_enabled(&input.spec, spec),
                    )?;
                    e.atlas_uvs[slot] = Some(result.uv);
                    if result.recycled {
                        frame.stats.spawned += 1;
                    }
                    (result.alive, false)
                } else if let Some(node) = &e.drifting {
                    let wall = match input.spec.clock {
                        SimulationClock::External { wall_time_ms, .. } => wall_time_ms,
                        _ => anyhow::bail!("VFX drifting clock"),
                    };
                    let result = node.step(
                        &mut particle,
                        e.drifting_states[slot]
                            .as_mut()
                            .context("VFX drifting attributes missing")?,
                        state
                            .sequence_rng
                            .as_mut()
                            .context("VFX drifting sequence missing")?,
                        wall,
                        emission_enabled(&input.spec, spec),
                    )?;
                    e.atlas_uvs[slot] = Some(result.uv);
                    if result.recycled {
                        frame.stats.spawned += 1;
                    }
                    (result.alive, false)
                } else if let Some(node) = &e.orbit {
                    let uv = node.step(
                        &mut particle,
                        e.orbit_states[slot]
                            .as_mut()
                            .context("VFX orbit attributes missing")?,
                    );
                    e.atlas_uvs[slot] = Some(uv);
                    (true, false)
                } else {
                    let size = e.birth_sizes.get(slot).copied();
                    update_particle_with_birth(&mut particle, size, e.birth_colors.get(slot).copied(), &compiled, input.transform, dt, e.age as f32, e.velocity)?
                };
                let external = if let Some(resolve) = contacts.as_deref_mut() {
                    let hit = resolve(input.key, &spec.id, &mut particle)?;
                    ensure!(particle.position.iter().chain(&particle.velocity).all(|x| x.is_finite())
                        && particle.age.is_finite(), "nonfinite VFX scene contact");
                    hit
                } else { false };
                if collision || external {
                    defer(
                        &mut spawned_events,
                        spec,
                        &particle,
                        EventKind::Collision,
                        budget,
                        frame,
                    );
                    event(frame, budget, e, &particle, EventKind::Collision);
                }
                if alive && (!external || particle.age < particle.lifetime) {
                    e.slots[slot] = Some(particle);
                } else {
                    if e.falling.is_some() {
                        e.atlas_states[slot] = None;
                        e.atlas_uvs[slot] = None;
                    }
                    if e.drifting.is_some() {
                        e.drifting_states[slot] = None;
                        e.atlas_uvs[slot] = None;
                    }
                    if e.orbit.is_some() {
                        e.orbit_states[slot] = None;
                        e.atlas_uvs[slot] = None;
                    }
                    defer(
                        &mut spawned_events,
                        spec,
                        &particle,
                        EventKind::Death,
                        budget,
                        frame,
                    );
                    event(frame, budget, e, &particle, EventKind::Death);
                }
            }
        }
    }
    // Child births are deferred until parent integration is complete. A bounded
    // event breadth prevents cycles from recursively running in the same tick.
    for (source, particle, kind) in spawned_events.into_iter().take(budget.max_events) {
        let Some(source_spec) = input.spec.emitters.iter().find(|e| e.id == source) else {
            continue;
        };
        for (handler_index, handler) in source_spec
            .events
            .iter()
            .enumerate()
            .filter(|(_, h)| h.event == kind)
        {
            if handler.probability <= 0.
                || random_f32(source_spec.seed, particle.id, 9 + handler_index as u32)
                    >= handler.probability
            {
                continue;
            }
            let target_spec = input
                .spec
                .emitters
                .iter()
                .find(|e| e.id == handler.emitter)
                .unwrap();
            if !emission_enabled(&input.spec, target_spec) {
                continue;
            }
            let target = state.emitters.get_mut(&handler.emitter).unwrap();
            ensure!(
                target_spec.target == SimulationTarget::Cpu,
                "VFX CPU events cannot target a GPU emitter without a device event interface"
            );
            let first = target.next_id;
            target.next_id = target
                .next_id
                .checked_add(u64::from(handler.count))
                .ok_or_else(|| anyhow::anyhow!("VFX particle identity exhausted"))?;
            let compiled = target_spec.compile(&input.spec.parameters)?.specialize()?;
            let mut next_tick = vec![];
            let mut parent = particle.clone();
            let matrix = Mat4::from_cols_array_2d(&input.transform);
            if source_spec.space == SimulationSpace::Local {
                parent.position = matrix
                    .transform_point3(Vec3::from_array(parent.position))
                    .to_array();
                parent.velocity = matrix
                    .transform_vector3(Vec3::from_array(parent.velocity))
                    .to_array();
            }
            if target_spec.space == SimulationSpace::Local {
                let inverse = matrix.inverse();
                parent.position = inverse
                    .transform_point3(Vec3::from_array(parent.position))
                    .to_array();
                parent.velocity = inverse
                    .transform_vector3(Vec3::from_array(parent.velocity))
                    .to_array();
            }
            spawn_into(
                target,
                &compiled,
                input.transform,
                handler.count,
                first,
                Some((&parent, handler.inherit_velocity)),
                budget,
                frame,
                &mut next_tick,
                state.sequence_rng.as_mut(),
            )?;
            for event in next_tick {
                if state.pending_events.len() < budget.max_events {
                    state.pending_events.push(event);
                } else {
                    frame.stats.dropped_events += 1;
                }
            }
        }
    }
    Ok(())
}
fn defer(
    events: &mut Vec<(String, Particle, EventKind)>,
    spec: &EmitterSpec,
    particle: &Particle,
    kind: EventKind,
    budget: &WorldBudget,
    frame: &mut FrameSnapshot,
) {
    if spec.events.iter().any(|h| h.event == kind) {
        if events.len() < budget.max_events {
            events.push((spec.id.clone(), particle.clone(), kind));
        } else {
            frame.stats.dropped_events += 1;
        }
    }
}
fn emission_enabled(system: &SystemSpec, emitter: &EmitterSpec) -> bool {
    system.enabled
        && emitter.enabled
        && emitter.enabled_parameter.as_ref().map_or(true, |name| {
            matches!(
                system.parameters.get(name),
                Some(ParameterValue::Bool(true))
            )
        })
}
#[allow(clippy::too_many_arguments)]
fn spawn_into(
    e: &mut EmitterState,
    compiled: &CompiledEmitter,
    transform: [[f32; 4]; 4],
    requested: u32,
    first: u64,
    parent: Option<(&Particle, f32)>,
    budget: &WorldBudget,
    frame: &mut FrameSnapshot,
    new_events: &mut Vec<(String, Particle, EventKind)>,
    mut sequence: Option<&mut SequenceRng>,
) -> Result<()> {
    if requested == 0 {
        return Ok(());
    }
    let limit = e.spec.capacity as usize;
    let admitted = (requested as usize).min(limit);
    let holes = e.slots.iter().filter(|slot| slot.is_none()).take(admitted).count();
    let extra = (admitted - holes).min(limit - e.slots.len());
    if extra > 0 {
        e.grow_pool(e.slots.len() + extra)?;
    }
    // The lowest free slot wins. New births never become replacement
    // candidates during this batch, even if the request exceeds capacity.
    let mut cursor = 0;
    let first = if e.spec.overflow == OverflowPolicy::KillOldest {
        first + u64::from(requested) - admitted as u64
    } else {
        first
    };
    let mut oldest = if e.spec.overflow == OverflowPolicy::KillOldest && admitted > holes + extra {
        e.slots
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|p| (p.id, i)))
            .collect::<std::collections::BTreeSet<_>>()
    } else {
        std::collections::BTreeSet::new()
    };
    frame.stats.dropped_spawns += requested as u64 - admitted as u64;
    for k in 0..admitted {
        while cursor < e.slots.len() && e.slots[cursor].is_some() {
            cursor += 1;
        }
        let slot = if cursor < e.slots.len() {
            cursor += 1;
            cursor - 1
        } else if e.spec.overflow == OverflowPolicy::KillOldest {
            oldest.pop_first().unwrap().1
        } else {
            frame.stats.dropped_spawns += 1;
            continue;
        };
        if let Some(old) = e.slots[slot].take() {
            oldest.remove(&(old.id, slot));
            event(frame, budget, e, &old, EventKind::Death);
            defer(new_events, &e.spec, &old, EventKind::Death, budget, frame);
        }
        let mut particle = spawn_particle(compiled, first + k as u64, transform)?;
        if parent.is_none() && e.spec.space == SimulationSpace::World && let Some(motion) = &e.spec.motion {
            if motion.per_unit.is_some() && e.distance_step > 0. {
                let end = Mat4::from_cols_array_2d(&transform).w_axis.truncate();
                let t = (k+1) as f32 / admitted as f32;
                let at = e.step_origin + (end - e.displacement - e.step_origin) * t;
                particle.position = (Vec3::from_array(particle.position) + (at-end)).to_array();
                particle.previous_position = particle.position;
            }
            if let Some(curve) = &motion.initial {
                let strength = curve.sample(0.,e.spec.seed,particle.id,50);
                particle.velocity = (Vec3::from_array(particle.velocity)+e.velocity*strength).to_array();
            }
        }
        if let Some(node) = &e.falling {
            let state = node.initialize(
                &mut particle,
                sequence
                    .as_deref_mut()
                    .context("VFX falling sequence unavailable")?,
                0,
            )?;
            e.atlas_uvs[slot] = Some(node.initial_uv(&state));
            e.atlas_states[slot] = Some(state);
        }
        if let Some(node) = &e.drifting {
            let state = node.initialize(
                &mut particle,
                sequence
                    .as_deref_mut()
                    .context("VFX drifting sequence unavailable")?,
                0,
                e.retained_scales[slot],
            )?;
            e.atlas_uvs[slot] = Some(node.initial_uv(&state));
            e.drifting_states[slot] = Some(state);
        }
        if let Some(node) = &e.orbit {
            let state = node.initialize(
                &mut particle,
                slot as u32,
                sequence
                    .as_deref_mut()
                    .context("VFX orbit sequence unavailable")?,
            )?;
            e.atlas_uvs[slot] = Some(node.uv(&state));
            e.orbit_states[slot] = Some(state);
        }
        if let Some(state) = e.drifting_states.get(slot).and_then(Option::as_ref) {
            e.retained_scales[slot] = state.scale;
        } else if let Some(node) = &e.spec.falling_atlas {
            e.retained_scales[slot] = node.scale;
        } else if let Some(state) = e.orbit_states.get(slot).and_then(Option::as_ref) {
            let width = (state.cell[2] - state.cell[0]) as f32;
            if width > 0. {
                e.retained_scales[slot] = particle.size[0] / width;
            }
        }
        if let Some((parent, inherit)) = parent {
            let origin = if compiled.spec.space == SimulationSpace::World {
                Mat4::from_cols_array_2d(&transform).w_axis.truncate()
            } else {
                Vec3::ZERO
            };
            particle.position =
                (Vec3::from_array(particle.position) + Vec3::from_array(parent.position) - origin)
                    .to_array();
            particle.previous_position = particle.position;
            particle.velocity = (Vec3::from_array(particle.velocity)
                + Vec3::from_array(parent.velocity) * inherit)
                .to_array();
        }
        event(frame, budget, e, &particle, EventKind::Birth);
        defer(
            new_events,
            &e.spec,
            &particle,
            EventKind::Birth,
            budget,
            frame,
        );
        if e.spec.overflow == OverflowPolicy::KillOldest {
            oldest.insert((particle.id, slot));
        }
        if let Some(color) = e.birth_colors.get_mut(slot) { *color = particle.color; }
        if let Some(size) = e.birth_sizes.get_mut(slot) {
            *size = particle.size;
        }
        e.slots[slot] = Some(particle);
        frame.stats.spawned += 1;
    }
    Ok(())
}

#[cfg(test)]
mod residency_tests {
    use super::*;

    #[test]
    fn charge_capacity_without_backing_unused_slots_and_retire_on_removal() {
        let mut world = CpuWorld::default();
        let mut input = SystemInstance {
            key: 7,
            client: 1,
            transform: Mat4::IDENTITY.to_cols_array_2d(),
            spec: SystemSpec::default(),
        };
        let e = &mut input.spec.emitters[0];
        e.capacity = 4096;
        e.spawn.rate = 0.0.into();
        e.spawn.bursts.clear();
        e.initialize.lifetime = [1.; 2];
        let before = world.advance(std::slice::from_ref(&input), 100).unwrap();
        assert_eq!(before.stats.reserved_particles, 4096);
        let emitter = world.systems[&7].emitters.values().next().unwrap();
        assert_eq!(emitter.slots.capacity(), 0);
        assert_eq!(emitter.retained_scales.capacity(), 0);
        input.spec.emitters[0].emitted = 3;
        let births = world.advance(std::slice::from_ref(&input), 20).unwrap();
        assert_eq!(births.stats.live_particles, 3);
        let emitter = world.systems[&7].emitters.values().next().unwrap();
        assert_eq!(emitter.slots.len(), 3);
        assert!(emitter.slots.capacity() < 4096);
        eprintln!("VFX bytes: system={} emitter={} slot={} scale={}",
            std::mem::size_of::<SystemState>(), std::mem::size_of::<EmitterState>(),
            std::mem::size_of::<Option<Particle>>(), std::mem::size_of::<f32>());
        world.advance(&[], 20).unwrap();
        assert!(world.systems.is_empty());
        assert!(world.snapshot().emitters.is_empty());
    }
}
