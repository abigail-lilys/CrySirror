// SPDX-License-Identifier: MPL-2.0
//! SM4/SM5 → WGSL. Registers are typeless 32-bit lanes (`vec4<u32>`); each
//! operation bitcasts its operands to the type it computes in, so integer
//! and floating values share registers exactly as on D3D hardware.
//!
//! Resources of one stage live in one bind group: constant buffer `b#` at
//! binding #, texture/buffer `t#` at 32 + #, sampler `s#` at 192 + #.
//! Inputs and outputs are linked by semantic (see [`Linkage`]).
use crate::container::{ComponentType, SigElement};
use crate::decode::{Components, Index, Instruction, Operand, Program, RegType, Stage};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub const TEXTURE_BINDING_BASE: u32 = 32;
pub const SAMPLER_BINDING_BASE: u32 = 192;

/// Resource dimension of a `dcl_resource`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureDim {
    Buffer,
    D1,
    D2,
    D2Ms,
    D3,
    Cube,
    D1Array,
    D2Array,
    D2MsArray,
    CubeArray,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleType {
    Float,
    Sint,
    Uint,
    Depth,
}

/// A resource the translated stage binds.
#[derive(Clone, Debug, PartialEq)]
pub enum Binding {
    /// Constant buffer `b{slot}` of `size` 16-byte registers.
    Uniform { slot: u32, binding: u32, size: u32 },
    Texture { slot: u32, binding: u32, dim: TextureDim, sample: SampleType },
    /// Structured (or raw) read-only buffer, element stride in bytes.
    Storage { slot: u32, binding: u32, stride: u32 },
    Sampler { slot: u32, binding: u32, comparison: bool },
}

/// Semantic → location tables of a stage's varying interface.
#[derive(Clone, Debug, Default)]
pub struct Linkage {
    /// Locations of the stage inputs by semantic key; missing keys take
    /// the next free location in signature order.
    pub inputs: BTreeMap<(String, u32), u32>,
    pub outputs: BTreeMap<(String, u32), u32>,
    /// The program writes reversed depth (Direct3D `UNITY_REVERSED_Z`
    /// style, near = 1); convert its clip-space position to standard depth
    /// (near = 0) on output: `z' = w - z`.
    pub reversed_depth: bool,
}

impl Linkage {
    /// Locations shared by a vertex stage's outputs and a pixel stage's
    /// inputs: one location per distinct non-system semantic, in vertex
    /// output order, then pixel-only semantics.
    pub fn varyings(vs_outputs: &[SigElement], ps_inputs: &[SigElement]) -> BTreeMap<(String, u32), u32> {
        let mut map = BTreeMap::new();
        for (e, stage, input) in vs_outputs.iter().map(|e| (e, Stage::Vertex, false)).chain(ps_inputs.iter().map(|e| (e, Stage::Pixel, true))) {
            if !is_builtin(stage, input, &e.semantic) {
                let next = map.len() as u32;
                map.entry(e.key()).or_insert(next);
            }
        }
        map
    }

    /// Pixel-stage inputs the vertex stage does not write (an unlinkable
    /// pair): `(semantic, index)` keys.
    pub fn unlinked(vs_outputs: &[SigElement], ps_inputs: &[SigElement]) -> Vec<(String, u32)> {
        ps_inputs
            .iter()
            .filter(|e| !is_builtin(Stage::Pixel, true, &e.semantic) && !vs_outputs.iter().any(|o| o.key() == e.key()))
            .map(SigElement::key)
            .collect()
    }
}

/// Whether an interface element maps to a WGSL builtin; other system
/// values (SV_InstanceID passed between stages, ...) are flat varyings.
fn is_builtin(stage: Stage, input: bool, semantic: &str) -> bool {
    match (stage, input, semantic.to_ascii_uppercase().as_str()) {
        (Stage::Vertex, true, "SV_VERTEXID" | "SV_INSTANCEID") => true,
        (Stage::Vertex, false, "SV_POSITION") => true,
        (Stage::Pixel, true, "SV_POSITION" | "SV_ISFRONTFACE" | "SV_SAMPLEINDEX" | "SV_COVERAGE") => true,
        (Stage::Pixel, false, s) => s == "SV_TARGET" || s.starts_with("SV_DEPTH") || s == "SV_COVERAGE",
        _ => false,
    }
}

/// One stage input or output element with its WGSL location.
#[derive(Clone, Debug)]
pub struct Interface {
    pub element: SigElement,
    pub location: Option<u32>,
}

pub struct Translation {
    pub wgsl: String,
    pub stage: Stage,
    pub entry: &'static str,
    pub bindings: Vec<Binding>,
    pub inputs: Vec<Interface>,
    pub outputs: Vec<Interface>,
}

struct Decls {
    temps: u32,
    indexable: Vec<(u32, u32)>,
    cbuffers: BTreeMap<u32, u32>,
    samplers: BTreeMap<u32, bool>,
    textures: BTreeMap<u32, (TextureDim, SampleType)>,
    structured: BTreeMap<u32, u32>,
    icb: Vec<u32>,
    /// Pixel input interpolation by register.
    interpolation: BTreeMap<u32, u32>,
    output_depth: bool,
}

fn dim_of(code: u32) -> Result<TextureDim> {
    Ok(match code {
        1 => TextureDim::Buffer,
        2 => TextureDim::D1,
        3 => TextureDim::D2,
        4 => TextureDim::D2Ms,
        5 => TextureDim::D3,
        6 => TextureDim::Cube,
        7 => TextureDim::D1Array,
        8 => TextureDim::D2Array,
        9 => TextureDim::D2MsArray,
        10 => TextureDim::CubeArray,
        other => bail!("DXBC resource dimension {other}"),
    })
}

fn decls(p: &Program, visibility: Option<u32>) -> Result<Decls> {
    let mut d = Decls {
        temps: 0,
        indexable: Vec::new(),
        cbuffers: BTreeMap::new(),
        samplers: BTreeMap::new(),
        textures: BTreeMap::new(),
        structured: BTreeMap::new(),
        icb: Vec::new(),
        interpolation: BTreeMap::new(),
        output_depth: false,
    };
    let mut compared = BTreeSet::new();
    for i in &p.instructions {
        match i.opcode {
            104 => d.temps = *i.extra.first().context("dcl_temps count")?,
            105 => d.indexable.push((i.extra[0], i.extra[1])),
            89 => {
                let op = i.operands.first().context("dcl_constantbuffer operand")?;
                let slot = op.indices.first().context("constant buffer slot")?.imm;
                let size = op.indices.get(1).map_or(4096, |x| x.imm).clamp(1, 4096);
                d.cbuffers.insert(slot, size);
            }
            90 => {
                let op = i.operands.first().context("dcl_sampler operand")?;
                d.samplers.insert(op.reg(), i.controls & 0xf == 1);
            }
            88 => {
                let op = i.operands.first().context("dcl_resource operand")?;
                let ret = i.extra.first().copied().unwrap_or(0x5555) & 0xf;
                let sample = match ret {
                    3 => SampleType::Sint,
                    4 => SampleType::Uint,
                    _ => SampleType::Float,
                };
                d.textures.insert(op.reg(), (dim_of(i.controls & 0x1f)?, sample));
            }
            162 => {
                let op = i.operands.first().context("dcl_resource_structured operand")?;
                d.structured.insert(op.reg(), *i.extra.first().context("structured stride")?);
            }
            161 => {
                let op = i.operands.first().context("dcl_resource_raw operand")?;
                d.structured.insert(op.reg(), 4);
            }
            53 if i.controls & 0x1f_ffff == 3 => d.icb = i.extra.clone(),
            98 | 99 | 100 => {
                let op = i.operands.first().context("dcl_input_ps operand")?;
                d.interpolation.insert(op.reg(), i.controls & 0xf);
            }
            101 | 102 | 103 => {
                if let Some(op) = i.operands.first()
                    && matches!(op.ty, RegType::OutputDepth | RegType::OutputDepthGreaterEqual | RegType::OutputDepthLessEqual)
                {
                    d.output_depth = true;
                }
            }
            70 | 71 | 126 | 128 => {
                if let Some(t) = i.operands.get(2) {
                    compared.insert(t.reg());
                }
            }
            _ => {}
        }
    }
    for slot in compared.into_iter().filter(|s| Some(*s) != visibility) {
        if let Some(t) = d.textures.get_mut(&slot) {
            t.1 = SampleType::Depth;
        }
    }
    Ok(d)
}

const LANES: [char; 4] = ['x', 'y', 'z', 'w'];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ty {
    F,
    I,
    U,
}

impl Ty {
    fn vec(self) -> &'static str {
        match self {
            Ty::F => "vec4<f32>",
            Ty::I => "vec4<i32>",
            Ty::U => "vec4<u32>",
        }
    }
}

struct Emitter<'a> {
    p: &'a Program,
    d: Decls,
    out: String,
    depth: usize,
    tmp: u32,
    switches: Vec<Switch>,
    /// Registers in the array a relatively indexed input reads.
    input_count: u32,
    indexed_inputs: bool,
    options: Options,
}

#[derive(Default)]
struct Switch {
    /// Labels whose block has not started.
    labels: Vec<String>,
    open: bool,
    default: bool,
}

fn swz(s: [u8; 4]) -> String {
    s.iter().map(|&c| LANES[c as usize & 3]).collect()
}

impl Emitter<'_> {
    fn line(&mut self, s: &str) {
        for _ in 0..self.depth + 1 {
            self.out.push_str("    ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("tmp{}", self.tmp)
    }

    fn index(&mut self, i: &Index) -> Result<String> {
        Ok(match &i.rel {
            None => format!("{}u", i.imm),
            Some(rel) => {
                let r = self.scalar(rel, Ty::U)?;
                if i.imm == 0 { r } else { format!("({}u + {r})", i.imm) }
            }
        })
    }

    /// The raw `vec4<u32>` storage an operand names.
    fn base(&mut self, op: &Operand) -> Result<String> {
        Ok(match op.ty {
            RegType::Temp => format!("r{}", op.reg()),
            RegType::Input => {
                ensure!(op.indices.len() == 1, "multi-dimensional DXBC input");
                match &op.indices[0].rel {
                    None => format!("v{}", op.reg()),
                    Some(rel) => {
                        let at = self.scalar(rel, Ty::U)?;
                        self.indexed_inputs = true;
                        format!("inputs[min({}u + {at}, {}u)]", op.reg(), self.input_count.max(1) - 1)
                    }
                }
            }
            RegType::Output => format!("o{}", op.reg()),
            RegType::IndexableTemp => {
                let arr = op.indices.first().context("x# register")?.imm;
                let idx = self.index(op.indices.get(1).context("x# index")?)?;
                format!("x{arr}[{idx}]")
            }
            RegType::Immediate32 => match op.imm.as_slice() {
                [a] => format!("vec4<u32>({a}u)"),
                [a, b, c, d] => format!("vec4<u32>({a}u, {b}u, {c}u, {d}u)"),
                _ => bail!("DXBC immediate width"),
            },
            RegType::ConstantBuffer => {
                let slot = op.indices.first().context("cb slot")?.imm;
                let idx = self.index(op.indices.get(1).context("cb index")?)?;
                format!("cb{slot}[{idx}]")
            }
            RegType::ImmediateConstantBuffer => {
                let idx = self.index(op.indices.first().context("icb index")?)?;
                format!("icb[{idx}]")
            }
            RegType::OutputDepth | RegType::OutputDepthGreaterEqual | RegType::OutputDepthLessEqual => "vec4<u32>(odepth)".into(),
            RegType::InputPrimitiveId => "vec4<u32>(primitive_id)".into(),
            RegType::InputCoverageMask => "vec4<u32>(sample_mask_in)".into(),
            RegType::InputThreadId => "vec4<u32>(gid, 0u)".into(),
            RegType::InputThreadGroupId => "vec4<u32>(wid, 0u)".into(),
            RegType::InputThreadIdInGroup => "vec4<u32>(lid, 0u)".into(),
            RegType::InputThreadIdInGroupFlattened => "vec4<u32>(lindex)".into(),
            other => bail!("DXBC source register file {other:?}"),
        })
    }

    /// A source as a typed `vec4` with swizzle and modifiers.
    fn src(&mut self, op: &Operand, ty: Ty) -> Result<String> {
        let base = self.base(op)?;
        let sw = match op.components {
            Components::One => "xxxx".to_owned(),
            _ => swz(op.swizzle()),
        };
        let raw = if sw == "xyzw" { base } else { format!("{base}.{sw}") };
        let mut v = match ty {
            Ty::U => raw,
            _ => format!("bitcast<{}>({raw})", ty.vec()),
        };
        if op.abs {
            v = format!("abs({v})");
        }
        if op.neg {
            v = format!("(-{v})");
        }
        Ok(v)
    }

    fn scalar(&mut self, op: &Operand, ty: Ty) -> Result<String> {
        Ok(format!("{}.x", self.src(op, ty)?))
    }

    /// Store a typed `vec4` value through a destination operand.
    fn store(&mut self, dst: &Operand, value: &str, ty: Ty, saturate: bool) -> Result<()> {
        if dst.ty == RegType::Null {
            return Ok(());
        }
        let mask = dst.mask();
        if mask == 0 {
            return Ok(());
        }
        let mut v = value.to_owned();
        if saturate && ty == Ty::F {
            v = format!("clamp({v}, vec4<f32>(0.0), vec4<f32>(1.0))");
        }
        let bits = match ty {
            Ty::U => v,
            _ => format!("bitcast<vec4<u32>>({v})"),
        };
        if matches!(dst.ty, RegType::OutputDepth | RegType::OutputDepthGreaterEqual | RegType::OutputDepthLessEqual) {
            self.line(&format!("odepth = ({bits}).x;"));
            return Ok(());
        }
        let base = match dst.ty {
            RegType::Temp => format!("r{}", dst.reg()),
            RegType::Output => format!("o{}", dst.reg()),
            RegType::IndexableTemp => {
                let arr = dst.indices.first().context("x# register")?.imm;
                let idx = self.index(dst.indices.get(1).context("x# index")?)?;
                format!("x{arr}[{idx}]")
            }
            other => bail!("DXBC destination register file {other:?}"),
        };
        if mask == 0xf {
            self.line(&format!("{base} = {bits};"));
        } else {
            let t = self.fresh();
            self.line(&format!("let {t} = {bits};"));
            for (i, c) in LANES.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    self.line(&format!("{base}.{c} = {t}.{c};"));
                }
            }
        }
        Ok(())
    }

    fn cond(&mut self, op: &Operand, nonzero: bool) -> Result<String> {
        let s = self.scalar(op, Ty::U)?;
        Ok(if nonzero { format!("({s} != 0u)") } else { format!("({s} == 0u)") })
    }

    fn texture(&self, slot: u32) -> Result<(TextureDim, SampleType)> {
        self.d.textures.get(&slot).copied().with_context(|| format!("undeclared texture t{slot}"))
    }

    /// Sampling coordinates by dimension: (coords, array index).
    fn coords(&mut self, addr: &Operand, dim: TextureDim) -> Result<(String, Option<String>)> {
        let a = self.src(addr, Ty::F)?;
        Ok(match dim {
            TextureDim::D1 => (format!("{a}.x"), None),
            TextureDim::D2 => (format!("{a}.xy"), None),
            TextureDim::D3 | TextureDim::Cube => (format!("{a}.xyz"), None),
            TextureDim::D1Array => (format!("{a}.x"), Some(format!("i32(round({a}.y))"))),
            TextureDim::D2Array => (format!("{a}.xy"), Some(format!("i32(round({a}.z))"))),
            TextureDim::CubeArray => (format!("{a}.xyz"), Some(format!("i32(round({a}.w))"))),
            other => bail!("sampling a {other:?} resource"),
        })
    }

    fn offset(&self, i: &Instruction, dim: TextureDim) -> String {
        let o = i.offsets.0;
        if o == [0; 3] {
            return String::new();
        }
        match dim {
            TextureDim::D2 | TextureDim::D2Array => format!(", vec2<i32>({}, {})", o[0], o[1]),
            TextureDim::D3 => format!(", vec3<i32>({}, {}, {})", o[0], o[1], o[2]),
            _ => String::new(),
        }
    }

    /// The fetched texel as `vec4<f32|i32|u32>` with the resource swizzle.
    fn texel(&self, value: String, dim_sample: SampleType, resource: &Operand) -> (String, Ty) {
        let (v, ty) = match dim_sample {
            SampleType::Depth => (format!("vec4<f32>({value}, 0.0, 0.0, 0.0)"), Ty::F),
            SampleType::Float => (value, Ty::F),
            SampleType::Sint => (value, Ty::I),
            SampleType::Uint => (value, Ty::U),
        };
        let sw = swz(resource.swizzle());
        (if sw == "xyzw" { v } else { format!("({v}).{sw}") }, ty)
    }

    fn sample(&mut self, i: &Instruction) -> Result<()> {
        let [dst, addr, res, smp, rest @ ..] = i.operands.as_slice() else { bail!("sample operands") };
        let slot = res.reg();
        let (dim, sample) = self.texture(slot)?;
        let (coord, layer) = self.coords(addr, dim)?;
        let layer = layer.map_or(String::new(), |l| format!(", {l}"));
        let off = self.offset(i, dim);
        let (t, s) = (format!("t{slot}"), format!("s{}", smp.reg()));
        let depth = sample == SampleType::Depth;
        let call = match i.opcode {
            69 if depth => format!("textureSample({t}, {s}{coord_sep}{coord}{layer}{off})", coord_sep = ", "),
            69 => format!("textureSample({t}, {s}, {coord}{layer}{off})"),
            74 => {
                let bias = self.scalar(rest.first().context("sample_b bias")?, Ty::F)?;
                format!("textureSampleBias({t}, {s}, {coord}{layer}, {bias}{off})")
            }
            72 => {
                let lod = self.scalar(rest.first().context("sample_l lod")?, Ty::F)?;
                if depth {
                    format!("textureSampleLevel({t}, {s}, {coord}{layer}, i32({lod}){off})")
                } else {
                    format!("textureSampleLevel({t}, {s}, {coord}{layer}, {lod}{off})")
                }
            }
            73 => {
                let ddx = self.src(rest.first().context("sample_d ddx")?, Ty::F)?;
                let ddy = self.src(rest.get(1).context("sample_d ddy")?, Ty::F)?;
                let n = match dim {
                    TextureDim::D1 | TextureDim::D1Array => "x",
                    TextureDim::D2 | TextureDim::D2Array => "xy",
                    _ => "xyz",
                };
                format!("textureSampleGrad({t}, {s}, {coord}{layer}, {ddx}.{n}, {ddy}.{n}{off})")
            }
            // The mask holds the result of the comparison for each pixel.
            70 | 71 if self.options.visibility == Some(slot) => {
                format!("textureLoad({t}, screen_pixel(vec2<i32>(textureDimensions({t}))), 0).x")
            }
            70 | 71 => {
                ensure!(depth, "comparison sampling of a non-depth texture");
                let reference = self.scalar(rest.first().context("sample_c reference")?, Ty::F)?;
                let f = if i.opcode == 70 { "textureSampleCompare" } else { "textureSampleCompareLevel" };
                format!("{f}({t}, {s}, {coord}{layer}, {reference}{off})")
            }
            109 => {
                let component = smp.swizzle()[0];
                if depth {
                    format!("textureGather({t}, {s}, {coord}{layer}{off})")
                } else {
                    format!("textureGather({component}, {t}, {s}, {coord}{layer}{off})")
                }
            }
            other => bail!("sample opcode {other}"),
        };
        let gathered = i.opcode == 109;
        let masked = matches!(i.opcode, 70 | 71) && !depth;
        let (v, ty) = if gathered && depth { (call, Ty::F) } else { self.texel(call, if masked { SampleType::Depth } else { sample }, res) };
        let v = if gathered && depth { let sw = swz(res.swizzle()); if sw == "xyzw" { v } else { format!("({v}).{sw}") } } else { v };
        self.store(dst, &v, ty, i.saturate)
    }

    fn load(&mut self, i: &Instruction) -> Result<()> {
        let [dst, addr, res, ..] = i.operands.as_slice() else { bail!("ld operands") };
        let slot = res.reg();
        let (dim, sample) = self.texture(slot)?;
        let a = self.src(addr, Ty::I)?;
        let t = format!("t{slot}");
        let call = match dim {
            TextureDim::Buffer => format!("textureLoad({t}, {a}.x)"),
            // SM4 ld takes the mip in the post-swizzle w lane, regardless of dimension.
            TextureDim::D1 => format!("textureLoad({t}, {a}.x, {a}.w)"),
            TextureDim::D2 => format!("textureLoad({t}, {a}.xy, {a}.w)"),
            TextureDim::D3 => format!("textureLoad({t}, {a}.xyz, {a}.w)"),
            TextureDim::D1Array => format!("textureLoad({t}, {a}.x, {a}.y, {a}.w)"),
            TextureDim::D2Array => format!("textureLoad({t}, {a}.xy, {a}.z, {a}.w)"),
            TextureDim::D2Ms => {
                let sample_index = self.scalar(i.operands.get(3).context("ld_ms sample")?, Ty::I)?;
                format!("textureLoad({t}, {a}.xy, {sample_index})")
            }
            TextureDim::D2MsArray => bail!("unsupported: multisampled array textures"),
            other => bail!("ld from {other:?}"),
        };
        let (v, ty) = self.texel(call, sample, res);
        self.store(dst, &v, ty, i.saturate)
    }

    fn resinfo(&mut self, i: &Instruction) -> Result<()> {
        let [dst, mip, res] = i.operands.as_slice() else { bail!("resinfo operands") };
        let slot = res.reg();
        let (dim, _) = self.texture(slot)?;
        let m = self.scalar(mip, Ty::U)?;
        let t = format!("t{slot}");
        let levels = format!("f32(textureNumLevels({t}))");
        let size = match dim {
            TextureDim::D1 => format!("vec4<f32>(f32(textureDimensions({t}, {m})), 0.0, 0.0, {levels})"),
            TextureDim::D2 | TextureDim::Cube => format!("vec4<f32>(vec2<f32>(textureDimensions({t}, {m})), 0.0, {levels})"),
            TextureDim::D3 => format!("vec4<f32>(vec3<f32>(textureDimensions({t}, {m})), {levels})"),
            TextureDim::D2Array | TextureDim::CubeArray => format!("vec4<f32>(vec2<f32>(textureDimensions({t}, {m})), f32(textureNumLayers({t})), {levels})"),
            other => bail!("resinfo of {other:?}"),
        };
        // Return type: 0 float, 1 reciprocal float, 2 uint.
        match i.controls & 3 {
            2 => {
                let v = format!("vec4<u32>({size})");
                self.store(dst, &format!("({v}).{}", swz(res.swizzle())), Ty::U, false)
            }
            1 => {
                let v = format!("(vec4<f32>(1.0) / {size})");
                self.store(dst, &format!("({v}).{}", swz(res.swizzle())), Ty::F, false)
            }
            _ => self.store(dst, &format!("({size}).{}", swz(res.swizzle())), Ty::F, i.saturate),
        }
    }

    fn structured(&mut self, i: &Instruction) -> Result<()> {
        let [dst, index, offset, res] = i.operands.as_slice() else { bail!("ld_structured operands") };
        let slot = res.reg();
        let stride = *self.d.structured.get(&slot).with_context(|| format!("undeclared buffer t{slot}"))?;
        let idx = self.scalar(index, Ty::U)?;
        let off = self.scalar(offset, Ty::U)?;
        let base = self.fresh();
        self.line(&format!("let {base} = ({idx} * {stride}u + {off}) / 4u;"));
        let s = res.swizzle();
        let v = format!("vec4<u32>(t{slot}[{base} + {}u], t{slot}[{base} + {}u], t{slot}[{base} + {}u], t{slot}[{base} + {}u])", s[0], s[1], s[2], s[3]);
        self.store(dst, &v, Ty::U, false)
    }

    fn instruction(&mut self, i: &Instruction) -> Result<()> {
        let ops = &i.operands;
        let sat = i.saturate;
        macro_rules! bin {
            ($ty:expr, $fmt:expr) => {{
                let (a, b) = (self.src(&ops[1], $ty)?, self.src(&ops[2], $ty)?);
                let v = format!($fmt, a = a, b = b);
                self.store(&ops[0], &v, $ty, sat)?;
            }};
        }
        macro_rules! un {
            ($ty:expr, $fmt:expr) => {{
                let a = self.src(&ops[1], $ty)?;
                let v = format!($fmt, a = a);
                self.store(&ops[0], &v, $ty, sat)?;
            }};
        }
        macro_rules! cmp {
            ($ty:expr, $op:expr) => {{
                let (a, b) = (self.src(&ops[1], $ty)?, self.src(&ops[2], $ty)?);
                let v = format!("select(vec4<u32>(0u), vec4<u32>(0xffffffffu), {a} {} {b})", $op);
                self.store(&ops[0], &v, Ty::U, false)?;
            }};
        }
        if !matches!(i.opcode, 6 | 10 | 23)
            && let Some(s) = self.switches.last_mut()
            && !s.labels.is_empty()
        {
            let labels = std::mem::take(&mut s.labels).join(", ");
            s.open = true;
            self.line(&format!("case {labels}: {{"));
            self.depth += 1;
        }
        match i.opcode {
            // Declarations and no-ops.
            88..=106 | 143..=162 | 206 | 53 | 58 => {}
            0 => bin!(Ty::F, "({a} + {b})"),
            56 => bin!(Ty::F, "({a} * {b})"),
            14 => bin!(Ty::F, "({a} / {b})"),
            51 => bin!(Ty::F, "min({a}, {b})"),
            52 => bin!(Ty::F, "max({a}, {b})"),
            50 => {
                let (a, b, c) = (self.src(&ops[1], Ty::F)?, self.src(&ops[2], Ty::F)?, self.src(&ops[3], Ty::F)?);
                self.store(&ops[0], &format!("({a} * {b} + {c})"), Ty::F, sat)?;
            }
            15 | 16 | 17 => {
                let n = match i.opcode { 15 => "xy", 16 => "xyz", _ => "xyzw" };
                let (a, b) = (self.src(&ops[1], Ty::F)?, self.src(&ops[2], Ty::F)?);
                self.store(&ops[0], &format!("vec4<f32>(dot({a}.{n}, {b}.{n}))"), Ty::F, sat)?;
            }
            54 => {
                // mov keeps raw bits unless modifiers or saturation need a type.
                let o = &ops[1];
                if o.abs || o.neg || sat {
                    un!(Ty::F, "{a}");
                } else {
                    let a = self.src(o, Ty::U)?;
                    self.store(&ops[0], &a, Ty::U, false)?;
                }
            }
            55 => {
                let c = self.src(&ops[1], Ty::U)?;
                let (a, b) = if sat || ops[2].neg || ops[2].abs || ops[3].neg || ops[3].abs {
                    (format!("bitcast<vec4<u32>>({})", self.src(&ops[2], Ty::F)?), format!("bitcast<vec4<u32>>({})", self.src(&ops[3], Ty::F)?))
                } else {
                    (self.src(&ops[2], Ty::U)?, self.src(&ops[3], Ty::U)?)
                };
                let v = format!("select({b}, {a}, {c} != vec4<u32>(0u))");
                if sat {
                    self.store(&ops[0], &format!("bitcast<vec4<f32>>({v})"), Ty::F, true)?;
                } else {
                    self.store(&ops[0], &v, Ty::U, false)?;
                }
            }
            68 => un!(Ty::F, "inverseSqrt({a})"),
            75 => un!(Ty::F, "sqrt({a})"),
            129 => un!(Ty::F, "(vec4<f32>(1.0) / {a})"),
            25 => un!(Ty::F, "exp2({a})"),
            47 => un!(Ty::F, "log2({a})"),
            26 => un!(Ty::F, "fract({a})"),
            64 => un!(Ty::F, "round({a})"),
            65 => un!(Ty::F, "floor({a})"),
            66 => un!(Ty::F, "ceil({a})"),
            67 => un!(Ty::F, "trunc({a})"),
            11 | 122 | 123 => un!(Ty::F, "dpdx({a})"),
            12 | 124 | 125 => un!(Ty::F, "dpdy({a})"),
            77 => {
                let a = self.src(&ops[2], Ty::F)?;
                let t = self.fresh();
                self.line(&format!("let {t} = {a};"));
                self.store(&ops[0], &format!("sin({t})"), Ty::F, sat)?;
                self.store(&ops[1], &format!("cos({t})"), Ty::F, sat)?;
            }
            49 => cmp!(Ty::F, "<"),
            29 => cmp!(Ty::F, ">="),
            24 => cmp!(Ty::F, "=="),
            57 => cmp!(Ty::F, "!="),
            32 => cmp!(Ty::I, "=="),
            39 => cmp!(Ty::I, "!="),
            34 => cmp!(Ty::I, "<"),
            33 => cmp!(Ty::I, ">="),
            79 => cmp!(Ty::U, "<"),
            80 => cmp!(Ty::U, ">="),
            43 | 86 => {
                let a = self.src(&ops[1], if i.opcode == 43 { Ty::I } else { Ty::U })?;
                self.store(&ops[0], &format!("vec4<f32>({a})"), Ty::F, sat)?;
            }
            27 => {
                let a = self.src(&ops[1], Ty::F)?;
                self.store(&ops[0], &format!("vec4<i32>({a})"), Ty::I, false)?;
            }
            28 => {
                let a = self.src(&ops[1], Ty::F)?;
                self.store(&ops[0], &format!("vec4<u32>({a})"), Ty::U, false)?;
            }
            30 => bin!(Ty::I, "({a} + {b})"),
            40 => un!(Ty::I, "(-{a})"),
            36 => bin!(Ty::I, "max({a}, {b})"),
            37 => bin!(Ty::I, "min({a}, {b})"),
            83 => bin!(Ty::U, "max({a}, {b})"),
            84 => bin!(Ty::U, "min({a}, {b})"),
            1 => bin!(Ty::U, "({a} & {b})"),
            60 => bin!(Ty::U, "({a} | {b})"),
            87 => bin!(Ty::U, "({a} ^ {b})"),
            59 => un!(Ty::U, "(~{a})"),
            41 => {
                let (a, b) = (self.src(&ops[1], Ty::I)?, self.src(&ops[2], Ty::U)?);
                self.store(&ops[0], &format!("({a} << ({b} & vec4<u32>(31u)))"), Ty::I, false)?;
            }
            42 => {
                let (a, b) = (self.src(&ops[1], Ty::I)?, self.src(&ops[2], Ty::U)?);
                self.store(&ops[0], &format!("({a} >> ({b} & vec4<u32>(31u)))"), Ty::I, false)?;
            }
            85 => {
                let (a, b) = (self.src(&ops[1], Ty::U)?, self.src(&ops[2], Ty::U)?);
                self.store(&ops[0], &format!("({a} >> ({b} & vec4<u32>(31u)))"), Ty::U, false)?;
            }
            35 => {
                let (a, b, c) = (self.src(&ops[1], Ty::I)?, self.src(&ops[2], Ty::I)?, self.src(&ops[3], Ty::I)?);
                self.store(&ops[0], &format!("({a} * {b} + {c})"), Ty::I, false)?;
            }
            82 => {
                let (a, b, c) = (self.src(&ops[1], Ty::U)?, self.src(&ops[2], Ty::U)?, self.src(&ops[3], Ty::U)?);
                self.store(&ops[0], &format!("({a} * {b} + {c})"), Ty::U, false)?;
            }
            38 | 81 => {
                // imul/umul: high result (dst0) and low result (dst1).
                let ty = if i.opcode == 38 { Ty::I } else { Ty::U };
                ensure!(ops[0].ty == RegType::Null, "high 32 bits of a 64-bit product");
                let (a, b) = (self.src(&ops[2], ty)?, self.src(&ops[3], ty)?);
                self.store(&ops[1], &format!("({a} * {b})"), ty, false)?;
            }
            78 => {
                let (a, b) = (self.src(&ops[2], Ty::U)?, self.src(&ops[3], Ty::U)?);
                let (ta, tb) = (self.fresh(), self.fresh());
                self.line(&format!("let {ta} = {a};"));
                self.line(&format!("let {tb} = {b};"));
                let zero = format!("{tb} == vec4<u32>(0u)");
                let safe = format!("select({tb}, vec4<u32>(1u), {zero})");
                self.store(&ops[0], &format!("select({ta} / {safe}, vec4<u32>(0xffffffffu), {zero})"), Ty::U, false)?;
                self.store(&ops[1], &format!("select({ta} % {safe}, vec4<u32>(0xffffffffu), {zero})"), Ty::U, false)?;
            }
            134 => un!(Ty::U, "countOneBits({a})"),
            // firstbit_hi/shi count from the top; none gives all ones.
            135 | 137 => {
                let a = self.src(&ops[1], if i.opcode == 135 { Ty::U } else { Ty::I })?;
                let t = self.fresh();
                self.line(&format!("let {t} = vec4<u32>(firstLeadingBit({a}));"));
                self.store(&ops[0], &format!("select(vec4<u32>(31u) - {t}, {t}, {t} == vec4<u32>(0xffffffffu))"), Ty::U, false)?;
            }
            136 => un!(Ty::U, "firstTrailingBit({a})"),
            138 | 139 => {
                // ubfe/ibfe: a field reaching past bit 31 keeps what is there.
                let ty = if i.opcode == 138 { Ty::U } else { Ty::I };
                let (w, o, a) = (self.src(&ops[1], Ty::U)?, self.src(&ops[2], Ty::U)?, self.src(&ops[3], ty)?);
                let (tw, to) = (self.fresh(), self.fresh());
                self.line(&format!("let {tw} = {w} & vec4<u32>(31u);"));
                self.line(&format!("let {to} = min({o} & vec4<u32>(31u), vec4<u32>(32u) - max({tw}, vec4<u32>(1u)));"));
                let field = format!("(({a} << ((vec4<u32>(32u) - {tw} - {to}) & vec4<u32>(31u))) >> ((vec4<u32>(32u) - {tw}) & vec4<u32>(31u)))");
                // Past the end the plain shift already drops the low bits.
                let past = format!("(({o} & vec4<u32>(31u)) + {tw} >= vec4<u32>(32u))");
                let name = if ty == Ty::U { "u32" } else { "i32" };
                let v = format!("select(select({field}, {a} >> ({o} & vec4<u32>(31u)), {past}), vec4<{name}>(0), {tw} == vec4<u32>(0u))");
                self.store(&ops[0], &v, ty, false)?;
            }
            140 => {
                let (w, o) = (self.src(&ops[1], Ty::U)?, self.src(&ops[2], Ty::U)?);
                let (a, b) = (self.src(&ops[3], Ty::U)?, self.src(&ops[4], Ty::U)?);
                let (to, mask) = (self.fresh(), self.fresh());
                self.line(&format!("let {to} = {o} & vec4<u32>(31u);"));
                self.line(&format!("let {mask} = ((vec4<u32>(1u) << ({w} & vec4<u32>(31u))) - vec4<u32>(1u)) << {to};"));
                self.store(&ops[0], &format!("((({a} << {to}) & {mask}) | ({b} & ~{mask}))"), Ty::U, false)?;
            }
            142 => {
                // swapc writes both outputs from the values before it.
                let (c, a, b) = (self.src(&ops[2], Ty::U)?, self.src(&ops[3], Ty::U)?, self.src(&ops[4], Ty::U)?);
                let (tc, ta, tb) = (self.fresh(), self.fresh(), self.fresh());
                self.line(&format!("let {tc} = {c} != vec4<u32>(0u);"));
                self.line(&format!("let {ta} = {a};"));
                self.line(&format!("let {tb} = {b};"));
                self.store(&ops[0], &format!("select({ta}, {tb}, {tc})"), Ty::U, false)?;
                self.store(&ops[1], &format!("select({tb}, {ta}, {tc})"), Ty::U, false)?;
            }
            141 => un!(Ty::U, "reverseBits({a})"),
            130 => {
                let a = self.src(&ops[1], Ty::F)?;
                let v = format!("vec4<u32>(pack2x16float(vec2<f32>({a}.x, 0.0)), pack2x16float(vec2<f32>({a}.y, 0.0)), pack2x16float(vec2<f32>({a}.z, 0.0)), pack2x16float(vec2<f32>({a}.w, 0.0)))");
                self.store(&ops[0], &v, Ty::U, false)?;
            }
            131 => {
                let a = self.src(&ops[1], Ty::U)?;
                let v = format!("vec4<f32>(unpack2x16float({a}.x).x, unpack2x16float({a}.y).x, unpack2x16float({a}.z).x, unpack2x16float({a}.w).x)");
                self.store(&ops[0], &v, Ty::F, sat)?;
            }
            69 | 70 | 71 | 72 | 73 | 74 | 109 => self.sample(i)?,
            45 | 46 => self.load(i)?,
            61 => self.resinfo(i)?,
            167 => self.structured(i)?,
            // Control flow.
            31 => {
                let c = self.cond(&ops[0], i.test_nonzero)?;
                self.line(&format!("if {c} {{"));
                self.depth += 1;
            }
            18 => {
                self.depth = self.depth.checked_sub(1).context("else without if")?;
                self.line("} else {");
                self.depth += 1;
            }
            76 => {
                let v = self.scalar(&ops[0], Ty::U)?;
                self.line(&format!("switch {v} {{"));
                self.depth += 1;
                self.switches.push(Switch::default());
            }
            6 | 10 => {
                let label = if i.opcode == 10 { "default".to_owned() } else { format!("{}u", ops[0].imm.first().context("case label")?) };
                let s = self.switches.last_mut().context("case without switch")?;
                s.default |= i.opcode == 10;
                s.labels.push(label);
                if std::mem::take(&mut s.open) {
                    self.depth = self.depth.checked_sub(1).context("unbalanced DXBC switch")?;
                    self.line("}");
                }
            }
            23 => {
                let s = self.switches.pop().context("endswitch without switch")?;
                if s.open {
                    self.depth = self.depth.checked_sub(1).context("unbalanced DXBC switch")?;
                    self.line("}");
                }
                if !s.labels.is_empty() {
                    self.line(&format!("case {}: {{}}", s.labels.join(", ")));
                }
                if !s.default {
                    self.line("default: {}");
                }
                self.depth = self.depth.checked_sub(1).context("unbalanced DXBC switch")?;
                self.line("}");
            }
            21 | 22 => {
                self.depth = self.depth.checked_sub(1).context("unbalanced DXBC control flow")?;
                self.line("}");
            }
            48 => {
                self.line("loop {");
                self.depth += 1;
            }
            2 => self.line("break;"),
            7 => self.line("continue;"),
            3 | 8 | 63 => {
                let c = self.cond(&ops[0], i.test_nonzero)?;
                let what = match i.opcode { 3 => "break;", 8 => "continue;", _ => "return;" };
                self.line(&format!("if {c} {{ {what} }}"));
            }
            13 => {
                let c = self.cond(&ops[0], i.test_nonzero)?;
                self.line(&format!("if {c} {{ discard; }}"));
            }
            62 => {
                if self.depth > 0 {
                    self.line("return;");
                }
            }
            163..=189 => bail!("unsupported: unordered access views in a {:?} program (opcode {})", self.p.stage, i.opcode),
            other => bail!("DXBC opcode {other} is not translated"),
        }
        Ok(())
    }
}

fn wgsl_type(c: ComponentType) -> &'static str {
    match c {
        ComponentType::Float => "vec4<f32>",
        ComponentType::Sint => "vec4<i32>",
        ComponentType::Uint => "vec4<u32>",
    }
}

fn locations(stage: Stage, input: bool, elements: &[SigElement], table: &BTreeMap<(String, u32), u32>) -> Vec<Interface> {
    let mut used: BTreeSet<u32> = table.values().copied().collect();
    let mut next = 0;
    elements
        .iter()
        .map(|e| {
            let system = is_builtin(stage, input, &e.semantic);
            let location = if system {
                None
            } else {
                Some(table.get(&e.key()).copied().unwrap_or_else(|| {
                    while used.contains(&next) {
                        next += 1;
                    }
                    used.insert(next);
                    next
                }))
            };
            Interface { element: e.clone(), location }
        })
        .collect()
}

/// Bits of a location value (`vec4<f32|i32|u32>`) as `vec4<u32>`.
fn bits(c: ComponentType, v: &str) -> String {
    match c {
        ComponentType::Uint => v.to_owned(),
        _ => format!("bitcast<vec4<u32>>({v})"),
    }
}

/// Translate one decoded program. `group` is the bind group of its
/// resources; `linkage` fixes semantic locations (empty: signature order).
pub fn translate(
    p: &Program,
    inputs: &[SigElement],
    outputs: &[SigElement],
    group: u32,
    linkage: &Linkage,
) -> Result<Translation> {
    translate_stage(p, inputs, outputs, group, linkage, Options::default())
}

/// Fragment stage for a target using SrcAlpha / OneMinusSrcAlpha RGB
/// blending. Zero coverage has no RGB contribution. A non-finite colour
/// (e.g. log2(0) * 0 in a disabled layer) would otherwise poison the HDR
/// destination via NaN * 0. Keep the alpha, depth and discard semantics.
pub fn translate_straight_alpha(shader: &crate::Shader, group: u32, linkage: &Linkage) -> Result<Translation> {
    translate_pixel(shader, group, linkage, Options { straight_alpha: true, ..Default::default() })
}

/// Adaptations of a pixel stage to the pass which draws it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// See [`translate_straight_alpha`].
    pub straight_alpha: bool,
    /// A shadow map slot supplied as a screen-sized visibility mask, bottom
    /// row first: comparison samples read the pixel's own visibility.
    pub visibility: Option<u32>,
}

pub fn translate_pixel(shader: &crate::Shader, group: u32, linkage: &Linkage, options: Options) -> Result<Translation> {
    if shader.program.stage != Stage::Pixel {
        bail!("straight alpha and screen visibility require a pixel stage");
    }
    translate_stage(&shader.program, &shader.inputs, &shader.outputs, group, linkage, options)
}

fn translate_stage(
    p: &Program,
    inputs: &[SigElement],
    outputs: &[SigElement],
    group: u32,
    linkage: &Linkage,
    options: Options,
) -> Result<Translation> {
    let straight_alpha = options.straight_alpha;
    let (entry, attr) = match p.stage {
        Stage::Vertex => ("vs_main", "@vertex"),
        Stage::Pixel => ("fs_main", "@fragment"),
        Stage::Compute => ("cs_main", "@compute"),
        other => bail!("unsupported: {other:?} shaders have no WebGPU stage"),
    };
    if p.stage == Stage::Vertex && !outputs.iter().any(|o| o.semantic.eq_ignore_ascii_case("SV_POSITION")) {
        bail!("unsupported: vertex program without SV_Position (feeds a geometry stage)");
    }
    if inputs.iter().chain(outputs).any(|e| e.semantic.eq_ignore_ascii_case("SV_RenderTargetArrayIndex") || e.semantic.eq_ignore_ascii_case("SV_ViewportArrayIndex")) {
        bail!("unsupported: per-primitive render target layer or viewport selection");
    }
    let d = decls(p, options.visibility)?;
    let mut e = Emitter { p, d, out: String::new(), depth: 0, tmp: 0, switches: Vec::new(), input_count: inputs.iter().map(|e| e.register + 1).max().unwrap_or(0), indexed_inputs: false, options };
    // Body first: it fixes which temporaries exist.
    for i in &e.p.instructions {
        e.instruction(i).with_context(|| format!("opcode {}", i.opcode))?;
    }
    ensure!(e.depth == 0, "unterminated DXBC control flow");
    let body = std::mem::take(&mut e.out);
    let (indexed_inputs, input_count) = (e.indexed_inputs, e.input_count);
    let d = &e.d;

    let mut w = String::new();
    w.push_str("diagnostic(off, derivative_uniformity);\n\n");
    let mut bindings = Vec::new();
    for (&slot, &size) in &d.cbuffers {
        writeln!(w, "@group({group}) @binding({slot}) var<uniform> cb{slot}: array<vec4<u32>, {size}>;")?;
        bindings.push(Binding::Uniform { slot, binding: slot, size });
    }
    for (&slot, &(dim, sample)) in &d.textures {
        let binding = TEXTURE_BINDING_BASE + slot;
        let kind = match sample { SampleType::Float | SampleType::Depth => "f32", SampleType::Sint => "i32", SampleType::Uint => "u32" };
        let ty = match (dim, sample) {
            (TextureDim::D2, SampleType::Depth) => "texture_depth_2d".to_owned(),
            (TextureDim::D2Array, SampleType::Depth) => "texture_depth_2d_array".to_owned(),
            (TextureDim::Cube, SampleType::Depth) => "texture_depth_cube".to_owned(),
            (TextureDim::CubeArray, SampleType::Depth) => "texture_depth_cube_array".to_owned(),
            (_, SampleType::Depth) => bail!("comparison sampling of a {dim:?} texture"),
            (TextureDim::D1, _) => format!("texture_1d<{kind}>"),
            (TextureDim::D2, _) => format!("texture_2d<{kind}>"),
            (TextureDim::D2Ms, _) => format!("texture_multisampled_2d<{kind}>"),
            (TextureDim::D3, _) => format!("texture_3d<{kind}>"),
            (TextureDim::Cube, _) => format!("texture_cube<{kind}>"),
            (TextureDim::D2Array, _) => format!("texture_2d_array<{kind}>"),
            (TextureDim::CubeArray, _) => format!("texture_cube_array<{kind}>"),
            (other, _) => bail!("{other:?} shader resources"),
        };
        writeln!(w, "@group({group}) @binding({binding}) var t{slot}: {ty};")?;
        bindings.push(Binding::Texture { slot, binding, dim, sample });
    }
    for (&slot, &stride) in &d.structured {
        let binding = TEXTURE_BINDING_BASE + slot;
        writeln!(w, "@group({group}) @binding({binding}) var<storage, read> t{slot}: array<u32>;")?;
        bindings.push(Binding::Storage { slot, binding, stride });
    }
    for (&slot, &comparison) in &d.samplers {
        let binding = SAMPLER_BINDING_BASE + slot;
        writeln!(w, "@group({group}) @binding({binding}) var s{slot}: {};", if comparison { "sampler_comparison" } else { "sampler" })?;
        bindings.push(Binding::Sampler { slot, binding, comparison });
    }
    if !d.icb.is_empty() {
        ensure!(d.icb.len() % 4 == 0, "immediate constant buffer width");
        let values: Vec<String> = d.icb.chunks(4).map(|c| format!("vec4<u32>({}u, {}u, {}u, {}u)", c[0], c[1], c[2], c[3])).collect();
        writeln!(w, "var<private> icb: array<vec4<u32>, {}> = array<vec4<u32>, {}>({});", values.len(), values.len(), values.join(", "))?;
    }

    // Stage interface.
    let ins = locations(p.stage, true, inputs, &linkage.inputs);
    let outs = locations(p.stage, false, outputs, &linkage.outputs);
    let in_regs: BTreeSet<u32> = inputs.iter().map(|e| e.register).collect();
    let out_regs: BTreeSet<u32> = outputs.iter().filter(|e| !matches!(e.semantic.to_ascii_uppercase().as_str(), "SV_DEPTH" | "SV_DEPTHGREATEREQUAL" | "SV_DEPTHLESSEQUAL" | "SV_COVERAGE")).map(|e| e.register).collect();
    for r in &in_regs {
        writeln!(w, "var<private> v{r}: vec4<u32>;")?;
    }
    for r in &out_regs {
        writeln!(w, "var<private> o{r}: vec4<u32>;")?;
    }
    if d.output_depth || outputs.iter().any(|o| o.semantic.to_ascii_uppercase().starts_with("SV_DEPTH")) {
        writeln!(w, "var<private> odepth: u32;")?;
    }
    for &(r, n) in &d.indexable {
        writeln!(w, "var<private> x{r}: array<vec4<u32>, {n}>;")?;
    }
    for r in 0..d.temps {
        writeln!(w, "var<private> r{r}: vec4<u32>;")?;
    }

    // Input struct.
    let mut in_fields = Vec::new();
    let mut copy_in = Vec::new();
    for (n, io) in ins.iter().enumerate() {
        let el = &io.element;
        let name = format!("i{n}");
        let sem = el.semantic.to_ascii_uppercase();
        let (decl, value) = match (p.stage, io.location, sem.as_str()) {
            (_, Some(loc), _) => {
                let interp = if p.stage == Stage::Pixel {
                    let mode = d.interpolation.get(&el.register).copied().unwrap_or(2);
                    if el.component != ComponentType::Float || mode == 1 {
                        " @interpolate(flat)"
                    } else {
                        match mode {
                            3 => " @interpolate(perspective, centroid)",
                            4 => " @interpolate(linear)",
                            5 => " @interpolate(linear, centroid)",
                            6 => " @interpolate(perspective, sample)",
                            7 => " @interpolate(linear, sample)",
                            _ => "",
                        }
                    }
                } else {
                    ""
                };
                (format!("@location({loc}){interp} {name}: {}", wgsl_type(el.component)), bits(el.component, &format!("input.{name}")))
            }
            (Stage::Pixel, None, "SV_POSITION") => (format!("@builtin(position) {name}: vec4<f32>"), format!("bitcast<vec4<u32>>(input.{name})")),
            (Stage::Pixel, None, "SV_ISFRONTFACE") => (format!("@builtin(front_facing) {name}: bool"), format!("vec4<u32>(select(0u, 0xffffffffu, input.{name}))")),
            (Stage::Pixel, None, "SV_SAMPLEINDEX") => (format!("@builtin(sample_index) {name}: u32"), format!("vec4<u32>(input.{name})")),
            (Stage::Vertex, None, "SV_VERTEXID") => (format!("@builtin(vertex_index) {name}: u32"), format!("vec4<u32>(input.{name})")),
            (Stage::Vertex, None, "SV_INSTANCEID") => (format!("@builtin(instance_index) {name}: u32"), format!("vec4<u32>(input.{name})")),
            (_, None, other) => bail!("{other} input"),
        };
        in_fields.push(decl);
        // Scatter the element's components into its register lanes.
        let first = el.first_component() as usize;
        let count = el.component_count() as usize;
        let t = format!("e{n}");
        copy_in.push(format!("let {t} = {value};"));
        for k in 0..count.min(4 - first) {
            copy_in.push(format!("v{}.{} = {t}.{};", el.register, LANES[first + k], LANES[k]));
        }
    }
    if options.visibility.is_some() {
        let position = match ins.iter().position(|io| io.element.semantic.eq_ignore_ascii_case("SV_POSITION")) {
            Some(n) => format!("i{n}"),
            None => {
                in_fields.push("@builtin(position) screen_position: vec4<f32>".into());
                "screen_position".into()
            }
        };
        writeln!(w, "var<private> screen: vec2<f32>;")?;
        writeln!(w, "fn screen_pixel(size: vec2<i32>) -> vec2<i32> {{ return clamp(vec2<i32>(i32(screen.x), size.y - 1 - i32(screen.y)), vec2<i32>(0), size - 1); }}")?;
        copy_in.push(format!("screen = input.{position}.xy;"));
    }
    if indexed_inputs {
        writeln!(w, "var<private> inputs: array<vec4<u32>, {input_count}>;")?;
        copy_in.extend(in_regs.iter().map(|r| format!("inputs[{r}] = v{r};")));
    }
    let mut out_fields = Vec::new();
    let mut copy_out = Vec::new();
    for (n, io) in outs.iter().enumerate() {
        let el = &io.element;
        let name = format!("o{n}");
        let sem = el.semantic.to_ascii_uppercase();
        let first = el.first_component() as usize;
        let lanes: String = (0..4).map(|k| LANES[(first + k).min(3)]).collect();
        let gathered = format!("o{}.{lanes}", el.register);
        match (p.stage, io.location, sem.as_str()) {
            (Stage::Pixel, _, "SV_TARGET") => {
                out_fields.push(format!("@location({}) {name}: {}", el.index, wgsl_type(el.component)));
                copy_out.push(format!("output.{name} = {};", typed(el.component, &gathered)));
                if straight_alpha && el.index == 0 && el.component == ComponentType::Float && el.component_count() == 4 {
                    copy_out.push(format!("if (output.{name}.w == 0.0) {{ output.{name} = vec4<f32>(0.0); }}"));
                }
            }
            (Stage::Pixel, _, s) if s.starts_with("SV_DEPTH") => {
                out_fields.push(format!("@builtin(frag_depth) {name}: f32"));
                copy_out.push(format!("output.{name} = bitcast<f32>(odepth);"));
            }
            (Stage::Vertex, _, "SV_POSITION") => {
                out_fields.push(format!("@builtin(position) {name}: vec4<f32>"));
                copy_out.push(format!("output.{name} = bitcast<vec4<f32>>(o{});", el.register));
                if linkage.reversed_depth {
                    copy_out.push(format!("output.{name}.z = output.{name}.w - output.{name}.z;"));
                }
            }
            (Stage::Vertex, Some(loc), _) => {
                let interp = if el.component == ComponentType::Float { "" } else { " @interpolate(flat)" };
                out_fields.push(format!("@location({loc}){interp} {name}: {}", wgsl_type(el.component)));
                copy_out.push(format!("output.{name} = {};", typed(el.component, &gathered)));
            }
            (_, _, other) => bail!("{other} output"),
        }
    }
    if !in_fields.is_empty() {
        writeln!(w, "\nstruct Input {{\n    {},\n}}", in_fields.join(",\n    "))?;
    }
    if !out_fields.is_empty() {
        writeln!(w, "\nstruct Output {{\n    {},\n}}", out_fields.join(",\n    "))?;
    }
    writeln!(w, "\nfn body() {{")?;
    w.push_str(&body);
    w.push_str("}\n\n");
    let params = if in_fields.is_empty() { String::new() } else { "input: Input".to_owned() };
    let ret = if out_fields.is_empty() { String::new() } else { " -> Output".to_owned() };
    writeln!(w, "{attr} fn {entry}({params}){ret} {{")?;
    for l in &copy_in {
        writeln!(w, "    {l}")?;
    }
    w.push_str("    body();\n");
    if !out_fields.is_empty() {
        w.push_str("    var output: Output;\n");
        for l in &copy_out {
            writeln!(w, "    {l}")?;
        }
        w.push_str("    return output;\n");
    }
    w.push_str("}\n");
    Ok(Translation { wgsl: w, stage: p.stage, entry, bindings, inputs: ins, outputs: outs })
}

fn typed(c: ComponentType, v: &str) -> String {
    match c {
        ComponentType::Uint => v.to_owned(),
        ComponentType::Sint => format!("bitcast<vec4<i32>>({v})"),
        ComponentType::Float => format!("bitcast<vec4<f32>>({v})"),
    }
}
