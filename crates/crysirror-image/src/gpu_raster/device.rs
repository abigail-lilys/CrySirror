// SPDX-License-Identifier: MPL-2.0
//! The CPU reference [`ProgramDevice`]: surfaces live in memory and draws of
//! the kzgpu built-in Canvas programs (`default`, `fill`, the transitions and
//! the clip programs) run through [`super::draw`] and [`super::programs`].
//! Hosts that install no GPU program device keep this one; any other
//! program fails visibly because only a GPU runs arbitrary GLSL.
use super::{Bound, Target, draw, programs::{Program, shade}};
use crate::ImageSurface;
use crysirror_core::service::{
    AttributeValues, DeviceOp, EditTarget, ProgramDevice, ProgramDraw, ProgramSource, SamplerDesc, Stencil,
    SurfaceId, SurfaceLevel,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// `builtin.json` entries: program name, vertex source, fragment source.
pub type Builtins = &'static [(&'static str, &'static str, &'static str)];

struct Surf {
    levels: Vec<ImageSurface>,
    stencil: Option<Vec<u8>>,
}
impl Surf {
    fn size(&self) -> [u32; 2] {
        [self.levels[0].width, self.levels[0].height]
    }
}
#[derive(Default)]
struct World {
    surf: HashMap<SurfaceId, Surf>,
    /// Built-in name of each program source seen, or `None`.
    known: HashMap<Arc<ProgramSource>, Option<&'static str>>,
}
pub struct CpuProgramDevice {
    builtins: Vec<(&'static str, String, String)>,
    world: Mutex<World>,
}

fn core(e: impl std::fmt::Display) -> crysirror_core::Error {
    crysirror_core::Error::Io(e.to_string())
}
/// Comments and whitespace removed, for matching the built-in sources.
pub fn normalize(src: &str) -> String {
    let mut out = String::new();
    let mut rest = src;
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.find('\n').map_or("", |i| &r[i..]);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.find("*/").map_or("", |i| &r[i + 2..]);
        } else {
            let c = rest.chars().next().unwrap();
            if !c.is_whitespace() {
                out.push(c);
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}
fn copy_rect(src: &ImageSurface, from: [u32; 2], dst: &mut ImageSurface, to: [u32; 2], size: [u32; 2]) {
    let w = size[0].min(src.width.saturating_sub(from[0])).min(dst.width.saturating_sub(to[0])) as usize;
    let h = size[1].min(src.height.saturating_sub(from[1])).min(dst.height.saturating_sub(to[1]));
    for y in 0..h {
        let s = ((from[1] + y) * src.width + from[0]) as usize * 4;
        let d = ((to[1] + y) * dst.width + to[0]) as usize * 4;
        dst.rgba[d..d + w * 4].copy_from_slice(&src.rgba[s..s + w * 4]);
    }
}
fn float(words: &[u32], i: usize) -> f32 {
    words.get(i).map_or(0., |w| f32::from_bits(*w))
}
fn floats<const N: usize>(words: &[u32]) -> [f32; N] {
    std::array::from_fn(|i| float(words, i))
}

impl CpuProgramDevice {
    pub fn new(builtins: Builtins) -> Self {
        Self {
            builtins: builtins.iter().map(|(n, v, f)| (*n, normalize(v), normalize(f))).collect(),
            world: Mutex::default(),
        }
    }
    /// The built-in program a source pair is, by name.
    pub fn builtin(&self, source: &ProgramSource) -> Option<&'static str> {
        let (v, f) = (normalize(&source.vertex), normalize(&source.fragment));
        self.builtins.iter().find(|(_, a, b)| *a == v && *b == f).map(|e| e.0)
    }
}

fn get(w: &World, id: SurfaceId) -> anyhow::Result<&Surf> {
    w.surf.get(&id).ok_or_else(|| anyhow::anyhow!("GPU surface {id} is not resident"))
}
fn get_mut(w: &mut World, id: SurfaceId) -> anyhow::Result<&mut Surf> {
    w.surf.get_mut(&id).ok_or_else(|| anyhow::anyhow!("GPU surface {id} is not resident"))
}

/// The built-in fragment program of `name` with the draw's uniforms.
fn program(name: &str, d: &ProgramDraw) -> anyhow::Result<Program> {
    let s = |n: &str| float(d.uniform(n), 0);
    Ok(match name {
        "default" => Program::Default { opacity: s("a_opacity") },
        "fill" => Program::Fill,
        "transition_crossfade" => Program::Crossfade { phase: s("a_phase"), opacity: s("a_opacity") },
        "transition_universal" => Program::Universal { phase: s("a_phase"), vague: s("a_vague"), opacity: s("a_opacity") },
        "clip_stencil" => Program::ClipStencil { threshold: s("a_threshold") },
        "clip_mask" => Program::ClipMask {
            res: floats(d.uniform("a_res")),
            mask_rect: floats(d.uniform("a_maskRect")),
            mask_uv: floats(d.uniform("a_maskUV")),
            use_mask: d.uniform("a_useMask").first().is_some_and(|w| *w != 0),
            opacity: s("a_opacity"),
        },
        other => anyhow::bail!("the built-in program {other} is not a Canvas program"),
    })
}
/// `default.vert` / `fill.vert`: ortho(a_size) * a_modelMat4 * (a_pos, 0, 1).
fn transform(m: &[f32; 16], size: [f32; 2], xy: [f32; 4]) -> [f32; 4] {
    let v: [f32; 4] = std::array::from_fn(|r| m[r] * xy[0] + m[4 + r] * xy[1] + m[12 + r]);
    [2. / size[0] * v[0] - v[3], -2. / size[1] * v[1] + v[3], -v[2], v[3]]
}
fn float_attr<'a>(d: &'a ProgramDraw, name: &str) -> anyhow::Result<&'a [[f32; 4]]> {
    match d.attribute(name) {
        Some(AttributeValues::Float(v)) => Ok(v),
        _ => anyhow::bail!("{name} not found in shader"),
    }
}

fn run_draw(world: &mut World, name: &'static str, d: ProgramDraw, check: &dyn Fn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    let prog = program(name, &d)?;
    let m: [f32; 16] = floats(d.uniform("a_modelMat4"));
    let size: [f32; 2] = floats(d.uniform("a_size"));
    let pos = float_attr(&d, "a_pos")?;
    let positions: Vec<[f32; 4]> = pos.iter().map(|p| transform(&m, size, *p)).collect();
    let varyings: Vec<[f32; 4]> = if name == "fill" {
        float_attr(&d, "a_color")?.to_vec()
    } else {
        float_attr(&d, "a_texCoord")?.iter().map(|t| [t[0], t[1], 0., 1.]).collect()
    };
    if varyings.len() != positions.len() {
        anyhow::bail!("attribute lengths differ");
    }
    // Program slots: s_tex0, s_tex1, s_tex2.
    let mut slots: [Option<(SurfaceId, SamplerDesc)>; 3] = [None; 3];
    for (n, t) in &d.textures {
        if let Some(i) = ["s_tex0", "s_tex1", "s_tex2"].iter().position(|x| x == n) {
            slots[i] = *t;
        }
    }
    // Sampled surfaces are snapshotted when they are also the target.
    let owned: Vec<Option<Vec<ImageSurface>>> = slots
        .iter()
        .map(|t| match t {
            Some((id, _)) if *id == d.target => get(world, *id).map(|s| Some(s.levels.clone())),
            _ => Ok(None),
        })
        .collect::<anyhow::Result<_>>()?;
    let mut target = world.surf.remove(&d.target).ok_or_else(|| anyhow::anyhow!("GPU target {} is not resident", d.target))?;
    let result = (|| {
        let bound: Vec<Option<Bound>> = slots
            .iter()
            .zip(&owned)
            .map(|(t, own)| match (t, own) {
                (Some((_, sampler)), Some(levels)) => Ok(Some(Bound { levels, sampler: *sampler })),
                (Some((id, sampler)), None) => Ok(Some(Bound { levels: &get(world, *id)?.levels, sampler: *sampler })),
                (None, _) => Ok(None),
            })
            .collect::<anyhow::Result<_>>()?;
        let [w, h] = target.size();
        if d.state.stencil != Stencil::Off && target.stencil.is_none() {
            target.stencil = Some(vec![0; w as usize * h as usize]);
        }
        let surf = &mut target;
        let mut t = Target { width: w, height: h, rgba: &mut surf.levels[0].rgba, stencil: surf.stencil.as_deref_mut() };
        draw(
            &mut t,
            &d.state,
            d.primitive,
            &positions,
            &varyings,
            Some(&d.indices),
            &|v, dx, dy| shade(&prog, &bound, v, dx, dy),
            check,
        )
    })();
    world.surf.insert(d.target, target);
    result
}

impl CpuProgramDevice {
    fn run_ops(&self, ops: Vec<DeviceOp>, check: &dyn Fn() -> anyhow::Result<()>) -> anyhow::Result<Vec<Vec<u8>>> {
        let mut world = self.world.lock().map_err(|_| anyhow::anyhow!("GPU world poisoned"))?;
        let world = &mut *world;
        let mut reads = Vec::new();
        for op in ops {
            check()?;
            match op {
                DeviceOp::Create { id, levels } => {
                    anyhow::ensure!(!levels.is_empty(), "GPU surface without levels");
                    let levels: Vec<ImageSurface> =
                        levels.into_iter().map(|SurfaceLevel { width, height, rgba }| ImageSurface { width, height, rgba }).collect();
                    for l in &levels {
                        l.validate()?;
                    }
                    world.surf.insert(id, Surf { levels, stencil: None });
                }
                DeviceOp::Upload { id, at, size, rgba } => {
                    let s = get_mut(world, id)?;
                    anyhow::ensure!(rgba.len() == size[0] as usize * size[1] as usize * 4, "GPU upload size");
                    let src = ImageSurface { width: size[0], height: size[1], rgba };
                    copy_rect(&src, [0, 0], &mut s.levels[0], at, size);
                }
                DeviceOp::Copy { src, from, dst, to, size } => {
                    let level = get(world, src)?.levels[0].clone();
                    copy_rect(&level, from, &mut get_mut(world, dst)?.levels[0], to, size);
                }
                DeviceOp::Free(id) => {
                    world.surf.remove(&id);
                }
                DeviceOp::Clear { target, color } => {
                    let px = color.map(|c| (c.clamp(0., 1.) * 255. + 0.5) as u8);
                    for p in get_mut(world, target)?.levels[0].rgba.chunks_exact_mut(4) {
                        p.copy_from_slice(&px);
                    }
                }
                DeviceOp::ClearStencil(id) => {
                    let s = get_mut(world, id)?;
                    let [w, h] = s.size();
                    s.stencil = Some(vec![0; w as usize * h as usize]);
                }
                DeviceOp::Draw(d) => {
                    let name = match world.known.get(&d.program) {
                        Some(n) => *n,
                        None => {
                            let n = self.builtin(&d.program);
                            if world.known.len() < 256 {
                                world.known.insert(d.program.clone(), n);
                            }
                            n
                        }
                    };
                    let name = name.ok_or_else(|| {
                        anyhow::anyhow!("unsupported: a script GLSL ShaderProgram (requires a GPU program device)")
                    })?;
                    run_draw(world, name, *d, check)?;
                }
                DeviceOp::Edit { target, edit } => {
                    let s = get_mut(world, target)?;
                    let [w, h] = s.size();
                    let plane = s.stencil.get_or_insert_with(|| vec![0; w as usize * h as usize]);
                    let mut t = EditTarget { width: w, height: h, rgba: &mut s.levels[0].rgba, stencil: plane };
                    edit(&mut t, &|| check().map_err(core)).map_err(|e| anyhow::anyhow!("{e}"))?;
                }
                DeviceOp::Read { target, rect } => {
                    let s = get(world, target)?;
                    let [x, y, w, h] = rect;
                    let [tw, th] = s.size();
                    anyhow::ensure!(x + w <= tw && y + h <= th, "capture area outside the target");
                    let mut px = Vec::with_capacity(w as usize * h as usize * 4);
                    for row in y..y + h {
                        let o = ((row * tw + x) * 4) as usize;
                        px.extend_from_slice(&s.levels[0].rgba[o..o + w as usize * 4]);
                    }
                    reads.push(px);
                }
            }
        }
        Ok(reads)
    }
}
impl ProgramDevice for CpuProgramDevice {
    fn backend(&self) -> &'static str {
        "cpu"
    }
    fn run(&self, ops: Vec<DeviceOp>, check: &dyn Fn() -> crysirror_core::Result<()>) -> crysirror_core::Result<Vec<Vec<u8>>> {
        self.run_ops(ops, &|| check().map_err(|e| anyhow::anyhow!("{e}"))).map_err(|e| core(format!("{e:#}")))
    }
}
