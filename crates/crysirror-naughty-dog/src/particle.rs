// SPDX-License-Identifier: MPL-2.0
//! Particle effects of the `part-*.bin` DC modules and their presentation
//! through the shared VFX service.
//!
//! An `effect-group-desc` (+0xc count, +0x14 emitter IDs or +0x18 in UC3)
//! names `particle-effect-desc`s. Trigger regions name the module to load
//! (`part-module` entry; `menu-temple-ingame10`'s `part-menu`), and
//! `PartSpawner` spawners place a group (`particle-group` string) with
//! `color`, `alpha`, `sprite-scale` and `effect-scale` tags (`sub_7616E8`).
//!
//! UC3 ParticleSpawner groups resolve through module exports. The v14
//! reader covers continuous front-end volumes, not all gameplay effects.
//!
//! Descriptor (version 8, magic 0xde5c; offsets from the object):
//! curves (+0x24 count, +0x30 `{u16 count, u16 first}` headers, +0x34
//! 96-byte bodies of four cubic segments `t0[4] t1[4] a[4] b[4] c[4]
//! d[4]`), ramps (+0x28, +0x38 `{u8 input, u8 count, u16 interp << 13 |
//! first}`, +0x3c `{v0, v1, p0, p1}` segments), flags (+0x44; 0x4 burst),
//! render orientation (+0x4c), material `StringId` (+0x60), the attribute
//! table (+0x9b count, +0xa4 `{StringId, slot}`), the spawn and update
//! programs (+0x9c/+0xa8, +0x9d/+0xac, 4-byte instructions), constants
//! (+0x9e, +0xb0), emission (+0xc8: a burst count or particles/s) and the
//! emitter shape (+0xec). A float parameter at or above 2⁶³ names ramp
//! `⌊v/2⁶³ − ½⌋`, at or above 2⁶⁴ curve `⌊v/2⁶⁴ − ½⌋` (`sub_FE8` of the
//! SPU particle job). The programs run on the interpreter of the SPU job
//! (`sub_12E0`, 23 operations; see [`Effect::run`]).
//!
//! Presentation: the native programs run here on sampled particles; their
//! results become the shared emitter's birth ranges and colour-over-life
//! curve, and the shared CPU simulation moves and draws the particles.
//! Not reproduced: per-particle random sizes (the
//! sample mean is used), the random atlas frame (frame 0), the volume
//! shape's per-particle outward/around-axis directions (approximated by
//! their dominant direction), and force nodes of kinds 4, 6 and 7. The
//! shaft program premultiplies its emitted colour by a scrolling world-space
//! mask and soft-depth factor before it zeroes the outgoing coverage.
use crate::dc::{Dc, sid};
use anyhow::{Result, ensure};
use glam::{Mat4, Quat, Vec3};
use std::collections::HashMap;

const MAGIC: u16 = 0xde5c;
const VERSION: u16 = 8;
const FLAG_BURST: u32 = 0x4;
/// 0x769a98: keep the parent emitter's lifespan at -1 even for a finite rate curve.
const FLAG_REPEAT_EMISSION: u32 = 0x10;

#[derive(Clone, Debug, PartialEq)]
pub struct Ramp {
    /// Attribute slot whose fraction drives the ramp; `None` normalised age.
    pub input: Option<usize>,
    pub interpolation: u8,
    /// `{v0, v1, p0, p1}` segments.
    pub segments: Vec<[f32; 4]>,
}

impl Ramp {
    /// `v0 + (v1 − v0)·f(s)`, `s = (x − p0)/(p1 − p0)`; past the last
    /// segment its `v1` (`sub_438`, `sub_BB0`).
    pub fn eval(&self, x: f32) -> f32 {
        self.eval_segments(x, false)
    }

    /// Cull SPU 0xf5c8 → 0x6848 → 0x438: standard shader V5, not
    /// the spawn/update VM. Attribute phases retain the sign of their
    /// fractional part. A value below every segment falls through to the
    /// last segment's v1 (0x7b0); it neither wraps nor clips to v0.
    pub(crate) fn cull_vertex(&self, phase: f32, attrs: &[f32]) -> f32 {
        let x = self.input.and_then(|i| attrs.get(i)).map_or(phase, |v| v.fract());
        self.eval_segments(x, true)
    }

    fn eval_segments(&self, x: f32, require_lower_bound: bool) -> f32 {
        let Some(last) = self.segments.last() else { return 0. };
        for &[v0, v1, p0, p1] in &self.segments {
            if x < p1 && (!require_lower_bound || x >= p0) {
                let s = if p1 == p0 { 0. } else { ((x - p0) / (p1 - p0)).clamp(0., 1.) };
                let f = match self.interpolation {
                    0 => 0.,
                    2 => s * s,
                    3 => 1. - (1. - s) * (1. - s),
                    4 => 0.5 * (1. - (std::f32::consts::PI * s).cos()),
                    _ => s,
                };
                return v0 + (v1 - v0) * f;
            }
        }
        last[1]
    }
}

/// A looping piecewise cubic, segments `[t0, t1, a, b, c, d]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve(pub Vec<[f32; 6]>);

impl Curve {
    pub fn period(&self) -> f32 {
        self.0.last().map_or(0., |s| s[1])
    }

    /// Native spawn SPU 0x6818 tests flag 4. 0x67b8 sets the gate bit,
    /// 0x6e34 evaluates +0xc8 at the parent's current age, 0x6f44 clears
    /// the bit only on a zero sample. 0x6e4c suppresses a held nonzero
    /// gate; 0x6e50..98 emits floor(value) children on its rising edge.
    fn gated_births(&self)->Option<Vec<crysirror_vfx::Burst>>{
        if self.0.is_empty() || self.0[0][0]!=0. || self.0.windows(2).any(|s|s[0][1]!=s[1][0]){return None}
        let mut high=false; let mut result=Vec::new();
        for &[t,end,a,b,c,v] in &self.0 {
            if a!=0.||b!=0.||c!=0.||!v.is_finite()||!(0.0..=4096.).contains(&v)||!t.is_finite()||end<t{return None}
            if !high && v>=1. {result.push(crysirror_vfx::Burst{time:t,count:v as u32});}
            high=v!=0.;
        }
        (result.len()<=256 && self.period().is_finite() && self.period()>0.).then_some(result)
    }

    fn finite_births(&self)->Option<Vec<crysirror_vfx::Burst>>{
        if self.0.len()<2 || self.0[0][0]!=0. || self.0.windows(2).any(|s|s[0][1]!=s[1][0]){return None}
        let end=self.period();
        let mut total=0f64;let mut next=1u32;let mut births=Vec::new();
        for &[t0,t1,a,b,c,rate] in &self.0 {
            if a!=0.||b!=0.||c!=0.||!rate.is_finite()||rate<0.||t1<t0{return None}
            let end_count=total+f64::from(rate)*(f64::from(t1)-f64::from(t0));
            if end_count>256.{return None}
            while f64::from(next)<=end_count {
                let t=(f64::from(t0)+(f64::from(next)-total)/f64::from(rate)) as f32;
                // A schedule ends on an open boundary; carry the last
                // exact-end birth onto the final representable parent time.
                let time=t.min(f32::from_bits(end.to_bits().saturating_sub(1)));
                births.push(crysirror_vfx::Burst{time,count:1});next+=1;
            }
            total=end_count;
        }
        Some(births)
    }

    /// `((a·u + b)·u + c)·u + d` with `u = t − t0`, `t` wrapped by the last
    /// segment's end (`loc_7C8`).
    pub fn eval(&self, t: f32) -> f32 {
        let period = self.period();
        let t = if period > 0. { t.rem_euclid(period) } else { t };
        let Some(last) = self.0.last() else { return 0. };
        let s = self.0.iter().find(|s| t < s[1]).unwrap_or(last);
        let u = t - s[0];
        ((s[2] * u + s[3]) * u + s[4]) * u + s[5]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Life {
    Infinite,
    Fixed(f32),
    /// `L + U[0, 1)·R`.
    Random(f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Kind 0: a point at `offset` (spawner-local).
    Point { offset: Vec3, life: Life },
    /// Kind 1 volume emitter: `size` (full extents) about `offset`.
    Volume { kind: u8, offset: Vec3, size: Vec3, sweep:f32, euler_radians:Vec3 },
}

/// Birth velocity terms of the emitter shape (Maya emitter attributes,
/// exported field by field). Point shape (kind 0, `#1d9d708e`): +0x04 mode
/// (0 omni, 1 directional), +0x30 direction, +0x40 speed, +0x44 speed
/// random, +0x48 spread (fraction of 180°). Volume shape (kind 1,
/// `#aee75cf5`): fields use different semantics from points. Retail volume
/// job 0xbb38 resolves +0x40 axis, +0x50 per-term jitter, +0x54 isotropic,
/// +0x58 directed, +0x5c radial, +0x60 horizontal radial, +0x64 up,
/// +0x68 tangential. Legacy public field names retained for unsolved profiles.
/// Fields may be curve or ramp references (`sub_FE8`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launch {
    pub speed: f32,
    pub speed_random: f32,
    pub direction: Vec3,
    /// Point shape: spread as a fraction of 180°; 1 for omni.
    pub spread: f32,
    /// Volume shape terms.
    pub away_from_center: f32,
    pub away_from_axis: f32,
    pub along_axis: f32,
    pub around_axis: f32,
    pub random_direction: f32,
}

/// A force node (+0xf0.., the first +0x9f; Maya fields): `{kind, 0,
/// magnitude +0x8, …, max distance +0x10 (−1 unlimited), position +0x20,
/// …, direction or frequency +0x50}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    /// Kind 2: drag of `magnitude`.
    Drag(f32),
    /// Kind 3: gravity along `direction`.
    Gravity { magnitude: f32, direction: Vec3 },
    /// Kind 8: turbulence of `magnitude` and `frequency`.
    Turbulence { magnitude: f32, frequency: f32 },
    /// Kind 5: a radial field about `position` within `max_distance`.
    Radial { magnitude: f32, position: Vec3, max_distance: f32 },
    /// Kinds 0, 1 (the always-first `{1, 1.0}` node), 4, 6, 7: not
    /// mapped.
    Other(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorSource {
    Constant(f32),
    Attribute(usize),
    Ramp(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub name: String,
    pub flags: u32,
    /// Render orientation 0–7 (`sub_4710` of the cull job).
    pub orientation: u8,
    /// Descriptor +0x48 low nibble. The cull job maps 3 to main-pass
    /// buckets 0–2 by distance; 4/5 draw directly after/before the composite.
    pub pass_bucket: u8,
    /// Native per-emitter-with-priorities key, descriptor +0x4A low 7 bits.
    pub sort_priority:u8,
    pub material: u32,
    /// Attribute name `StringId` → slot.
    pub slots: HashMap<u32, usize>,
    /// Render-map inputs for RGBA. A descriptor can bind a ramp or a
    /// constant directly even when it allocates no particle alpha slot.
    pub color_sources: [Option<ColorSource>; 4],
    pub shader_sources: [Option<ColorSource>; 4],
    /// Retail type-8 non-sprite packet: XYZ, RGB and diameter. These are
    /// explicit register mappings, not an effect-name or material heuristic.
    pub light_map:Option<[usize;7]>,
    pub constants: Vec<f32>,
    pub curves: Vec<Curve>,
    pub ramps: Vec<Ramp>,
    pub spawn: Vec<[u8; 4]>,
    pub update: Vec<[u8; 4]>,
    /// Raw +0xc8 parameter.
    pub emission: f32,
    pub shape: Shape,
    pub launch: Launch,
    pub fields: Vec<Field>,
}

/// Per-particle state of the interpreter.
#[derive(Clone, Debug)]
pub struct Particle {
    pub attrs: Vec<f32>,
    pub seed: u16,
}

/// Times an evaluation reads (seconds).
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    pub age: f32,
    pub effect_time: f32,
    pub dt: f32,
}

impl Effect {
    /// One resident stationary point-particle, the form used by the blast.
    /// More complex fountains of moving lights need individual particle state.
    pub fn stationary_light(&self)->bool{
        self.light_map.is_some() && matches!(self.shape,Shape::Point{life:Life::Infinite,..}) &&
            self.flags & FLAG_BURST !=0 && (self.param(self.emission,0.)-1.).abs()<0.001 &&
            self.launch.speed==0. && self.launch.speed_random==0.
    }

    /// The emitter's +0xc8 timeline ends permission to produce children. A
    /// light already emitted uses its own post-spawn-program lifespan, not
    /// that parent endpoint (the steady flicker uses -1, blast uses 1.8 s).
    pub fn stationary_child_lifespan(&self,seed:u16)->f32{
        let p=self.birth(seed);
        self.slot("lifespan").and_then(|s|p.attrs.get(s)).copied().unwrap_or(-1.)
    }

    pub fn light_sample(&self,seed:u16,age:f32,dt:f32,tint:[f32;3],scale:f32)->Option<([f32;3],[f32;3],f32)>{
        let map=self.light_map?;let mut p=self.birth(seed);
        self.run(&self.update,&mut p,Clock{age,effect_time:age,dt});
        let read=|k:usize|p.attrs.get(map[k]).copied().unwrap_or(0.);
        let xyz=std::array::from_fn(|k|read(k));let rgb=std::array::from_fn(|k|(read(3+k)*tint[k]).max(0.));
        // SPU light packet +0xc takes 0.5 * map register 16.x at
        // 0xa6a8..0xa6e0 (plus the attachment scale when enabled).
        Some((xyz,rgb,(0.5*read(6)*scale).max(0.)))
    }

    pub fn slot(&self, name: &str) -> Option<usize> {
        self.slots.get(&sid(name)).copied()
    }

    /// A float parameter: a constant or a ramp/curve reference.
    pub fn param(&self, v: f32, time: f32) -> f32 {
        if v >= 2f32.powi(64) {
            self.curves.get((v / 2f32.powi(64) - 0.5) as usize).map_or(0., |c| c.eval(time))
        } else if v >= 2f32.powi(63) {
            self.ramps.get((v / 2f32.powi(63) - 0.5) as usize).map_or(0., |r| r.eval(0.))
        } else {
            v
        }
    }

    /// 0x769a98 passes the rate operand (+0xc8) to 0x8ceac8: the last
    /// end-time lane of the last cubic sets the **parent emitter's** lifespan,
    /// independently of each child particle's lifetime. The named lifespan
    /// attribute is -1 for constants, zero periods, or the repeat flag.
    pub fn emission_span(&self) -> (f32, bool) {
        let period = (self.emission >= 2f32.powi(64))
            .then(|| self.curves.get((self.emission / 2f32.powi(64) - 0.5) as usize))
            .flatten().map_or(0., Curve::period);
        if period > 0. {
            (period.max(1. / 300.), self.flags & FLAG_REPEAT_EMISSION != 0)
        } else {
            (1., true)
        }
    }

    /// Exact threshold crossings of a non-repeating, stepped particles/sec
    /// curve. Preserve subframe carry across rate changes and zero intervals;
    /// distributing an averaged rate over the parent lifetime loses the cue.
    fn one_shot_steps(&self)->Option<Vec<crysirror_vfx::Burst>>{
        if self.flags&(FLAG_BURST|FLAG_REPEAT_EMISSION)!=0 || self.emission<2f32.powi(64){return None;}
        let c=self.curves.get((self.emission/2f32.powi(64)-0.5) as usize)?;
        c.finite_births()
    }

    /// Run `program` on a particle (`sub_12E0`). The random state restarts
    /// from the particle's seed on every run, so the update program
    /// re-draws the spawn program's per-particle values in order.
    pub fn run(&self, program: &[[u8; 4]], p: &mut Particle, clock: Clock) {
        let mut r = [0f32; 16];
        let mut rng = p.seed;
        let lifespan = self.slot("lifespan").and_then(|s| p.attrs.get(s)).copied().unwrap_or(-1.);
        let t = if lifespan > 0. { clock.age / lifespan } else { 0. };
        let attr = |p: &Particle, i: usize| p.attrs.get(i).copied().unwrap_or(0.);
        for &[op, dest, a, c] in program {
            let (d, a, b, lo) = (usize::from(dest & 15), usize::from(a), usize::from(c >> 4), usize::from(c & 15));
            let ra = r[a & 15];
            let v = match op {
                0 => attr(p, a),
                1 => self.ramps.get(a + b).map_or(0., |ramp| ramp.eval(ramp.input.map_or(t, |i| attr(p, i).rem_euclid(1.)))),
                2 => {
                    if let Some(x) = p.attrs.get_mut(usize::from(dest)) {
                        *x = ra;
                    }
                    continue;
                }
                3 => ra,
                4 => ra + r[b],
                5 => ra - r[b],
                6 => ra * r[b],
                7 => ra / r[b],
                8 => {
                    if r[b] == 0. { 0. } else { ra % r[b] }
                }
                9 => self.constants.get(a).copied().unwrap_or(0.),
                10 => match a {
                    0 => clock.effect_time,
                    1 => clock.dt,
                    2 => clock.age,
                    _ => 0.,
                },
                11 | 12 => 0.,
                13 => clock.effect_time,
                14 => clock.age,
                15 => {
                    let u = f32::from(rng) / 65536.;
                    rng = rng.wrapping_mul(0x6255).wrapping_add(0x3619);
                    ra + u * (r[b] - ra)
                }
                16 | 17 => {
                    let span = r[b] - ra;
                    let s = if span == 0. { 0. } else { ((r[lo] - ra) / span).clamp(0., 1.) };
                    if op == 16 { s * s * (3. - 2. * s) } else { s }
                }
                18 => ra.max(r[lo]).min(r[b]),
                19 => (ra * ra + r[b] * r[b] + r[lo] * r[lo]).sqrt(),
                20 => {
                    if ra == 0. { 0. } else { ra.signum() }
                }
                21 => ra.sin(),
                22 => ra.cos(),
                _ => continue,
            };
            r[d] = if v.is_finite() { v } else { 0. };
        }
        p.seed = rng;
    }

    /// A new particle after the shape's lifespan and the spawn program.
    pub fn birth(&self, seed: u16) -> Particle {
        let slots = self.slots.values().copied().max().map_or(0, |m| m + 1);
        let mut p = Particle { attrs: vec![0.; slots], seed };
        let lifespan = match &self.shape {
            Shape::Point { life: Life::Fixed(l), .. } => *l,
            Shape::Point { life: Life::Random(l, r), .. } => l + f32::from(seed) / 65536. * r,
            _ => -1.,
        };
        if let Some(s) = self.slot("lifespan") {
            p.attrs[s] = lifespan;
        }
        self.run(&self.spawn, &mut p, Clock::default());
        p.seed = seed;
        p
    }
}

/// Every effect group and descriptor of a particle module.
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub groups: HashMap<u32, Vec<u32>>,
    pub effects: HashMap<u32, Effect>,
}

impl Library {
    pub fn parse(name: &str, bytes: &[u8]) -> Result<Self> {
        let mut dc = Dc::default();
        let module = dc.load(sid(name), bytes)?.clone();
        let m = &dc.mem;
        let mut out = Self::default();
        for (n, a) in &module.entries {
            let kind = m.type_of(*a).ok();
            if kind == Some(sid("effect-group-desc")) {
                let count = m.u32(a + 0xc)?;
                ensure!(count <= 256, "ND effect group size");
                let array = m.u32(a + if dc.uc3 { 0x18 } else { 0x14 })?;
                out.groups.insert(*n, (0..count).map(|i| m.u32(array + 4 * i)).collect::<Result<_>>()?);
            } else if kind == Some(sid("particle-effect-desc")) {
                if let Some(e) = effect(&dc, *a, *n)? {
                    out.effects.insert(*n, e);
                }
            }
        }
        Ok(out)
    }

    pub fn extend(&mut self, other: Self) {
        self.groups.extend(other.groups);
        self.effects.extend(other.effects);
    }
}

fn u8_at(dc: &Dc, at: u32) -> Result<u8> {
    Ok(dc.mem.bytes(at, 1)?[0])
}

fn u16_at(dc: &Dc, at: u32) -> Result<u16> {
    let b = dc.mem.bytes(at, 2)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn vec3(dc: &Dc, at: u32) -> Result<Vec3> {
    Ok(Vec3::new(dc.mem.f32(at)?, dc.mem.f32(at + 4)?, dc.mem.f32(at + 8)?))
}

/// UC3's bitmap modules store a descriptor with a 12-byte prefix.
/// v14 moves the array counts to +120 and the relocated arrays to +134.
/// The arrays themselves retain the v8 cubic, ramp, map and VM encodings.
fn effect(dc: &Dc, p: u32, symbol: u32) -> Result<Option<Effect>> {
    let m = &dc.mem;
    let v14 = dc.uc3;
    let at = |old, new| p + if v14 { new } else { old };
    let header = at(0, 0xc);
    ensure!(u16_at(dc, header)? == MAGIC, "ND particle descriptor magic");
    let version = u16_at(dc, header + 2)?;
    if v14 {
        ensure!(version == 14 && m.u32(p + 0x14)? == symbol, "unsupported particle descriptor {symbol:08x} version {version}");
    } else if version != VERSION {
        return Ok(None);
    }
    let curves = {
        let (heads, bodies) = (m.u32(at(0x30, 0x134))?, m.u32(at(0x34, 0x138))?);
        (0..u32::from(u16_at(dc, at(0x24, 0x120))?))
            .map(|i| {
                let (n, first) = (u32::from(u16_at(dc, heads + 4 * i)?), u32::from(u16_at(dc, heads + 4 * i + 2)?));
                ensure!(n <= 64, "ND particle curve size");
                let mut segments = Vec::new();
                for k in first..first + n {
                    let w = |j: u32| m.f32(bodies + 96 * k + 4 * j);
                    for j in 0..4 {
                        // Bodies pad unused segments with empty ranges.
                        if w(4 + j)? > w(j)? || (k == first && j == 0) {
                            segments.push([w(j)?, w(4 + j)?, w(8 + j)?, w(12 + j)?, w(16 + j)?, w(20 + j)?]);
                        }
                    }
                }
                Ok(Curve(segments))
            })
            .collect::<Result<Vec<_>>>()?
    };
    let ramps = {
        let (heads, keys) = (m.u32(at(0x38, 0x13c))?, m.u32(at(0x3c, 0x140))?);
        (0..u32::from(u16_at(dc, at(0x28, 0x124))?))
            .map(|i| {
                let (input, n, h) = (u8_at(dc, heads + 4 * i)?, u32::from(u8_at(dc, heads + 4 * i + 1)?), u16_at(dc, heads + 4 * i + 2)?);
                let first = u32::from(h & 0x1fff);
                let segments = (first..first + n).map(|k| Ok([m.f32(keys + 16 * k)?, m.f32(keys + 16 * k + 4)?, m.f32(keys + 16 * k + 8)?, m.f32(keys + 16 * k + 12)?])).collect::<Result<Vec<_>>>()?;
                Ok(Ramp { input: (input != 0xff).then_some(usize::from(input)), interpolation: (h >> 13) as u8, segments })
            })
            .collect::<Result<Vec<_>>>()?
    };
    let table = m.u32(at(0xa4, 0x150))?;
    let mut slots = HashMap::new();
    for i in 0..u32::from(u8_at(dc, at(0x9b, 0x12c))?) {
        let slot = m.u32(table + 8 * i + 4)? as i32;
        if (0..256).contains(&slot) {
            slots.insert(m.u32(table + 8 * i)?, slot as usize);
        }
    }
    let program = |count: u32, at: u32| -> Result<Vec<[u8; 4]>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let base = m.u32(at)?;
        (0..count).map(|i| Ok(m.bytes(base + 4 * i, 4)?.try_into()?)).collect()
    };
    // SPU particle-cull job, map parameters: source 1 retains the
    // immediate, 2 reads an attribute and 3 evaluates ramp[index+lane]
    // (jump table at file offset 0x4ce4). Colour is destination 4.
    let mut color_sources = [None; 4];
    let mut shader_sources = [None; 4];
    let mut light_map=None;
    let headers = m.u32(at(0x58, 0x148))?;
    let parameters = m.u32(at(0x5c, 0x14c))?;
    let count = u32::from(u16_at(dc, at(0x4e, 0x12a))?);
    for i in 0..u32::from(u8_at(dc, at(0x4d, 0x128))?) {
        let header = m.bytes(headers + 4 * i, 4)?;
        if header[0]==8 && header[1]==8 {
            // The cull job at 0x14588 tests type 8 before 0x9ba8 verifies
            // exactly this ordered XYZ/RGB(A)/extent register shape.
            let mut bind=[usize::MAX;7];
            let mut ok=true;
            for (j,&(dst,c)) in [(0,0),(0,1),(0,2),(4,0),(4,1),(4,2),(4,3),(16,0)].iter().enumerate(){
                let row=u32::from(header[3])+j as u32;ensure!(row<count,"ND light map outside parameter table");
                let a=parameters+8*row;let v=m.f32(a)?;let q=m.bytes(a+4,4)?;
                if j==6 {ok &= q==[1,0,dst,c] && v==1.;}
                else {
                    ok &= q==[2,0,dst,c] && v>=0. && v<256. && v.fract()==0.;
                    bind[j.min(6)]=v as usize;
                }
            }
            if ok {light_map=Some(bind);}
        }
        if !(5..=7).contains(&header[0]) && header[0] != 1 { continue; }
        let first = u32::from(header[3]);
        let end = first + u32::from(header[1]);
        ensure!(end <= count, "ND particle colour map outside parameter table");
        for j in first..end {
            let at = parameters + 8 * j;
            let binding = m.bytes(at + 4, 4)?;
            let dest=match (header[0],binding[2]) {
                (5..=7,4)=>&mut color_sources, (1,5)=>&mut shader_sources, _=>continue,
            };
            let channel = usize::from(binding[3]);
            ensure!(channel < 4, "ND particle colour channel");
            let value = m.f32(at)?;
            ensure!(value.is_finite(), "ND particle colour map value");
            dest[channel] = Some(match binding[0] {
                1 => ColorSource::Constant(value),
                2 if (0.0..256.0).contains(&value) => ColorSource::Attribute(value as usize),
                3 if value >= 0.0 && value < ramps.len() as f32 => {
                    let index = value as usize + usize::from(binding[1]);
                    if binding[2]==5 && index>=ramps.len(){continue;}
                    ensure!(index < ramps.len(), "ND particle colour ramp");
                    ColorSource::Ramp(index)
                }
                _ if binding[2]==5 => continue, // Other custom streams do not use this density program.
                kind => anyhow::bail!("ND particle colour source {kind} with value {value}"),
            });
        }
    }
    let constants = {
        let base = m.u32(at(0xb0, 0x15c))?;
        (0..u32::from(u8_at(dc, at(0x9e, 0x12f))?)).map(|i| m.f32(base + 4 * i)).collect::<Result<Vec<_>>>()?
    };
    let sh = m.u32(at(0xec, 0x160))?;
    let shape = if m.u32(sh)? == 0 {
        let life = match u8_at(dc, sh + 5)? {
            0 => Life::Infinite,
            1 => Life::Random(m.f32(sh + 0x54)?, m.f32(sh + 0x58)?),
            _ => Life::Fixed(m.f32(sh + 0x54)?),
        };
        Shape::Point { offset: vec3(dc, sh + 0x10)?, life }
    } else {
        Shape::Volume { kind: u8_at(dc, sh + 4)?, sweep:m.f32(sh+8)?, euler_radians:vec3(dc,sh+0x20)?, offset: vec3(dc, sh + 0x10)?, size: vec3(dc, sh + 0x30)? }
    };
    let launch = if m.u32(sh)? == 0 {
        let omni = u8_at(dc, sh + 4)? == 0;
        Launch { speed: m.f32(sh + 0x40)?, speed_random: m.f32(sh + 0x44)?, direction: vec3(dc, sh + 0x30)?, spread: if omni { 1. } else { m.f32(sh + 0x48)? }, ..Default::default() }
    } else {
        let f = |o: u32| m.f32(sh + o);
        Launch {
            speed: f(0x50)?,
            speed_random: f(0x54)?,
            direction: vec3(dc, sh + 0x40)?,
            spread: 0.,
            away_from_center: f(0x58)?,
            away_from_axis: f(0x5c)?,
            along_axis: f(0x60)?,
            around_axis: f(0x64)?,
            random_direction: f(0x68)?,
        }
    };
    let mut fields = Vec::new();
    // v14 stores field data separately. Do not walk it as v8 pointers.
    if !v14 {
        for k in 0..u32::from(u8_at(dc, p + 0x9f)?).min(7) {
            let q = m.u32(p + 0xf0 + 4 * k)?;
            if q == 0 {
                continue;
            }
            let magnitude = m.f32(q + 8)?;
            fields.push(match m.u32(q)? {
                2 => Field::Drag(magnitude),
                3 => Field::Gravity { magnitude, direction: vec3(dc, q + 0x50)? },
                8 => Field::Turbulence { magnitude, frequency: m.f32(q + 0x50)? },
                5 => Field::Radial { magnitude, position: vec3(dc, q + 0x20)?, max_distance: m.f32(q + 0x10)? },
                other => Field::Other(other),
            });
        }
    }
    let emission = m.f32(at(0xc8, 0x44))?;
    Ok(Some(Effect {
        launch,
        fields,
        name: if v14 { format!("particle-{symbol:08x}") } else { m.cstr(m.u32(p + 0x10)?).unwrap_or_default() },
        // Only map the looping rate envelope for continuous v14 roots.
        flags: if v14 {
            if emission >= 2f32.powi(64) && m.u32(p + 0x28)? & 2 != 0 { FLAG_REPEAT_EMISSION } else { 0 }
        } else { m.u32(p + 0x44)? },
        orientation: if v14 { 0 } else { u8_at(dc, p + 0x4c)? },
        pass_bucket: if v14 { 3 } else { u8_at(dc, p + 0x48)? & 15 },
        sort_priority: if v14 { 0 } else { (u16_at(dc,p+0x4a)?&127)as u8 },
        material: m.u32(at(0x60, 0x34))?,
        slots,
        color_sources, shader_sources, light_map,
        constants,
        curves,
        ramps,
        spawn: program(u32::from(u8_at(dc, at(0x9c, 0x12d))?), at(0xa8, 0x154))?,
        update: program(u32::from(u8_at(dc, at(0x9d, 0x12e))?), at(0xac, 0x158))?,
        emission,
        shape,
    }))
}

/// A particle material of `particle.pak`'s `MATERIAL_TABLE_1` (+0xc record
/// count, +0x20 record pointers, record +0x18 `StringId`).
#[derive(Clone, Debug, PartialEq)]
pub struct VolumePass {
    pub linear_heat:bool,
    /// Physical pass sampler slots in hot RGB / displacement / heat height /
    /// spherical normal / detail normal / radial / cellular order.
    pub slots:[usize;7], pub uv:[[f32;4];5], pub params:[[f32;4];6],
}
/// Ambient-tinted smoke, with two reads of one offset map, radial attenuation
/// of UV distortion and separate (unwarped colour is not an opacity mask).
#[derive(Clone,Debug,PartialEq)]
pub struct WispyPass { pub slots:[usize;4], pub uv:[[f32;4];3], pub warp:[f32;4] }
/// Verified source slots of original FP73. This describes the material only:
/// it writes the distortion target *only* when submitted to native bucket 6.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BillowSourcePass {
    pub color_slot: usize,
    pub mask_slot: usize,
    pub current_depth_unit: u16,
    pub depth_blend: f32,
}

#[derive(Clone,Debug,PartialEq)]
pub struct ParticleMaterial {
    pub billow_source: Option<BillowSourcePass>,
    pub volume:Option<VolumePass>,
    pub wispy:Option<WispyPass>,
    pub name: String,
    /// Pass 0's sampler texture IDs.
    pub samplers: Vec<u32>,
    /// Pass 0's colour blend factors (pass data +0x30, `u16` source and
    /// destination in GL enumerants: 1 ONE, 0x303 ONE_MINUS_SRC_ALPHA).
    pub blend: (u16, u16),
    /// Soft-particle distance: the fragment program divides the scene
    /// depth difference by `g_fDepthBlend` (`DIV_SAT`; 0.5 m on
    /// `godrays-fog`).
    pub depth_blend: Option<f32>,
    /// World-space scrolling mask from the shaft vertex program.
    pub fog_scroll: Option<[f32; 4]>,
    /// The shader multiplies emitted RGB by computed mask * depth, and
    /// explicitly writes zero coverage (the background remains visible).
    pub masked_additive_rgb: bool,
    pub premultiplied_coverage: bool,
    /// Native vertex constant C467 multiplies V4.rgb on supported radiance programs.
    pub tint_vertex_color: bool,
    /// Exact VP/FP pair that reads the independent group-2 forward fog bank.
    pub forward_density_fog: bool,
    /// (hardware units -> pass samplers, scale.xy/offset.xy, distortion/alpha intensity).
    pub distorted: Option<([usize;3],[f32;4],[f32;2])>,
}

pub fn materials(p: &crate::mesh::Loaded, payload: usize) -> Result<HashMap<u32, ParticleMaterial>> {
    let count = p.u32(payload + 0xc)? as usize;
    ensure!(count <= 4096, "ND material table size");
    let array = p.ptr(payload + 0x20)?;
    let mut out = HashMap::new();
    for i in 0..count {
        let Ok(m) = p.ptr(array + 4 * i) else { continue };
        let Ok(material) = crate::mesh::material(p, m) else { continue };
        let data = p.ptr(p.ptr(m + 0x10)?).and_then(|pass| p.ptr(pass + 0x10))?;
        let depth_blend = crate::rsx::material_constant(p, data, "g_fDepthBlend").ok().flatten().map(|v| v[0]).filter(|v| v.is_finite() && *v > 0.);
        let fog_scroll = crate::rsx::material_constant(p, data, "g_fTransparencyFogScroll").ok().flatten()
            .filter(|v| v.iter().all(|c| c.is_finite()) && v[3] > 0.);
        let program=crate::rsx::pass_program(p,data).unwrap_or_default();
        let masked_additive_rgb = fog_scroll.is_some() && masked_soft_additive_program(&program);
        let premultiplied_coverage=stores_premultiplied_coverage(&program);
        let distorted=distorted_density_pass(p,data,&program)?;
        let volume=lit_volume_pass(p,data,&program)?;
        let tint_vertex_color=distorted.is_some() && crate::rsx::binding_names(p,data)?.iter().any(|n|n=="g_particleTint");
        out.insert(p.u32(m + 0x18)?, ParticleMaterial {forward_density_fog:distorted.is_some() && exact_forward_density_program(p,payload,data)?,billow_source:billow_source_pass(p,payload,data,depth_blend)?,tint_vertex_color,wispy:wispy_pass(p,data,&program)?,volume, distorted,premultiplied_coverage, masked_additive_rgb, name: material.name, samplers: material.samplers, blend: (p.u16(data + 0x30)?, p.u16(data + 0x32)?), depth_blend, fog_scroll });
    }
    Ok(out)
}

/// FP70 original 01A0..0360 consumes clip W, world Y, two separate fog curves,
/// and filterable vertex colour. Distinguish it from merely having three taps.
fn exact_forward_density_program(p:&crate::mesh::Loaded,table:usize,data:usize)->Result<bool>{
    let ix=usize::from(p.u16(data)?);
    if ix>=p.u32(table+8)? as usize{return Ok(false)}
    let row=p.ptr(table+28)?+16*ix;let vp=p.ptr(row+8)?;let fp=p.ptr(row+12)?;
    if p.u16(vp)?!=20||p.u32(vp+4)?!=0x33||p.u32(fp)?!=0x3f0||p.u32(fp+20)?!=10{return Ok(false)}
    let hash=|start:usize,len:usize|p.data.get(start..start+len).map(|b|
        b.iter().fold(0xcbf29ce484222325u64,|a,v|(a^u64::from(*v)).wrapping_mul(0x100000001b3)));
    Ok(hash(vp+p.u32(vp+16)? as usize,320)==Some(0xdca9b96a50a9c55a)
        &&hash(fp+p.u32(fp+16)? as usize,0x3f0)==Some(0x59d3753ac70f5455))
}

/// Only claim an executable that we have independently replayed. Material
/// names, row indices and whether an effect looks like smoke are not signatures.
fn billow_source_pass(p: &crate::mesh::Loaded, table: usize, data: usize, depth_blend: Option<f32>) -> Result<Option<BillowSourcePass>> {
    let Some(depth_blend) = depth_blend else { return Ok(None) };
    let ix = usize::from(p.u16(data)?);
    if ix >= p.u32(table + 8)? as usize { return Ok(None); }
    let programs = p.ptr(table + 28)? + ix * 16;
    let (Ok(vp),Ok(fp)) = (p.ptr(programs + 8),p.ptr(programs + 12)) else {return Ok(None)};
    if p.u16(vp)? != 17 || p.u32(vp + 4)? != 0x13 || p.u32(fp)? != 0x360
        || p.u32(vp + 20)? != 1 || p.u32(vp + 24)? != 464
        || p.u32(fp + 20)? != 7
    { return Ok(None); }
    let hash = |start: usize, len: usize| p.data.get(start..start+len).map(|b|
        b.iter().fold(0xcbf29ce484222325u64, |h,v| (h ^ u64::from(*v)).wrapping_mul(0x100000001b3)));
    if hash(vp + p.u32(vp + 16)? as usize,17*16) != Some(0xf4696cca5de026e5)
        || hash(fp + p.u32(fp + 16)? as usize,0x360) != Some(0x39111b1708be14e3)
    { return Ok(None); }
    // The VP reads c464.x (zero) for its secondary-colour output.
    let constants = (vp + 28 + 15) & !15;
    if [0,1,2,3].map(|i|p.u32(constants + 4*i).ok()) != [0.,0.0999755859375,0.,0.].map(|v:f32|Some(v.to_bits())) {
        return Ok(None);
    }
    let rows = p.ptr(data + 20)?;
    let slots = p.ptr(data + 24)?;
    let mut color = None;
    let mut mask = None;
    let mut depth = None;
    for i in 0..usize::from(p.u16(data+10)?) {
        let r = rows+16*i;
        let unit = p.u16(r)?;
        match (p.u16(r+6)?,unit) {
            (0x201,11) => {
                let s = p.ptr(r+8)?;
                if p.data.get(s..s+26) == Some(b"CurrentDepthBufferSampler\0") { depth=Some(unit); }
            }
            (0x202,0 | 1) => {
                let slot = p.u32(r+12)? as usize;
                if slot >= usize::from(p.u16(data+12)?) { return Ok(None); }
                let bits = p.data.get(slots+16*slot+13).map(|v|v & 0x70);
                if unit==1 && bits==Some(0x70) { color=Some(slot); }
                if unit==0 && bits==Some(0) { mask=Some(slot); }
            }
            _ => (),
        }
    }
    Ok(match (color,mask,depth) {
        (Some(color_slot),Some(mask_slot),Some(current_depth_unit)) if color_slot != mask_slot =>
            Some(BillowSourcePass { color_slot,mask_slot,current_depth_unit,depth_blend }),
        _ => None,
    })
}

/// Bind the actual program signature, including explicit LOD taps, not texture
/// filename substrings. T6 and T7 must alias the same cellular input here.
fn wispy_pass(p:&crate::mesh::Loaded,data:usize,ops:&[crate::rsx::Instruction])->Result<Option<WispyPass>>{
    let taps:Vec<_>=ops.iter().filter(|v|matches!(v.op,0x17|0x2f)).map(|v|v.texture).collect();
    if taps!=[0,1,11,2,4,3] || !stores_premultiplied_coverage(ops){return Ok(None)}
    let get=|n:&str|crate::rsx::material_constant(p,data,n)?.map(|v|v[0]).filter(|v|v.is_finite()).ok_or_else(||anyhow::anyhow!("missing wispy pass parameter {n}"));
    let mut uv=[[0.;4];3];for i in 0..3{for(j,field)in["ScaleU","ScaleV","TransRateU","TransRateV"].iter().enumerate(){if i>0||j<2 {uv[i][j]=get(&format!("g_fColor{}{field}",i+1))?;}}}
    let warp=[get("g_fDistScaleX")?,get("g_fDistScaleY")?,get("g_fDistOffsetX")?,get("g_fDistOffsetY")?];
    let table=p.ptr(data+20)?;let slots=usize::from(p.u16(data+12)?);let mut m=[usize::MAX;5];
    for j in 0..usize::from(p.u16(data+10)?){let row=table+16*j;let u=usize::from(p.u16(row)?);
        if p.u16(row+6)?==0x202 && u<5 {m[u]=p.u32(row+12)? as usize;}}
    if m.iter().any(|&v|v>=slots)||m[0]!=m[1]{return Ok(None)}
    let sam=p.ptr(data+24)?;
    for (unit,slot) in m.iter().enumerate(){
        if (p.data[sam+16*slot+13]&0x70)!=if matches!(unit,0|1|3){0x70}else{0}{return Ok(None)}
    }
    Ok(Some(WispyPass{slots:[m[3],m[0],m[2],m[4]],uv,warp}))
}
fn lit_volume_pass(p:&crate::mesh::Loaded,data:usize,ops:&[crate::rsx::Instruction])->Result<Option<VolumePass>>{
    let taps:Vec<_>=ops.iter().filter(|v| matches!(v.op,0x17|0x2f)).map(|v|v.texture).collect();
    let linear_heat=taps==[3,6,11,4,5,0,7,1,2];
    if (!linear_heat && taps!=[0,5,6,2,7,3,11,4,1]) || !stores_premultiplied_coverage(ops){return Ok(None)}
    // This variant reads the computed lighting height directly, not through a
    // per-birth smoothstep. Verify the distinct executable, not a texture name.
    if linear_heat && (crate::rsx::material_constant(p,data,"g_fStepWidth")?.is_some() ||
        !crate::rsx::binding_names(p,data)?.iter().any(|x|x=="g_particleAmbient")){return Ok(None)}
    let get=|n:&str|crate::rsx::material_constant(p,data,n)?.filter(|v|v.iter().all(|x|x.is_finite())).ok_or_else(||anyhow::anyhow!("missing volume pass parameter {n}"));
    let mut uv=[[0.;4];5];
    for (j,n) in ["Color1","Mask2","Mask3","Mask4","Norm2"].iter().enumerate(){
        for (k,x) in ["ScaleU","ScaleV","TransRateU","TransRateV"].iter().enumerate(){uv[j][k]=get(&format!("g_f{n}{x}"))?[0];}
    }
    let params=[[get("g_fHeight1Scale")?[0],get("g_fHeight1Bias")?[0],get("g_sphereNormScale")?[0],if linear_heat {0.}else{get("g_fStepWidth")?[0]}], get("g_fLocalLightColor")?,get("g_fLocalLightDirection")?,get("g_smokeColor")?,get("g_fireColor")?,get("g_coolingMaskMul")?];
    if !linear_heat && params[0][3]<=0.{return Ok(None)}
    let table=p.ptr(data+20)?;let count=usize::from(p.u16(data+12)?);
    let mut map=[usize::MAX;8];
    for j in 0..usize::from(p.u16(data+10)?){
        let row=table+16*j;let unit=usize::from(p.u16(row)?);
        if p.u16(row+6)?==0x202 && unit<8{map[unit]=p.u32(row+12)? as usize;}
    }
    if map.iter().any(|k|*k>=count)||map[6]!=map[7]{return Ok(None)}
    let sam=p.ptr(data+24)?;
    for (unit,slot) in map.iter().enumerate(){
        let gamma=p.data[sam+16*slot+13]&0x70;
        if gamma!=if unit==1{0x70}else{0}{return Ok(None)}
    }
    Ok(Some(VolumePass{linear_heat,slots:[1,0,2,3,4,5,6].map(|u|map[u]),uv,params}))
}

/// Native FP: three explicit-LOD masks, centered by V5.y/w, the last tap
/// at displaced base UV, MAD edge*density - vertex.a, saturated alpha gain,
/// then multiply RGB only and output zero alpha. Binding +12 is a slot, not
/// an implied unit or the record's position.
fn distorted_density_pass(p:&crate::mesh::Loaded,data:usize,ops:&[crate::rsx::Instruction])->Result<Option<([usize;3],[f32;4],[f32;2])>> {
    let units:Vec<_>=ops.iter().filter(|v|v.op==0x2f).map(|v|v.texture).collect();
    let [..,density,_,_,clear,gain,rgb,limit]=ops else{return Ok(None)};
    if units!=[0,1,2] || density.op!=4 || !density.sources[2].negate ||
       clear.op!=1 || !clear.half || clear.dst!=0 || clear.mask!=[false,false,false,true] ||
       clear.constant!=Some([0.;4]) || gain.op!=2 || !gain.saturate || rgb.op!=2 || limit.op!=9 {
        return Ok(None)
    }
    let mut constants=[0.;6];
    for (k,name) in ["g_fBaseUvScaleX","g_fBaseUvScaleY","g_fBaseUvOffsetX","g_fBaseUvOffsetY","g_fDistScale","g_fAlphaIntensity"].iter().enumerate(){
        let Some(v)=crate::rsx::material_constant(p,data,name)? else{return Ok(None)};
        if !v[0].is_finite(){return Ok(None)}constants[k]=v[0];
    }
    let tab=p.ptr(data+20)?;let n=usize::from(p.u16(data+10)?);let count=usize::from(p.u16(data+12)?);
    let mut slots=[usize::MAX;3];
    for i in 0..n{let k=tab+16*i;let u=usize::from(p.u16(k)?);if p.u16(k+6)?==0x202 && u<3{slots[u]=p.u32(k+12)? as usize;}}
    if slots.iter().any(|s|*s>=count){return Ok(None)}
    Ok(Some((slots,constants[..4].try_into().unwrap(),[constants[4],constants[5]])))
}

/// Sample the four shader parameter curves through the original spawn and
/// update program. As with colour/size in the shared bridge we retain a
/// life profile over the deterministic birth population, not one random particle.
pub fn shader_profile(effect:&Effect)->Option<[[f32;4];16]>{
    shader_profile_mask(effect,15)
}
pub fn shader_profile_mask(effect:&Effect,mask:u8)->Option<[[f32;4];16]>{
    if effect.shader_sources.iter().enumerate().any(|(i,s)|mask&(1<<i)!=0 && s.is_none()){return None}
    let life=effect.slot("lifespan")?;
    let born:Vec<_>=(0..SAMPLES).map(|i|effect.birth(i.wrapping_mul(0x9e37).wrapping_add(0x7f4a))).collect();
    Some(std::array::from_fn(|step|{
        let t=step as f32 / 15.;let mut sum=[0.;4];
        for q in &born{
            let mut p=q.clone();let age=t*p.attrs.get(life).copied().unwrap_or(0.).max(0.);
            effect.run(&effect.update,&mut p,Clock{age,effect_time:age,dt:1./30.});
            for (k,src) in effect.shader_sources.iter().enumerate(){
                let Some(src)=src else{continue};
                sum[k]+=match *src{ColorSource::Constant(v)=>v,ColorSource::Attribute(i)=>p.attrs.get(i).copied().unwrap_or(0.),
                  ColorSource::Ramp(i)=>effect.ramps[i].cull_vertex(t,&p.attrs)};
            }
        }
        sum.map(|v|v/SAMPLES as f32)
    }))
}

/// A finite native effect has a separate particle VM and four custom
/// vertex lanes per child. Averaging the mask weights is not equivalent:
/// the fragment programs threshold *after* multiplying the sampled masks.
/// Compile small finite schedules at near-native tick resolution. No
/// reconstruction of the original run's random initial seed is implied.
pub fn density_children(effect:&Effect,placement:&Placement,spawn:&crysirror_vfx::SpawnSpec,seed:u32)->Option<std::sync::Arc<[crysirror_vfx::DensityChild]>> {
    if spawn.looping || spawn.bursts.is_empty() || effect.shader_sources.iter().any(Option::is_none)
        || std::env::var_os("ND_DIAG_SKIP_DENSITY_CHILDREN").is_some(){return None}
    let count:u64=spawn.bursts.iter().map(|b|u64::from(b.count)).sum();
    if count==0||count>64{return None}
    let [life,sx,sy]=["lifespan","scaleX","scaleY"].map(|name|effect.slot(name));let (life,sx,sy)=(life?,sx?,sy?);
    let mut profiles=Vec::with_capacity(count as usize);
    for b in &spawn.bursts{ for _ in 0..b.count {
        let born=effect.birth(crysirror_vfx::random_u32(seed,profiles.len() as u64,29) as u16);
        let lifespan=*born.attrs.get(life)?; if !lifespan.is_finite()||!(0.01..=4.).contains(&lifespan){return None}
        let n=((lifespan*60.).ceil() as usize).max(1);
        let mut samples=Vec::with_capacity(n+1);
        for k in 0..=n{
            let t=k as f32/n as f32;let age=t*lifespan;let mut p=born.clone();
            effect.run(&effect.update,&mut p,Clock{age,effect_time:b.time+age,dt:1./60.});
            let sample=|src:Option<ColorSource>,v5:bool|->Option<f32>{Some(match src?{
                ColorSource::Constant(v)=>v,ColorSource::Attribute(i)=>*p.attrs.get(i)?,
                ColorSource::Ramp(i)=>{let r=effect.ramps.get(i)?;if v5 {r.cull_vertex(t,&p.attrs)}
                    else {r.eval(r.input.map_or(t,|a|p.attrs[a].rem_euclid(1.)))}}
            })};
            let c=effect.color_sources.map(|s|sample(s,false));let q=effect.shader_sources.map(|s|sample(s,true));
            let s=[(c[0]?*placement.color[0]).max(0.),(c[1]?*placement.color[1]).max(0.),(c[2]?*placement.color[2]).max(0.),
                (c[3]?*placement.alpha).clamp(0.,1.),(p.attrs[sx]*placement.sprite_scale).abs(),(p.attrs[sy]*placement.sprite_scale).abs(),q[0]?,q[1]?,q[2]?,q[3]?];
            if !s.iter().all(|v|v.is_finite()){return None}
            samples.push(s);
        }
        profiles.push(crysirror_vfx::DensityChild{lifetime:lifespan,samples});
    }}
    Some(profiles.into())
}

/// Four per-birth Cull shader inputs for a bounded native schedule. These
/// vary even at the same normalized age. They must not replace geometry or
/// infer a retail runtime RNG seed from the deterministic game replay.
pub fn volume_material_children(effect:&Effect,spawn:&crysirror_vfx::SpawnSpec,seed:u32)->Option<std::sync::Arc<[crysirror_vfx::MaterialChild]>>{
    if spawn.looping || spawn.rate!=crysirror_vfx::ScalarValue::Constant(0.) || [0,2,3].iter().any(|&i|effect.shader_sources[i].is_none()){return None}
    let count:u64=spawn.bursts.iter().map(|s|u64::from(s.count)).sum();if !(1..=64).contains(&count){return None}
    let life=effect.slot("lifespan")?;let mut seq=Vec::with_capacity(count as usize);
    for b in &spawn.bursts {for _ in 0..b.count {
        let child=effect.birth(crysirror_vfx::random_u32(seed,seq.len() as u64,29) as u16);
        let duration=*child.attrs.get(life)?; if !duration.is_finite() || !(0.01..=16.).contains(&duration){return None}
        let n=(duration*60.).ceil() as usize;let mut samples=Vec::with_capacity(n+1);
        for j in 0..=n {
            let t=j as f32/n as f32;let age=t*duration;let mut p=child.clone();
            effect.run(&effect.update,&mut p,Clock{age,effect_time:b.time+age,dt:1./60.});
            let mut q=[0.;4];for (i,s) in effect.shader_sources.iter().enumerate(){
                q[i]=match *s {Some(ColorSource::Constant(x))=>x,Some(ColorSource::Attribute(x))=>*p.attrs.get(x)?,
                    Some(ColorSource::Ramp(x))=>effect.ramps.get(x)?.cull_vertex(t,&p.attrs),None=>0.};
            }
            if q.iter().any(|v|!v.is_finite()){return None}samples.push(q);
        }
        seq.push(crysirror_vfx::MaterialChild{duration,samples});
    }}
    Some(seq.into())
}
/// Recognise a shader that *keeps* the alpha it premultiplies with. Native
/// valley fog (FP +0x3b0/+0x3c0) differs from shafts/dust that output zero
/// alpha under the same nominal blend family. MAX(rgb,0) may follow.
fn stores_premultiplied_coverage(code:&[crate::rsx::Instruction])->bool{
    use crate::rsx::{MOV,MUL,Operand};
    let xyz=[true,true,true,false];
    let w=[false,false,false,true];
    let ops=if code.last().is_some_and(|v|v.op==9 && v.half && v.dst==0 && v.mask==xyz && v.constant==Some([0.;4])){&code[..code.len()-1]}else{code};
    let [..,rgb,alpha]=ops else{return false};
    rgb.op==MUL && rgb.half && rgb.dst==0 && rgb.mask==xyz &&
    alpha.op==MOV && alpha.half && alpha.dst==0 && alpha.mask==w &&
    matches!(alpha.sources[0].operand,Operand::Temp{..}) &&
    !rgb.sources[1].negate && !alpha.sources[0].negate &&
    rgb.sources[1].operand==alpha.sources[0].operand && rgb.sources[1].swizzle==[alpha.sources[0].swizzle[3];4]
}

/// Retail godrays-fog FP+0x470: SAT MUL H0.w, H0.w, H2.x;
/// +0x480: MUL H0.rgb, H0.rgb, H0.wwww; +0x490: MOV H0.w, 0;
/// +0x4b0: MAX H0.rgb, H0.rgb, 0. Blend ONE,ONE thus adds the
/// premultiplied radiance but does not add alpha to the particle RT.
fn masked_soft_additive_program(ops: &[crate::rsx::Instruction]) -> bool {
    use crate::rsx::{DIV, MUL, MOV, Operand};
    let [.., depth, rgb, clear, positive] = ops else { return false };
    let xyz = [true, true, true, false];
    let w = [false, false, false, true];
    let h0 = Operand::Temp { half: true, index: 0 };
    let h2 = Operand::Temp { half: true, index: 2 };
    let writes_h0 = |op: &crate::rsx::Instruction, mask| op.half && op.dst == 0 && op.mask == mask;
    ops.iter().any(|op| op.op == DIV && op.saturate)
        && depth.op == MUL && depth.saturate && writes_h0(depth, w)
        && depth.sources[0].operand == h0 && depth.sources[1].operand == h2 && depth.sources[1].swizzle == [0; 4]
        && rgb.op == MUL && writes_h0(rgb, xyz)
        && rgb.sources[0].operand == h0 && rgb.sources[1].operand == h0 && rgb.sources[1].swizzle == [3; 4]
        && clear.op == MOV && writes_h0(clear, w) && clear.constant == Some([0.; 4])
        && positive.op == 9 && writes_h0(positive, xyz) && positive.constant == Some([0.; 4])
}

/// The shared blend of native factors. The dust shader writes alpha 0, so
/// `ONE, ONE_MINUS_SRC_ALPHA` adds like `ONE, ONE` (its fade is the
/// vertex alpha, kept here).
pub fn blend(factors: (u16, u16)) -> crysirror_vfx::BlendMode {
    match factors {
        (0x302, 0x303) => crysirror_vfx::BlendMode::Alpha,
        (0x306, 0) | (0, 0x300) => crysirror_vfx::BlendMode::Multiply,
        _ => crysirror_vfx::BlendMode::Additive,
    }
}

/// A `PartSpawner`'s tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub position: Vec3,
    pub rotation: Quat,
    pub color: [f32; 3],
    pub alpha: f32,
    pub sprite_scale: f32,
    pub effect_scale: Vec3,
}

/// The quad plane of render orientations 5–7 in the spawner frame, as
/// the columns (quad X, quad Y, normal) of a rotation: 5 the plane of
/// spawner Y and Z (rows −Z, Y, X), 6 of X and Z (rows X, −Z, Y), 7 the
/// spawner frame (`sub_4710`).
fn plane(orientation: u8) -> Option<Mat4> {
    let m = |x: Vec3, y: Vec3, z: Vec3| Mat4::from_cols(x.extend(0.), y.extend(0.), z.extend(0.), glam::Vec4::W);
    match orientation {
        5 => Some(m(-Vec3::Z, Vec3::Y, Vec3::X)),
        6 => Some(m(Vec3::X, -Vec3::Z, Vec3::Y)),
        7 => Some(Mat4::IDENTITY),
        _ => None,
    }
}

/// Sampled particles per descriptor.
const SAMPLES: u16 = 64;
const LIFE_KEYS: usize = 16;
/// Longest shared-VFX lifetime; infinite native particles are re-born
/// after it.
const MAX_LIFE: f32 = 3600.;

/// The shared emitter for `effect` at `placement` and its world transform.
pub fn emitter(effect: &Effect, id: &str, placement: &Placement, texture: Option<(String, u32)>, blend: crysirror_vfx::BlendMode, soft_distance: f32, seed: u32) -> (crysirror_vfx::EmitterSpec, Mat4) {
    use crysirror_vfx::{Burst, ColorCurve, ColorKey, EmitterSpec, FacingMode, InitSpec, Interpolation, Module, RenderSpec, SpawnShape, SpawnSpec, Vec2Curve, Vec2Key};
    let seeds = (0..SAMPLES).map(|i| (i as u16).wrapping_mul(0x9e37).wrapping_add(0x7f4a));
    let born: Vec<Particle> = seeds.map(|s| effect.birth(s)).collect();
    let read = |p: &Particle, name: &str| effect.slot(name).and_then(|s| p.attrs.get(s)).copied().unwrap_or(0.);
    let lives: Vec<f32> = born.iter().map(|p| read(p, "lifespan")).collect();
    let infinite = lives.iter().any(|l| *l <= 0.);
    let lifetime = if infinite {
        [MAX_LIFE, MAX_LIFE]
    } else {
        let lo = lives.iter().copied().fold(f32::MAX, f32::min).clamp(0.01, MAX_LIFE);
        [lo, lives.iter().copied().fold(0., f32::max).clamp(lo, MAX_LIFE)]
    };
    let twist: Vec<f32> = born.iter().map(|p| read(p, "twist").to_radians()).filter(|v| v.is_finite()).collect();
    let rotation = if twist.is_empty() { [0., 0.] } else { [twist.iter().copied().fold(f32::MAX, f32::min), twist.iter().copied().fold(f32::MIN, f32::max)] };
    // Mean colour, alpha and quad size at normalised age `t`, × the
    // spawner's colour, alpha and sprite scale.
    let state_at = |t: f32| -> [f32; 6] {
        let mut sum = [0f32; 6];
        for (p, life) in born.iter().zip(&lives) {
            let mut q = p.clone();
            if !effect.update.is_empty() {
                let age = if *life > 0. { t * life } else { t * 10. };
                effect.run(&effect.update, &mut q, Clock { age, effect_time: age, dt: 1. / 30. });
            }
            for (k, name) in ["colorR", "colorG", "colorB", "alpha", "scaleX", "scaleY"].iter().enumerate() {
                sum[k] += match effect.color_sources.get(k).copied().flatten() {
                    Some(ColorSource::Constant(v)) => v,
                    Some(ColorSource::Attribute(slot)) => q.attrs.get(slot).copied().unwrap_or(0.),
                    Some(ColorSource::Ramp(index)) => {
                        let ramp = &effect.ramps[index];
                        let x = ramp.input.map_or(t, |slot| q.attrs.get(slot).copied().unwrap_or(0.).rem_euclid(1.));
                        ramp.eval(x)
                    }
                    None if k >= 4 => read(&q, name).abs(),
                    None => read(&q, name),
                };
            }
        }
        let n = born.len() as f32;
        let tint = [placement.color[0], placement.color[1], placement.color[2], placement.alpha, placement.sprite_scale, placement.sprite_scale];
        let v: [f32; 6] = std::array::from_fn(|k| sum[k] / n * tint[k]);
        let mut v = v.map(|v| if v.is_finite() { v.clamp(0., 1e5) } else { 0. });
        v[3] = v[3].min(1.);
        v
    };
    let keys: Vec<[f32; 6]> = (0..LIFE_KEYS).map(|k| state_at(k as f32 / (LIFE_KEYS - 1) as f32)).collect();
    let mut update = Vec::new();
    let first = if infinite {
        // Infinite particles: the update program's mean over 10 s.
        let n = keys.len() as f32;
        std::array::from_fn(|c| keys.iter().map(|k| k[c]).sum::<f32>() / n)
    } else {
        let time = |k: usize| k as f32 / (LIFE_KEYS - 1) as f32;
        let varies = |c: std::ops::Range<usize>| keys.iter().any(|k| c.clone().any(|i| (k[i] - keys[0][i]).abs() > 0.02 * keys[0][i].abs().max(1e-3)));
        if varies(0..4) {
            update.push(Module::ColorOverLife { curve: ColorCurve { keys: keys.iter().enumerate().map(|(k, v)| ColorKey { time: time(k), value: [v[0], v[1], v[2], v[3]] }).collect(), interpolation: Interpolation::Linear } });
        }
        if varies(4..6) {
            update.push(Module::SizeOverLife { curve: Vec2Curve { keys: keys.iter().enumerate().map(|(k, v)| Vec2Key { time: time(k), value: [v[4], v[5]] }).collect(), interpolation: Interpolation::Linear } });
        }
        keys[0]
    };
    let (color, size) = ([first[0], first[1], first[2], first[3]], [first[4], first[5]]);
    let scale = placement.effect_scale;
    // Shape fields may be curve or ramp references.
    let resolve = |v: Vec3| Vec3::new(effect.param(v.x, 0.), effect.param(v.y, 0.), effect.param(v.z, 0.)).clamp(Vec3::splat(-1e4), Vec3::splat(1e4));
    let (offset, mut shape) = match &effect.shape {
        Shape::Point { offset, .. } => (resolve(*offset), SpawnShape::Point),
        Shape::Volume { offset, size, .. } => (resolve(*offset), SpawnShape::Box { half_extent: (resolve(*size) * scale * 0.5).abs().to_array() }),
    };
    let rate_param = |t: f32| effect.param(effect.emission, t).max(0.);
    let gated = (effect.flags&FLAG_BURST!=0 && effect.flags&FLAG_REPEAT_EMISSION==0 && effect.emission>=2f32.powi(64))
        .then(||effect.curves.get((effect.emission/2f32.powi(64)-0.5) as usize)?.gated_births()).flatten();
    let (spawn, capacity) = if let Some(bursts)=gated {
        let capacity=bursts.iter().map(|v|v.count).sum::<u32>().clamp(1,16384);
        (SpawnSpec{rate:0f32.into(),bursts,duration:effect.emission_span().0,looping:false,delay:0.,burst_looping:false,auto_start:true},capacity)
    } else if effect.flags & FLAG_BURST != 0 {
        let count = (rate_param(0.) as u32).min(4096);
        (SpawnSpec { rate: 0f32.into(), bursts: vec![Burst { time: 0., count }], duration: lifetime[1], looping: infinite, delay: 0., burst_looping: infinite, auto_start: true }, count.max(1))
    } else if let Some(bursts)=effect.one_shot_steps(){
        let count=(bursts.len() as u32).max(1);
        (SpawnSpec{rate:0f32.into(),bursts,duration:effect.emission_span().0,looping:false,
            delay:0.,burst_looping:false,auto_start:true},count)
    } else {
        // Non-stepped/repeating curves use the mean until a continuous
        // shared schedule is available. One-shot steps are exact above.
        let (period, looping) = effect.emission_span();
        let rate = (0..64).map(|i| rate_param(period * i as f32 / 64.)).sum::<f32>() / 64.;
        let rate = rate.min(1000.);
        (SpawnSpec { rate: rate.into(), bursts: vec![], duration: period, looping, delay: 0., burst_looping: looping, auto_start: true }, ((rate * lifetime[1] * 1.25) as u32 + 4).clamp(1, 16384))
    };
    // Particle volume size/offset operands are evaluated at parent-emitter
    // time, independently of the child's own age. Preserve that variation
    // for finite schedules with known birth times; existing particles do not
    // follow later volume translations.
    if let Shape::Volume { offset:curve_offset,size,.. }=&effect.shape
        && !spawn.bursts.is_empty() && !spawn.looping && effect.flags&FLAG_BURST==0
        && effect.orientation<5 {
        let mut boxes=Vec::new();
        for b in &spawn.bursts {
            let at=|v:Vec3|Vec3::from_array(v.to_array().map(|x|effect.param(x,b.time))).clamp(Vec3::splat(-1e4),Vec3::splat(1e4));
            let key=crysirror_vfx::BirthBox{offset:((at(*curve_offset)-offset)*scale).to_array(),
                half_extent:(at(*size)*scale*0.5).abs().to_array()};
            boxes.extend(std::iter::repeat_n(key,b.count as usize));
        }
        if !boxes.is_empty() && (boxes.iter().any(|b|b.offset!=[0.;3]) || boxes.windows(2).any(|p|p[0]!=p[1])) {
            shape=SpawnShape::ScheduledBoxes{births:boxes};
        }
    }
    // Birth velocity: the shape's speed terms (the volume terms by their
    // dominant direction) and the force nodes as shared modules.
    let l = &effect.launch;
    let p0 = |v: f32| effect.param(v, 0.);
    let (speed_scale, speed_random) = (p0(l.speed), p0(l.speed_random).abs());
    let (direction, spread, base) = match &effect.shape {
        Shape::Point { .. } => (l.direction, p0(l.spread).clamp(0., 1.) * 180., speed_scale),
        Shape::Volume { .. } => {
            let (away, along, random) = (p0(l.away_from_center) + p0(l.away_from_axis), p0(l.along_axis), p0(l.random_direction));
            // Outward and random terms point anywhere; along-axis is +Y.
            if along.abs() >= away.abs() + random.abs() { (Vec3::Y * along.signum(), 0., speed_scale * along.abs()) } else { (Vec3::Y, 180., speed_scale * (away.abs() + random.abs())) }
        }
    };
    // Retail SPU dispatch table 0xeeb0[type=1] = 0xbb38. In that
    // callback, +0x58 scales the authored direction, +0x5c the normalized
    // volume-relative position, +0x60 that position with Y masked off,
    // and +0x64 the unit Y basis. These are separate FMA into one velocity,
    // not mutually exclusive, nor multiplied by descriptor +0x50.
    // Only enable the proven static-component, finite birth path; angular
    // and random-direction and time-varying velocity need independent translation.
    let raw=[l.speed,l.speed_random,l.away_from_center,l.away_from_axis,l.along_axis,l.around_axis,l.random_direction];
    let mut volume_motion=None;
    if let Shape::Volume{kind:kind @ (1|2),sweep,euler_radians:angles,..}=effect.shape
        && sweep.is_finite() && sweep.abs()<=std::f32::consts::TAU+1e-5
        && angles.is_finite() && angles.abs().max_element()<=std::f32::consts::TAU
        && angles.to_array().iter().filter(|v|**v!=0.).count()<=1
        && effect.orientation<5 && !spawn.looping && !spawn.bursts.is_empty()
        && matches!(shape,SpawnShape::ScheduledBoxes{..}) && raw.iter().all(|v|v.is_finite()&&v.abs()<10000.)
        && l.direction.is_finite() && l.direction.abs().max_element()<100. && l.speed_random==0. && l.random_direction==0.
        && std::env::var_os("ND_DIAG_SKIP_VOLUME_MOTION").is_none() {
        volume_motion=Some(crysirror_vfx::VolumeMotion{shape:if kind==1{crysirror_vfx::VolumeProfile::Ball}else{crysirror_vfx::VolumeProfile::Cylinder},
            sweep,rotation:Quat::from_euler(glam::EulerRot::XYZ,angles.x,angles.y,angles.z).to_array(),
            direction:l.direction.to_array(),directional:l.away_from_center,radial:l.away_from_axis,
            horizontal:l.along_axis,upward:l.around_axis,jitter:l.speed.abs()});
    }
    let speed = [(base - speed_random * 0.5).max(0.), base.max(0.) + speed_random * 0.5];
    let direction = direction.try_normalize().unwrap_or(Vec3::Y);
    for f in &effect.fields {
        match *f {
            Field::Drag(m) if p0(m) > 0. => update.insert(0, crysirror_vfx::Module::Drag { coefficient: p0(m).into() }),
            Field::Gravity { magnitude, direction } => {
                let a = direction.try_normalize().unwrap_or(-Vec3::Y) * p0(magnitude);
                update.insert(0, crysirror_vfx::Module::Acceleration { value: a.to_array().into() });
            }
            Field::Turbulence { magnitude, frequency } if p0(magnitude) != 0. => update.insert(0, crysirror_vfx::Module::CurlNoise { strength: p0(magnitude).abs().into(), frequency: p0(frequency).abs().max(0.01).into() }),
            Field::Radial { magnitude, position, max_distance } if p0(magnitude) != 0. => update.insert(0, crysirror_vfx::Module::Attractor { point: position.to_array().into(), strength: (-p0(magnitude)).into(), radius: (if max_distance > 0. { max_distance } else { 1000. }).into() }),
            _ => {}
        }
    }
    let facing = match effect.orientation {
        1 => FacingMode::Axis { axis: [0., 1., 0.] },
        2..=4 => FacingMode::Velocity,
        5..=7 => FacingMode::Local,
        _ => FacingMode::Camera,
    };
    let (texture, columns) = texture.map_or((None, 1), |(t, c)| (Some(t), c));
    // The retail 6B2B8 scheduler submits 2, 1, 0 on BOTH full and reduced
    // colour targets. Target selection changes the depth ABI, not group order.
    // The old flattened path is retained only for isolated before/after tests.
    let draw_stage=if std::env::var_os("ND_DIAG_INLINE_PARTICLE_ORDER").is_some() {
        crysirror_vfx::ParticleDrawStage::Auto
    } else {
        authored_particle_stage(effect.pass_bucket)
    };
    let spec = EmitterSpec {
        id: id.to_owned(),draw_stage,
        seed,
        capacity,
        spawn,
        initialize: InitSpec { shape, volume_motion, lifetime, speed, direction: direction.to_array().into(), spread_degrees: spread, color, size, rotation, ..Default::default() },
        update,
        render: RenderSpec::Sprite { texture, columns, rows: 1, frames: 1, fps: 0., soft_distance, triplanar_coverage: None, blend, facing },
        ..Default::default()
    };
    let frame = Mat4::from_rotation_translation(placement.rotation, placement.position) * Mat4::from_translation(offset * scale);
    (spec, frame * plane(effect.orientation).unwrap_or(Mat4::IDENTITY))
}

fn authored_particle_stage(bucket: u8) -> crysirror_vfx::ParticleDrawStage {
    use crysirror_vfx::ParticleDrawStage as Stage;
    match bucket {
        0 => Stage::Near, 1 => Stage::Middle, 2 => Stage::Far,
        3 => Stage::Distance, 4 => Stage::Foreground, 5 => Stage::Background,
        _ => Stage::Auto, // heat and special purpose passes are owned separately
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "runtime")]
    use anyhow::Context;

    #[test]
    fn authored_world_stage_survives_full_resolution() {
        use crysirror_vfx::ParticleDrawStage as Stage;
        assert_eq!((0..8).map(authored_particle_stage).collect::<Vec<_>>(),
            vec![Stage::Near,Stage::Middle,Stage::Far,Stage::Distance,Stage::Foreground,Stage::Background,Stage::Auto,Stage::Auto]);
        let keys=[5,2,1,0,4].map(|b| authored_particle_stage(b).sort_key(0.,None));
        assert!(keys.windows(2).all(|p|p[0]<p[1]));
    }

    #[test]
    fn ramp_and_curve() {
        let ramp = Ramp { input: None, interpolation: 1, segments: vec![[0., 1., 0., 0.15], [1., 1., 0.15, 0.845], [1., 0., 0.845, 1.]] };
        assert!((ramp.eval(0.075) - 0.5).abs() < 1e-6);
        assert_eq!(ramp.eval(0.5), 1.);
        assert_eq!(ramp.eval(2.), 0.);
        let curve = Curve(vec![[0., 1., 0., 0., 1., 2.], [1., 2., 0., 0., 0., 3.]]);
        assert_eq!(curve.eval(0.5), 2.5);
        assert_eq!(curve.eval(2.5), 2.5);
    }

    #[test]
    fn timed_rate_steps_carry_fraction_and_stop_before_parent_death() {
        let c=Curve(vec![[0.,0.25,0.,0.,0.,6.],[0.25,0.75,0.,0.,0.,0.],[0.75,1.,0.,0.,0.,4.]]);
        let b=c.finite_births().unwrap();
        assert_eq!(b.len(),2);
        assert!((b[0].time-1./6.).abs()<1e-6 && (b[1].time-0.875).abs()<1e-6);
        assert!(Curve(vec![[0.,0.25,0.,0.,1.,6.],[0.25,1.,0.,0.,0.,0.]]).finite_births().is_none());
    }

    #[test]
    fn launch_and_fields_become_shared_motion() {
        let e = Effect {
            name: "dust".into(),
            flags: 0,
            orientation: 0,
            pass_bucket: 0,sort_priority:0,
            material: 0,
            slots: HashMap::new(),
            color_sources: [None; 4], shader_sources: [None; 4], light_map:None,
            constants: vec![],
            curves: vec![],
            ramps: vec![],
            spawn: vec![],
            update: vec![],
            emission: 10.,
            shape: Shape::Point { offset: Vec3::ZERO, life: Life::Fixed(2.) },
            launch: Launch { speed: 2., speed_random: 1., direction: Vec3::Y, spread: 0.25, ..Default::default() },
            fields: vec![Field::Drag(3.), Field::Gravity { magnitude: 0.5, direction: Vec3::new(0., -1., 0.) }, Field::Other(1)],
        };
        let placement = Placement { position: Vec3::ZERO, rotation: Quat::IDENTITY, color: [1.; 3], alpha: 1., sprite_scale: 1., effect_scale: Vec3::ONE };
        let (spec, _) = emitter(&e, "dust", &placement, None, crysirror_vfx::BlendMode::Additive, 0., 1);
        assert_eq!(spec.initialize.speed, [1.5, 2.5]);
        assert_eq!(spec.initialize.spread_degrees, 45.);
        assert!(spec.update.iter().any(|m| matches!(m, crysirror_vfx::Module::Drag { .. })));
        assert!(spec.update.iter().any(|m| matches!(m, crysirror_vfx::Module::Acceleration { value } if *value == [0., -0.5, 0.].into())));
        crysirror_vfx::SystemSpec { emitters: vec![spec], ..Default::default() }.compile().unwrap();
    }

    #[test]
    fn program_random_repeats_per_particle() {
        // r0 = 1, r1 = 3, r2 = rand(r0, r1), attr[0] = r2.
        let e = Effect {
            name: String::new(),
            flags: 0,
            orientation: 0,
            pass_bucket: 0,sort_priority:0,
            material: 0,
            slots: HashMap::from([(sid("scaleX"), 0)]),
            color_sources: [None; 4], shader_sources: [None; 4], light_map:None,
            constants: vec![1., 3.],
            curves: vec![],
            ramps: vec![],
            spawn: vec![[9, 0, 0, 0], [9, 1, 1, 0], [15, 2, 0, 0x10], [2, 0, 2, 0]],
            update: vec![],
            emission: 0.,
            shape: Shape::Point { offset: Vec3::ZERO, life: Life::Infinite },
            launch: Launch::default(),
            fields: vec![],
        };
        let a = e.birth(1234);
        let b = e.birth(1234);
        assert_eq!(a.attrs, b.attrs);
        assert!((1.0..3.0).contains(&a.attrs[0]));
    }

    #[cfg(feature = "runtime")]
    fn installed_particle_archive(name: &str) -> Result<crysirror_resource::ArchiveMount> {
        use crysirror_core::{path::{Mount, VfsPath}, state::ClientId};
        use crysirror_resource::{ArchiveMount, DecodeContext, FormatRegistry};
        let root = std::env::var_os("UNCHARTED2_ROOT").context("UNCHARTED2_ROOT")?;
        let assets = std::path::Path::new(&root).join(crate::adapter::MAIN);
        let temp = std::env::temp_dir().join(format!("crysirror-particle-test-{}-{name}", std::process::id()));
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&assets, &temp)?;
        let client = ClientId(1);
        vfs.register(client, "naughty-dog", "particle-test")?;
        let storage = vfs.storage(client)?;
        let reader = storage.open_asset(&VfsPath::new(Mount::Asset, name)?)?;
        let mut registry = FormatRegistry::default();
        crysirror_formats_arc::register(&mut registry)?;
        let mut context = DecodeContext::new(client);
        context.limits.max_entry_size = 256 << 20;
        let (_, archive) = registry.open(reader, Some("sony/psarc"), &context)?;
        ArchiveMount::new(archive, context)
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_particle_colour_bindings_parse_across_disc() -> Result<()> {
        use crate::game::ModuleSource;
        let archive = installed_particle_archive("dc1.psarc")?;
        let mut modules = 0;
        let mut effects = 0;
        for name in archive.names().into_iter().filter(|n| ["part-", "fma-part-", "particle-u2-"].iter().any(|s| n.starts_with(s))) {
            let library = Library::parse(&name, &archive.read(&name)?).with_context(|| name.clone())?;
            modules += 1;
            effects += library.effects.len();
        }
        assert_eq!(modules, 61);
        assert_eq!(effects, 5852);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_title_material_blends() -> Result<()> {
        use crate::{mesh::Loaded, package::Directory};
        use crysirror_core::{service::MemoryAssetReader, vfs::VfsProvider};
        let package = installed_particle_archive("pak22.psarc")?.open("particle.pak")?;
        let reader = MemoryAssetReader(crysirror_resource::read_all(package.as_ref(), 256 << 20)?.into());
        let directory = Directory::read(&reader)?;
        let item = directory.items.iter().find(|item| item.kind == "MATERIAL_TABLE_1").context("particle material table")?;
        let package = Loaded::read(&reader, 1 << 30)?;
        let table = materials(&package, item.payload_offset as usize)?;
        let shafts = &table[&sid("general/particles/godrays-fog/default")];
        assert_eq!(shafts.blend, (1, 1));
        assert!(shafts.masked_additive_rgb);
        assert_eq!(shafts.depth_blend, Some(0.5));
        assert_eq!(shafts.fog_scroll, Some([0., 0.075, 0., 0.35]));
        assert_eq!(table[&sid("general/particles/explosion-02-fog/default")].distorted,Some(([1,2,0],[1.5,1.5,-0.35,-0.35],[0.2,3.])));
        let dust = &table[&sid("general/particles/dust-in-light/default")];
        assert_eq!(dust.blend, (1, 0x303));
        assert!(!dust.masked_additive_rgb);assert!(!dust.premultiplied_coverage);
        let fog=&table[&sid("general/particles/fog-looping-fog/default")];
        assert_eq!(fog.blend,(1,0x303));assert!(fog.premultiplied_coverage);
        assert!(!shafts.premultiplied_coverage);
        Ok(())
    }

    #[cfg(feature = "runtime")]
    #[test]
    #[ignore = "requires local BCAS20097 01.00 via UNCHARTED2_ROOT"]
    fn installed_menu_dust_fades_through_its_colour_map() -> Result<()> {
        let bytes = crate::game::ModuleSource::read(&installed_particle_archive("dc1.psarc")?, "part-menu")?;
        let library = Library::parse("part-menu", &bytes)?;
        let dust = &library.effects[&sid("menu-light-dust/paper-emitter1")];
        assert_eq!(dust.pass_bucket, 4);
        assert_eq!(library.effects.values().filter(|e| e.pass_bucket == 3).count(), 6);
        assert_eq!(dust.slot("alpha"), None);
        assert_eq!(dust.color_sources[3], Some(ColorSource::Ramp(3)));
        let placement = Placement { position: Vec3::ZERO, rotation: Quat::IDENTITY, color: [1.; 3], alpha: 0.6, sprite_scale: 1., effect_scale: Vec3::ONE };
        let (spec, _) = emitter(dust, &dust.name, &placement, None, crysirror_vfx::BlendMode::Additive, 0., 1);
        let curve = spec.update.iter().find_map(|module| match module {
            crysirror_vfx::Module::ColorOverLife { curve } => Some(curve),
            _ => None,
        }).expect("dust colour curve");
        assert_eq!(curve.sample(0.)[3], 0.);
        assert!((curve.sample(0.5)[3] - 0.6).abs() < 1e-5);
        assert_eq!(curve.sample(1.)[3], 0.);
        Ok(())
    }
}


/// Translate the continuous box emitters in v14 front-end packages.
/// Like the earlier volume callback, +58 scales the local direction
/// independently of the +50 speed term. The placement supplies the rotation.
pub(crate) fn apply_volume_wind(effect: &Effect, spec: &mut crysirror_vfx::EmitterSpec) {
    if !matches!(effect.shape, Shape::Volume { kind: 0, .. }) { return; }
    let l = &effect.launch;
    let mut velocity = l.direction * effect.param(l.away_from_center, 0.);
    // The parent frame is reflected by the adapter.
    velocity.x *= -1.;
    if let Some(axis) = velocity.try_normalize() {
        spec.initialize.direction = axis.to_array().into();
        spec.initialize.speed = [velocity.length(); 2];
        spec.initialize.spread_degrees = 0.;
    }
    // A mean rate loses the quiet intervals between gusts. Integrate
    // the looping envelope at 60 Hz into the shared birth schedule.
    let (period, looping) = effect.emission_span();
    if !looping || effect.emission < 2f32.powi(64) || !(0.0..=60.).contains(&period) || period == 0. { return; }
    let steps = (period * 60.).ceil() as usize;
    let dt = period / steps as f32;
    let mut remainder = 0.;
    let mut bursts = Vec::new();
    for i in 0..steps {
        let time = i as f32 * dt;
        remainder += effect.param(effect.emission, time + dt * 0.5).clamp(0., 1000.) * dt;
        let count = remainder.floor() as u32;
        if count != 0 {
            bursts.push(crysirror_vfx::Burst { time, count });
            remainder -= count as f32;
        }
    }
    if !bursts.is_empty() {
        spec.spawn.rate = 0f32.into();
        spec.spawn.bursts = bursts;
        spec.spawn.burst_looping = true;
    }
}

pub(crate) fn swirl_pass(name: &str) -> bool {
    name.ends_with("/dust-swirl-no-ztest/default") || name.ends_with("/dust-swirl-ss/default")
}

/// The long dimension of directed dust follows the emitter's wind.
/// The screen-space material reconstructs a surface from the depth buffer.
/// Approximate that footprint on the placement's tangent plane. A vertical
/// camera billboard incorrectly projects the dust onto the sky.
pub(crate) fn orient_wind(name: &str, spec: &mut crysirror_vfx::EmitterSpec, frame: &mut Mat4) {
    use crysirror_vfx::{FacingMode, RenderSpec, SpawnShape};
    let RenderSpec::Sprite { facing, .. } = &mut spec.render else { return };
    if !swirl_pass(name) { return; }
    if name.ends_with("/dust-swirl-ss/default") {
        if let SpawnShape::Box { half_extent } = &mut spec.initialize.shape {
            half_extent.swap(1, 2);
        }
        // The +Z launch direction is +Y in this XZ sprite basis.
        spec.initialize.direction = Vec3::Y.to_array().into();
        *frame *= Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
        *facing = FacingMode::Local;
    } else if spec.initialize.speed[1] > 0. {
        *facing = FacingMode::Velocity;
    }
}
