// SPDX-License-Identifier: MPL-2.0
//! Unity `Shader` (class 48) as program passes: the parsed form's passes
//! with their fixed-function state, keyword variants of each stage and the
//! parameter tables that place material and engine values in constant
//! buffers, textures and samplers. Programs are D3D11 DXBC containers
//! (platform 4) from the compressed per-platform blob.
pub(crate) mod texture_stacks;
use crate::managed::{Fields, Value};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

/// A numeric state value that may be bound to a material property.
#[derive(Clone, Debug, PartialEq)]
pub struct StateValue {
    pub value: f32,
    /// Material property supplying the value (`[_SrcBlend]`), if any.
    pub property: Option<String>,
}

impl StateValue {
    fn read(f: Option<&Fields>, default: f32) -> Self {
        let Some(f) = f else { return Self { value: default, property: None } };
        let name = f.string("name").unwrap_or("");
        Self {
            value: f.float("val").map_or(default, |v| v as f32),
            property: (!name.is_empty() && name != "<noninit>").then(|| name.to_owned()),
        }
    }
    /// The value with material floats applied.
    pub fn resolve(&self, floats: &dyn Fn(&str) -> Option<f32>) -> f32 {
        self.property.as_deref().and_then(floats).unwrap_or(self.value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlendTarget {
    pub src: StateValue,
    pub dst: StateValue,
    pub src_alpha: StateValue,
    pub dst_alpha: StateValue,
    pub op: StateValue,
    pub op_alpha: StateValue,
    pub mask: StateValue,
}

/// Fixed-function pass state (UnityEngine.Rendering enums).
#[derive(Clone, Debug, PartialEq)]
pub struct PassState {
    pub blend: Vec<BlendTarget>,
    pub separate_blend: bool,
    /// CompareFunction (0 disabled, 4 LessEqual, 8 Always, ...).
    pub z_test: StateValue,
    pub z_write: StateValue,
    /// CullMode: 0 off, 1 front, 2 back.
    pub cull: StateValue,
    pub offset_factor: StateValue,
    pub offset_units: StateValue,
    pub alpha_to_mask: StateValue,
    pub tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// `dim` components.
    Vector { dim: u32 },
    Matrix { rows: u32 },
}

/// A value placed in a constant buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// Byte offset within the buffer.
    pub offset: u32,
    /// Element count of an array parameter (0: not an array).
    pub array: u32,
    /// ShaderParamType: 0 float, 1 int, 2 bool, 3 half, 4 short, 5 uint.
    pub ty: i64,
    pub kind: ParamKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstantBuffer {
    pub name: String,
    /// Register `b#`.
    pub slot: u32,
    pub size: u32,
    pub params: Vec<Param>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureParam {
    pub name: String,
    /// Register `t#`.
    pub slot: u32,
    /// Register `s#` of its sampler, when it has one.
    pub sampler: Option<u32>,
    /// TextureDimension (2 = 2D, 3 = 3D, 4 = Cube, 5 = 2DArray).
    pub dim: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubProgram {
    pub blob_index: u32,
    pub keywords: BTreeSet<String>,
    pub tier: i64,
    pub gpu_type: i64,
    pub buffers: Vec<ConstantBuffer>,
    /// Loose (global-scope) vector/matrix parameters, rare on D3D11.
    pub loose: Vec<Param>,
    pub textures: Vec<TextureParam>,
    /// Inline samplers: (sampler state code, register).
    pub samplers: Vec<(u32, u32)>,
    /// Structured buffers: (name, register `t#`).
    pub resources: Vec<(String, u32)>,
    /// Variant parameters that require linking before the program can draw.
    pub stored: Option<StoredParameters>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoredParameters {
    Blob(u32, std::sync::Arc<Parameters>),
    Inline(std::sync::Arc<Parameters>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub name: String,
    /// 0 normal, 1 UsePass, 2 GrabPass.
    pub kind: i64,
    pub state: PassState,
    pub vertex: Vec<SubProgram>,
    pub fragment: Vec<SubProgram>,
    pub tags: BTreeMap<String, String>,
    /// Stages WebGPU lacks (geometry/hull/domain programs present).
    pub extra_stages: bool,
    /// GrabPass target name (`m_TextureName`; empty for `_GrabTexture`).
    pub texture_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubShader {
    pub passes: Vec<Pass>,
    pub tags: BTreeMap<String, String>,
    pub lod: i64,
}

#[cfg(test)]
impl SubShader {
    /// Opaque passes without programs, for probes that have no build.
    pub fn blank(passes: usize) -> Self {
        let v = |value| StateValue { value, property: None };
        let blend = BlendTarget { src: v(1.), dst: v(0.), src_alpha: v(1.), dst_alpha: v(0.), op: v(0.), op_alpha: v(0.), mask: v(15.) };
        let state = PassState {
            blend: vec![blend; 8], separate_blend: false, z_test: v(4.), z_write: v(1.), cull: v(2.),
            offset_factor: v(0.), offset_units: v(0.), alpha_to_mask: v(0.), tags: BTreeMap::new(),
        };
        let pass = |i| Pass {
            name: format!("Pass{i}"), kind: 0, state: state.clone(), vertex: vec![], fragment: vec![],
            tags: BTreeMap::new(), extra_stages: false, texture_name: String::new(),
        };
        Self { passes: (0..passes).map(pass).collect(), tags: BTreeMap::new(), lod: 0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderInfo {
    pub name: String,
    pub fallback: String,
    pub sub_shaders: Vec<SubShader>,
    /// Texture properties' declared defaults (`white`, `black`, `gray`,
    /// `bump`, `red`; empty when unnamed).
    pub texture_defaults: BTreeMap<String, String>,
    /// Declared material properties in declaration order.
    pub properties: Vec<Property>,
    /// `Dependency "name" = "shader"` entries as (name, shader name).
    pub dependencies: Vec<(String, String)>,
    /// Keywords any variant declares: the shader's own table since 2021.2,
    /// else the names its programs use.
    pub keywords: Vec<String>,
}

/// A ShaderLab `Properties` entry (SerializedProperty).
#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub name: String,
    pub description: String,
    pub attributes: Vec<String>,
    /// ShaderPropertyType: 0 Color, 1 Vector, 2 Float, 3 Range, 4 Texture.
    pub ty: i64,
    /// ShaderPropertyFlags bits as serialized.
    pub flags: i64,
    /// Default value; a Range holds (default, min, max).
    pub default: [f32; 4],
    pub texture_default: String,
    /// TextureDimension of a texture property.
    pub texture_dim: i64,
}

/// Unity's built-in default texture for a texture property default name
/// (Unity 2017–2019 values, RGBA). Unknown or empty names are gray, as
/// ShaderLab treats an unrecognised default.
pub fn default_texture_value(name: &str) -> [f32; 4] {
    match name.to_ascii_lowercase().as_str() {
        "white" => [1., 1., 1., 1.],
        "black" => [0., 0., 0., 0.],
        "bump" => [0.5, 0.5, 1., 0.5],
        "red" => [1., 0., 0., 0.],
        _ => [0.5, 0.5, 0.5, 0.5],
    }
}

/// ShaderLab tags; players serialize the keys upper-case (`QUEUE`,
/// `LIGHTMODE`), so keys are normalized to upper case.
fn tags(f: Option<&Fields>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for t in f.and_then(|f| f.array("tags")).unwrap_or(&[]) {
        if let Value::Struct(t) = t
            && let (Some(k), Some(v)) = (t.string("first"), t.string("second"))
        {
            out.insert(k.to_ascii_uppercase(), v.to_owned());
        }
    }
    out
}

fn int(f: &Fields, k: &str) -> i64 {
    f.int(k).unwrap_or(0)
}

fn structs<'a>(f: &'a Fields, k: &str) -> impl Iterator<Item = &'a Fields> {
    f.array(k).unwrap_or(&[]).iter().filter_map(|v| match v {
        Value::Struct(s) => Some(s),
        _ => None,
    })
}

/// Constant buffer offset of a parameter; renamed in 6000.6.
fn offset(f: &Fields) -> u32 {
    f.int("m_Index").or_else(|| f.int("m_OffsetInConstantBuffer")).unwrap_or(0) as u32
}

/// Register of a resource: a number, or since 6000.6 a `Binding`. An absent
/// sampler has every bit set.
fn register(f: &Fields, number: &str, binding: &str) -> Option<u32> {
    let slot = match f.fields(binding) {
        Some(b) => int(b, "m_Slot") as i32,
        None => int(f, number) as i32,
    };
    (slot >= 0).then_some(slot as u32 & 0xffff)
}

fn params(f: &Fields, names: &BTreeMap<i64, String>) -> Result<Vec<Param>> {
    let name = |i: i64| names.get(&i).cloned().with_context(|| format!("shader name index {i}"));
    let mut out = Vec::new();
    for v in structs(f, "m_VectorParams") {
        out.push(Param { name: name(int(v, "m_NameIndex"))?, offset: offset(v), array: int(v, "m_ArraySize") as u32, ty: int(v, "m_Type"), kind: ParamKind::Vector { dim: int(v, "m_Dim").max(1) as u32 } });
    }
    for m in structs(f, "m_MatrixParams") {
        out.push(Param { name: name(int(m, "m_NameIndex"))?, offset: offset(m), array: int(m, "m_ArraySize") as u32, ty: int(m, "m_Type"), kind: ParamKind::Matrix { rows: int(m, "m_RowCount").max(1) as u32 } });
    }
    // Struct parameters (arrays of structs) flatten their members.
    for s in structs(f, "m_StructParams") {
        let base = offset(s);
        let stride = int(s, "m_StructSize") as u32;
        let count = int(s, "m_ArraySize").max(1) as u32;
        let members = params(s, names)?;
        let prefix = name(int(s, "m_NameIndex"))?;
        for e in 0..count {
            for m in &members {
                out.push(Param { name: format!("{prefix}[{e}].{}", m.name), offset: base + e * stride + m.offset, ..m.clone() });
            }
        }
    }
    Ok(out)
}

/// Parameters of one program, or those all variants of a stage share.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parameters {
    loose: Vec<Param>,
    buffers: Vec<(String, u32, Vec<Param>)>,
    /// Register of a constant buffer by name.
    slots: BTreeMap<String, u32>,
    textures: Vec<TextureParam>,
    samplers: Vec<(u32, u32)>,
    /// Structured buffers and their registers.
    resources: Vec<(String, u32)>,
}

impl Parameters {
    fn read(f: &Fields, names: &BTreeMap<i64, String>) -> Result<Self> {
        let name = |f: &Fields| {
            let i = int(f, "m_NameIndex");
            names.get(&i).cloned().with_context(|| format!("shader name index {i}"))
        };
        // Built-in resource shaders pack stage flags above the register
        // (0x0401_0000 = vertex b0); player shaders store the register.
        let slots = structs(f, "m_ConstantBufferBindings").map(|b| Ok((name(b)?, register(b, "m_Index", "m_Binding").unwrap_or(0)))).collect::<Result<_>>()?;
        let buffers = structs(f, "m_ConstantBuffers").map(|cb| Ok((name(cb)?, int(cb, "m_Size") as u32, params(cb, names)?))).collect::<Result<_>>()?;
        let textures = structs(f, "m_TextureParams")
            .map(|t| {
                Ok(TextureParam { name: name(t)?, slot: register(t, "m_Index", "m_Binding").unwrap_or(0), sampler: register(t, "m_SamplerIndex", "m_SamplerBinding"), dim: int(t, "m_Dim") })
            })
            .collect::<Result<_>>()?;
        let samplers = structs(f, "m_Samplers").map(|s| (int(s, "sampler") as u32, register(s, "bindPoint", "m_Binding").unwrap_or(0))).collect();
        let resources = structs(f, "m_BufferParams").map(|b| Ok((name(b)?, register(b, "m_Index", "m_Binding").unwrap_or(0) & 0xffff))).collect::<Result<_>>()?;
        Ok(Self { loose: params(f, names)?, buffers, slots, textures, samplers, resources })
    }

    /// The parameter entry late 2021.3 and newer releases store next to the
    /// programs: constant groups (the loose ones first), then resources.
    fn parse(bytes: &[u8]) -> Result<Self> {
        struct Words<'a>(&'a [u8]);
        impl Words<'_> {
            fn int(&mut self) -> Result<i32> {
                let (head, rest) = self.0.split_first_chunk::<4>().context("shader parameter entry ends early")?;
                self.0 = rest;
                Ok(i32::from_le_bytes(*head))
            }
            fn count(&mut self) -> Result<usize> {
                let n = usize::try_from(self.int()?)?;
                ensure!(n <= self.0.len() / 4, "shader parameter count {n}");
                Ok(n)
            }
            fn text(&mut self) -> Result<String> {
                let n = usize::try_from(self.int()?)?;
                let text = self.0.get(..n).context("shader parameter name")?;
                let text = String::from_utf8(text.to_vec())?;
                self.0 = self.0.get(n.next_multiple_of(4)..).context("shader parameter name")?;
                Ok(text)
            }
            fn params(&mut self) -> Result<Vec<Param>> {
                (0..self.count()?).map(|_| {
                    let name = self.text()?;
                    let [ty, rows, columns, matrix, array, index] = [self.int()?, self.int()?, self.int()?, self.int()?, self.int()?, self.int()?];
                    let kind = if matrix > 0 { ParamKind::Matrix { rows: rows.max(1) as u32 } } else { ParamKind::Vector { dim: columns.max(1) as u32 } };
                    Ok(Param { name, offset: index as u32, array: array as u32, ty: i64::from(ty), kind })
                }).collect()
            }
            /// 6000.6 lists vectors and matrices apart and packs the rank
            /// (low byte) with the scalar type.
            fn packed(&mut self) -> Result<Vec<Param>> {
                let mut out = Vec::new();
                for matrix in [false, true] {
                    for _ in 0..self.count()? {
                        let name = self.text()?;
                        let [shape, array, offset] = [self.int()?, self.int()?, self.int()?];
                        let rank = (shape & 0xff).max(1) as u32;
                        let kind = if matrix { ParamKind::Matrix { rows: rank } } else { ParamKind::Vector { dim: rank } };
                        out.push(Param { name, offset: offset as u32, array: array as u32, ty: i64::from(shape >> 16), kind });
                    }
                }
                Ok(out)
            }
            fn binding(&mut self) -> Result<i32> {
                let space = self.int()?;
                ensure!(space == 0, "shader binding space {space:#x}");
                self.int()
            }
        }
        let mut r = Words(bytes);
        let mut out = Self::default();
        let version = r.int()?;
        if version >= 202_605_290 {
            // From 6000.7 specialization constants replace the loose group.
            let loose = version < 202_606_220;
            if !loose {
                let n = r.count()?;
                ensure!(n == 0, "{n} shader specialization constants");
            }
            for group in 0..r.count()? {
                let name = r.text()?;
                let size = r.int()? as u32;
                let params = r.packed()?;
                let structs = r.count()?;
                ensure!(structs == 0, "{structs} struct parameters of constant buffer {name}");
                if loose && group == 0 { out.loose = params } else { out.buffers.push((name, size, params)) }
            }
            for _ in 0..r.count()? {
                let name = r.text()?;
                let [slot, sampler, dim] = [r.binding()?, r.binding()?, r.int()?];
                out.textures.push(TextureParam { name, slot: slot as u32 & 0xffff, sampler: (sampler >= 0).then_some(sampler as u32 & 0xffff), dim: i64::from(dim) >> 1 });
            }
            let buffers = r.count()?;
            ensure!(buffers == 0, "{buffers} shader buffer parameters");
            for _ in 0..r.count()? {
                let name = r.text()?;
                out.slots.insert(name, r.binding()? as u32 & 0xffff);
            }
            let views = r.count()?;
            ensure!(views == 0, "{views} shader unordered access views");
            for _ in 0..r.count()? {
                let slot = r.binding()? as u32;
                out.samplers.push((r.int()? as u32, slot));
            }
            ensure!(r.0.is_empty(), "{} bytes after the shader parameters", r.0.len());
            return Ok(out);
        }
        for group in 0..r.count()? {
            let name = r.text()?;
            let size = r.int()? as u32;
            let mut params = r.params()?;
            for _ in 0..r.count()? {
                let prefix = r.text()?;
                let [base, count, stride] = [r.int()? as u32, r.int()?.max(1) as u32, r.int()? as u32];
                let members = r.params()?;
                for e in 0..count {
                    params.extend(members.iter().map(|m| Param { name: format!("{prefix}[{e}].{}", m.name), offset: base + e * stride + m.offset, ..m.clone() }));
                }
            }
            if group == 0 { out.loose = params } else { out.buffers.push((name, size, params)) }
        }
        for _ in 0..r.count()? {
            let name = r.text()?;
            let [kind, index, extra] = [r.int()?, r.int()?, r.int()?];
            match kind {
                0 => {
                    let dim = i64::from(r.int()?) >> 1;
                    out.textures.push(TextureParam { name, slot: index as u32 & 0xffff, sampler: (extra >= 0).then_some(extra as u32 & 0xffff), dim });
                }
                1 => { out.slots.insert(name, index as u32 & 0xffff); }
                2 => out.resources.push((name, index as u32 & 0xffff)),
                // Unordered access view.
                3 => {}
                4 => out.samplers.push((extra as u32, index as u32)),
                other => bail!("shader resource kind {other}"),
            }
        }
        ensure!(r.0.is_empty(), "{} bytes after the shader parameters", r.0.len());
        Ok(out)
    }

    fn merge(&mut self, other: &Self) {
        self.loose.extend(other.loose.iter().cloned());
        for (name, size, params) in &other.buffers {
            match self.buffers.iter_mut().find(|b| b.0 == *name) {
                Some(b) => {
                    b.1 = b.1.max(*size);
                    b.2.extend(params.iter().cloned());
                }
                None => self.buffers.push((name.clone(), *size, params.clone())),
            }
        }
        self.slots.extend(other.slots.iter().map(|(k, v)| (k.clone(), *v)));
        self.textures.extend(other.textures.iter().cloned());
        self.samplers.extend(other.samplers.iter().copied());
        self.resources.extend(other.resources.iter().cloned());
    }
}

impl SubProgram {
    fn with(mut self, table: Parameters) -> Result<Self> {
        self.buffers = table.buffers.into_iter().map(|(name, size, params)| {
            let slot = *table.slots.get(&name).with_context(|| format!("constant buffer {name} binding"))?;
            Ok(ConstantBuffer { name, slot, size, params })
        }).collect::<Result<_>>()?;
        (self.loose, self.textures, self.samplers, self.resources) = (table.loose, table.textures, table.samplers, table.resources);
        self.stored = None;
        Ok(self)
    }

    /// The program with its parameters, which newer players store beside the
    /// bytecode.
    pub fn resolved(&self, blob: &ProgramBlob) -> Result<Self> {
        match &self.stored {
            None => Ok(self.clone()),
            Some(StoredParameters::Inline(table)) => self.clone().with((**table).clone()),
            Some(StoredParameters::Blob(index, common)) => {
                let mut table = Parameters::parse(blob.entry(*index)?).context("shader parameters")?;
                table.merge(common);
                self.clone().with(table)
            }
        }
    }
}

/// Names of a variant's keywords: indices into the shader's own table since
/// 2021.2, before that into the pass's names. 2019 separates shader-local
/// and global keywords.
fn variant_keywords(f: &Fields, names: &BTreeMap<i64, String>, table: &[Value]) -> Result<BTreeSet<String>> {
    ["m_KeywordIndices", "m_GlobalKeywordIndices", "m_LocalKeywordIndices"]
        .iter()
        .flat_map(|k| f.array(k).unwrap_or(&[]))
        .map(|k| match k {
            Value::Int(i) if !table.is_empty() => match table.get(*i as usize) {
                Some(Value::String(s)) => Ok(s.clone()),
                _ => bail!("shader keyword index {i}"),
            },
            Value::Int(i) => names.get(i).cloned().with_context(|| format!("shader name index {i}")),
            _ => bail!("invalid shader keyword index"),
        })
        .collect()
}

fn sub_program(f: &Fields, names: &BTreeMap<i64, String>, table: &[Value], common: &Parameters) -> Result<SubProgram> {
    let program = SubProgram {
        blob_index: int(f, "m_BlobIndex") as u32,
        keywords: variant_keywords(f, names, table)?,
        tier: int(f, "m_ShaderHardwareTier"),
        gpu_type: int(f, "m_GpuProgramType"),
        buffers: Vec::new(),
        loose: Vec::new(),
        textures: Vec::new(),
        samplers: Vec::new(),
        resources: Vec::new(),
        stored: None,
    };
    // A variant may declare the members of a buffer whose register lives
    // in the shared stage parameters. Resolve only the complete table.
    let mut parameters = Parameters::read(f.fields("m_Parameters").unwrap_or(f), names)?;
    parameters.merge(common);
    // ShaderLab properties and tags belong to the shader, not a particular
    // platform, pass or keyword combination. Preserve incomplete inline
    // tables until the renderer selects the variant. A selected program
    // still has to resolve every register, just like a blob-backed one.
    if parameters.buffers.iter().any(|(name, _, _)| !parameters.slots.contains_key(name)) {
        return Ok(SubProgram {
            stored: Some(StoredParameters::Inline(std::sync::Arc::new(parameters))),
            ..program
        });
    }
    program.with(parameters)
}

/// Variants of a stage. Late 2021.3 and newer players list them by hardware
/// tier, the last list serving every tier, with parameters in the blob.
fn stage_programs(stage: &Fields, names: &BTreeMap<i64, String>, table: &[Value]) -> Result<Vec<SubProgram>> {
    let common = stage.fields("m_CommonParameters")
        .map_or(Ok(Parameters::default()), |f| Parameters::read(f, names))?;
    let mut out = structs(stage, "m_SubPrograms")
        .map(|s| sub_program(s, names, table, &common))
        .collect::<Result<Vec<_>>>()?;
    let tiers = stage.array("m_PlayerSubPrograms").unwrap_or(&[]);
    let parameters = stage.array("m_ParameterBlobIndices").unwrap_or(&[]);
    if tiers.is_empty() {
        return Ok(out);
    }
    let common = std::sync::Arc::new(common);
    for (tier, (programs, parameters)) in tiers.iter().zip(parameters).enumerate() {
        let (Value::Array(programs), Value::Array(parameters)) = (programs, parameters) else { bail!("player program lists") };
        ensure!(programs.len() == parameters.len(), "player program parameters");
        for (p, index) in programs.iter().zip(parameters) {
            let (Value::Struct(p), Value::Int(index)) = (p, index) else { bail!("player program entry") };
            out.push(SubProgram {
                blob_index: int(p, "m_BlobIndex") as u32,
                keywords: variant_keywords(p, names, table)?,
                tier: if tier == 3 { 0 } else { tier as i64 + 1 },
                gpu_type: int(p, "m_GpuProgramType"),
                buffers: Vec::new(),
                loose: Vec::new(),
                textures: Vec::new(),
                samplers: Vec::new(),
                resources: Vec::new(),
                stored: Some(StoredParameters::Blob(*index as u32, common.clone())),
            });
        }
    }
    Ok(out)
}

fn blend(f: Option<&Fields>) -> BlendTarget {
    let get = |k: &str, d: f32| StateValue::read(f.and_then(|f| f.fields(k)), d);
    BlendTarget { src: get("srcBlend", 1.), dst: get("destBlend", 0.), src_alpha: get("srcBlendAlpha", 1.), dst_alpha: get("destBlendAlpha", 0.), op: get("blendOp", 0.), op_alpha: get("blendOpAlpha", 0.), mask: get("colMask", 15.) }
}

/// Resolve the same ShaderLab render queue for public queries and draw ordering.
pub(crate) fn queue_of(tag: Option<&str>, custom: i32) -> u16 {
    if custom >= 0 {
        return custom.clamp(0, 5000) as u16;
    }
    let Some(tag) = tag else { return 2000 };
    let (base, rest) = match tag.find(['+', '-']) {
        Some(i) => tag.split_at(i),
        None => (tag, ""),
    };
    let base: i32 = match base.trim().to_ascii_lowercase().as_str() {
        "background" => 1000,
        "geometry" => 2000,
        "alphatest" => 2450,
        "transparent" => 3000,
        "overlay" => 4000,
        _ => 2000,
    };
    let offset: i32 = rest.replace('+', "").trim().parse().unwrap_or(0);
    base.saturating_add(offset).clamp(0, 5000) as u16
}

impl ShaderInfo {
    pub(crate) fn queue(&self) -> i32 {
        let tag = self.sub_shaders.first().and_then(|shader| shader.tags.get("QUEUE"));
        i32::from(queue_of(tag.map(String::as_str), -1))
    }

    pub fn decode(fields: &Fields) -> Result<Self> {
        let form = fields.fields("m_ParsedForm").context("Shader.m_ParsedForm")?;
        let keyword_names = form.array("m_KeywordNames").unwrap_or(&[]);
        let mut sub_shaders = Vec::new();
        for ss in structs(form, "m_SubShaders") {
            let mut passes = Vec::new();
            for p in structs(ss, "m_Passes") {
                let mut names = BTreeMap::new();
                for n in structs(p, "m_NameIndices") {
                    if let Some(k) = n.string("first") {
                        names.insert(int(n, "second"), k.to_owned());
                    }
                }
                let st = p.fields("m_State");
                let sv = |k: &str, d: f32| StateValue::read(st.and_then(|s| s.fields(k)), d);
                let state = PassState {
                    blend: (0..8).map(|i| blend(st.and_then(|s| s.fields(&format!("rtBlend{i}"))))).collect(),
                    separate_blend: st.and_then(|s| s.bool("rtSeparateBlend")).unwrap_or(false),
                    z_test: sv("zTest", 4.),
                    z_write: sv("zWrite", 1.),
                    cull: sv("culling", 2.),
                    offset_factor: sv("offsetFactor", 0.),
                    offset_units: sv("offsetUnits", 0.),
                    alpha_to_mask: sv("alphaToMask", 0.),
                    tags: tags(st.and_then(|s| s.fields("m_Tags"))),
                };
                let stage = |k: &str| -> Result<Vec<SubProgram>> {
                    p.fields(k).map_or(Ok(Vec::new()), |prog| stage_programs(prog, &names, keyword_names))
                };
                let extra_stages = ["progGeometry", "progHull", "progDomain"].iter().any(|k| p.fields(k).is_some_and(|f| {
                    f.array("m_SubPrograms").is_some_and(|a| !a.is_empty())
                        || f.array("m_PlayerSubPrograms").is_some_and(|a| a.iter().any(|t| matches!(t, Value::Array(t) if !t.is_empty())))
                }));
                passes.push(Pass {
                    name: st.and_then(|s| s.string("m_Name")).unwrap_or("").to_owned(),
                    kind: int(p, "m_Type"),
                    state,
                    vertex: stage("progVertex")?,
                    fragment: stage("progFragment")?,
                    tags: tags(p.fields("m_Tags")),
                    extra_stages,
                    texture_name: p.string("m_TextureName").unwrap_or("").to_owned(),
                });
            }
            sub_shaders.push(SubShader { passes, tags: tags(ss.fields("m_Tags")), lod: int(ss, "m_LOD") });
        }
        let mut texture_defaults = BTreeMap::new();
        let mut properties = Vec::new();
        for p in structs(form.fields("m_PropInfo").unwrap_or(form), "m_Props") {
            let def = |i: usize| p.float(&format!("m_DefValue[{i}]")).unwrap_or(0.0) as f32;
            properties.push(Property {
                name: p.string("m_Name").unwrap_or("").to_owned(),
                description: p.string("m_Description").unwrap_or("").to_owned(),
                attributes: p.array("m_Attributes").unwrap_or(&[]).iter().filter_map(|a| match a { Value::String(s) => Some(s.clone()), _ => None }).collect(),
                ty: int(p, "m_Type"),
                flags: int(p, "m_Flags"),
                default: [def(0), def(1), def(2), def(3)],
                texture_default: p.fields("m_DefTexture").and_then(|d| d.string("m_DefaultName")).unwrap_or("").to_owned(),
                texture_dim: p.fields("m_DefTexture").map_or(2, |d| int(d, "m_TexDim")),
            });
            // SerializedPropertyType: 4 = Texture.
            if int(p, "m_Type") == 4
                && let Some(n) = p.string("m_Name")
            {
                let def = p.fields("m_DefTexture").and_then(|d| d.string("m_DefaultName")).unwrap_or("");
                texture_defaults.insert(n.to_owned(), def.to_owned());
            }
        }
        let dependencies = structs(form, "m_Dependencies")
            .filter_map(|d| Some((d.string("from")?.to_owned(), d.string("to")?.to_owned())))
            .collect();
        let keywords = match form.array("m_KeywordNames") {
            Some(names) => names.iter().filter_map(|n| match n { Value::String(s) => Some(s.clone()), _ => None }).collect(),
            None => sub_shaders
                .iter()
                .flat_map(|s: &SubShader| &s.passes)
                .flat_map(|p| p.vertex.iter().chain(&p.fragment))
                .flat_map(|s| s.keywords.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        };
        Ok(Self { name: form.string("m_Name").unwrap_or("").to_owned(), fallback: form.string("m_FallbackName").unwrap_or("").to_owned(), sub_shaders, texture_defaults, properties, dependencies, keywords })
    }
}

/// The D3D11 (platform 4) programs of a Shader. A segment is decompressed
/// when one of its programs is first read: a large shader has hundreds of
/// megabytes of variants, of which a scene uses a few.
#[derive(Default)]
pub struct ProgramBlob {
    segments: Vec<Segment>,
    /// Offset, length and segment of every program.
    table: Vec<[u32; 3]>,
}

struct Segment {
    packed: Vec<u8>,
    length: usize,
    data: std::sync::OnceLock<Vec<u8>>,
}

impl Segment {
    fn data(&self) -> Result<&[u8]> {
        if let Some(data) = self.data.get() {
            return Ok(data);
        }
        ensure!(self.length <= 256 << 20, "shader segment size");
        let mut data = Vec::new();
        data.try_reserve_exact(self.length)?;
        data.resize(self.length, 0u8);
        ensure!(lz4_flex::block::decompress_into(&self.packed, &mut data)? == self.length, "shader segment length");
        Ok(self.data.get_or_init(|| data))
    }
}

pub fn d3d11_blob(fields: &Fields) -> Result<ProgramBlob> {
    let index = fields.array("platforms").context("Shader.platforms")?.iter()
        .position(|p| matches!(p, Value::Int(4))).context("shader has no D3D11 programs")?;
    let table = |key: &str| fields.array(key).and_then(|a| a.get(index)).context("missing shader blob table");
    let offsets = table("offsets")?;
    let segmented = matches!(offsets, Value::Array(_));
    fn entries(v: &Value, segmented: bool) -> Result<&[Value]> { match v {
        Value::Array(items) if segmented => Ok(items.as_slice()),
        Value::Int(_) if !segmented => Ok(std::slice::from_ref(v)),
        _ => bail!("mixed shader blob layouts"),
    }}
    let offsets = entries(offsets, segmented)?;
    let lengths = entries(table("decompressedLengths")?, segmented)?;
    let compressed = entries(table("compressedLengths")?, segmented)?;
    ensure!(!offsets.is_empty() && offsets.len() == lengths.len() && offsets.len() == compressed.len(), "shader segment counts");
    let Some(Value::Bytes(blob)) = fields.get("compressedBlob") else { bail!("Shader.compressedBlob") };
    let size = |v: &Value| match v {
        Value::Int(n) => usize::try_from(*n).context("shader blob extent"),
        _ => bail!("shader blob extent"),
    };
    let segments = (0..lengths.len()).map(|i| {
        let start = size(&offsets[i])?;
        let end = start.checked_add(size(&compressed[i])?).context("shader segment extent")?;
        Ok(Segment { packed: blob.get(start..end).context("shader blob range")?.to_vec(), length: size(&lengths[i])?, data: Default::default() })
    }).collect::<Result<Vec<_>>>()?;
    // Since 2019.3 the table names a segment and an offset within it.
    let first = segments[0].data()?;
    let width = if segmented { 12 } else { 8 };
    let count = u32::from_le_bytes(first.get(..4).context("short shader header")?.try_into()?) as usize;
    let rows = first.get(4..).and_then(|r| r.get(..count.checked_mul(width)?)).context("truncated shader table")?;
    let table = rows.chunks_exact(width).map(|r| {
        let word = |i: usize| r.get(i * 4..i * 4 + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
        let row = [word(0), word(1), word(2)];
        let region = segments.get(row[2] as usize).context("invalid shader segment")?;
        ensure!(row[0] as usize + row[1] as usize <= region.length, "shader crosses segment");
        Ok(row)
    }).collect::<Result<Vec<_>>>()?;
    Ok(ProgramBlob { segments, table })
}

impl ProgramBlob {
    /// One program or, since 2021.3, one program's parameter table.
    pub fn entry(&self, index: u32) -> Result<&[u8]> {
        let &[offset, length, segment] = self.table.get(index as usize).with_context(|| format!("shader program {index} of {}", self.table.len()))?;
        self.segments[segment as usize].data()?.get(offset as usize..(offset + length) as usize).context("shader program range")
    }
}

/// The DXBC container of program `index`.
pub fn program(blob: &ProgramBlob, index: u32) -> Result<&[u8]> {
    let entry = blob.entry(index)?;
    let start = entry.windows(4).position(|w| w == b"DXBC").context("shader program without DXBC")?;
    let size = u32::from_le_bytes(entry.get(start + 24..start + 28).context("DXBC size")?.try_into()?) as usize;
    entry.get(start..start + size).context("DXBC extends past its program")
}

/// The variant for enabled `keywords`: the one matching the most enabled
/// keywords, then with the fewest keywords not enabled (a `multi_compile`
/// without an empty option always carries one), then the first listed.
/// An exact match wins by construction.
pub fn select<'a>(variants: &'a [SubProgram], keywords: &BTreeSet<String>) -> Option<&'a SubProgram> {
    let tiered: Vec<&SubProgram> = variants.iter().filter(|v| v.tier == 0 || v.tier == 1).collect();
    let pool = if tiered.is_empty() { variants.iter().collect() } else { tiered };
    let mut best: Option<(&SubProgram, (usize, std::cmp::Reverse<usize>))> = None;
    for v in pool {
        let matched = v.keywords.intersection(keywords).count();
        let score = (matched, std::cmp::Reverse(v.keywords.len() - matched));
        if best.as_ref().is_none_or(|(_, b)| score > *b) {
            best = Some((v, score));
        }
    }
    best.map(|(v, _)| v)
}

/// Texture parameters paired with the `t#` registers a program declares.
/// Player shaders store the register; some built-in resource shaders
/// number textures by parameter order, which then pairs in register order.
pub fn resolve_textures<'a>(sub: &'a SubProgram, declared: &[u32]) -> Result<Vec<(&'a TextureParam, u32)>> {
    // A parameter the program never samples has no register to bind.
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    if sub.textures.iter().all(|t| declared.contains(&t.slot)) {
        return Ok(sub.textures.iter().map(|t| (t, t.slot)).collect());
    }
    ensure!(sub.textures.len() == declared.len(), "shader textures {:?} do not match declared registers {declared:?}", sub.textures.iter().map(|t| (&t.name, t.slot)).collect::<Vec<_>>());
    let mut params: Vec<&TextureParam> = sub.textures.iter().collect();
    params.sort_by_key(|t| t.slot);
    let mut regs = declared.to_vec();
    regs.sort_unstable();
    Ok(params.into_iter().zip(regs).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_of_6000_6_and_6000_7_parameter_entries() -> Result<()> {
        let text = |out: &mut Vec<u8>, s: &str| {
            out.extend((s.len() as i32).to_le_bytes());
            out.extend(s.as_bytes());
            out.resize(out.len().next_multiple_of(4), 0);
        };
        let ints = |out: &mut Vec<u8>, v: &[i32]| out.extend(v.iter().flat_map(|v| v.to_le_bytes()));
        for (version, head) in [(202_605_290, &[2, 0, 0, 0, 0, 0][..]), (202_606_220, &[0, 1])] {
            let mut b = Vec::new();
            ints(&mut b, &[version]);
            ints(&mut b, head);
            text(&mut b, "$Globals");
            ints(&mut b, &[64, 1]);
            text(&mut b, "_Eye");
            ints(&mut b, &[0x1_0001, 8, 48, 1]);
            text(&mut b, "_VP");
            ints(&mut b, &[4, 0, 16, 0, 1]);
            text(&mut b, "_MainTex");
            ints(&mut b, &[0, 3, 0, -1, 8, 0, 1]);
            text(&mut b, "$Globals");
            ints(&mut b, &[0, 2, 0, 1, 0, 5, 341]);
            let p = Parameters::parse(&b)?;
            assert!(p.loose.is_empty());
            assert_eq!(p.slots["$Globals"], 2);
            let (name, size, params) = &p.buffers[0];
            assert_eq!((name.as_str(), *size), ("$Globals", 64));
            assert_eq!(params[0], Param { name: "_Eye".into(), offset: 48, array: 8, ty: 1, kind: ParamKind::Vector { dim: 1 } });
            assert_eq!(params[1], Param { name: "_VP".into(), offset: 16, array: 0, ty: 0, kind: ParamKind::Matrix { rows: 4 } });
            assert_eq!(p.textures, [TextureParam { name: "_MainTex".into(), slot: 3, sampler: None, dim: 4 }]);
            assert_eq!(p.samplers, [(341, 5)]);
        }
        Ok(())
    }

    #[test]
    fn variant_buffer_uses_shared_stage_register_after_merging() -> Result<()> {
        let names = BTreeMap::from([(1, "PerDraw".into()), (2, "Color".into())]);
        let array = |v| Value::Array(vec![Value::Struct(Fields(v))]);
        let cb = array(vec![
            ("m_NameIndex".into(), Value::Int(1)),
            ("m_Size".into(), Value::Int(64)),
            ("m_VectorParams".into(), array(vec![
                ("m_NameIndex".into(), Value::Int(2)),
                ("m_Index".into(), Value::Int(16)),
            ])),
        ]);
        let mut stage = Fields(vec![("m_SubPrograms".into(), array(vec![
            ("m_Parameters".into(), Value::Struct(Fields(vec![("m_ConstantBuffers".into(), cb)]))),
        ]))]);
        let pass = array(vec![
            ("m_NameIndices".into(), Value::Array(names.iter().map(|(i, n): (&i64, &String)| {
                Value::Struct(Fields(vec![
                    ("first".into(), Value::String(n.clone())),
                    ("second".into(), Value::Int(*i)),
                ]))
            }).collect())),
            ("progVertex".into(), Value::Struct(stage.clone())),
        ]);
        let form = Fields(vec![
            ("m_SubShaders".into(), array(vec![("m_Passes".into(), pass)])),
            ("m_Props".into(), array(vec![
                ("m_Name".into(), Value::String("_Tint".into())),
                ("m_DefValue[0]".into(), Value::Float(0.75)),
            ])),
        ]);
        let shader = ShaderInfo::decode(&Fields(vec![("m_ParsedForm".into(), Value::Struct(form))]))?;
        assert_eq!(shader.properties[0].name, "_Tint");
        assert_eq!(shader.properties[0].default[0], 0.75);
        let incomplete = &shader.sub_shaders[0].passes[0].vertex[0];
        let err = incomplete.resolved(&ProgramBlob::default()).unwrap_err();
        assert!(err.to_string().contains("constant buffer PerDraw binding"));
        let binding = array(vec![
            ("m_NameIndex".into(), Value::Int(1)),
            ("m_Index".into(), Value::Int(0x0401_0006)),
        ]);
        stage.0.push(("m_CommonParameters".into(), Value::Struct(Fields(vec![
            ("m_ConstantBufferBindings".into(), binding),
        ]))));
        let programs = stage_programs(&stage, &names, &[])?;
        let b = &programs[0].buffers[0];
        assert_eq!((b.name.as_str(), b.slot, b.size), ("PerDraw", 6, 64));
        assert_eq!(b.params.len(), 1);
        assert_eq!((b.params[0].name.as_str(), b.params[0].offset), ("Color", 16));
        Ok(())
    }

    #[test]
    fn local_and_global_indices_select_the_same_variant_as_flat_indices() -> Result<()> {
        let names = BTreeMap::from([(1,"SUN".into()),(2,"CLOUDS".into())]);
        let flat = Fields(vec![("m_KeywordIndices".into(),Value::Array(vec![Value::Int(1),Value::Int(2)]))]);
        let split = Fields(vec![
            ("m_GlobalKeywordIndices".into(),Value::Array(vec![Value::Int(1)])),
            ("m_LocalKeywordIndices".into(),Value::Array(vec![Value::Int(2)])),
        ]);
        let candidates = [variant(1,&["SUN"]),variant(2,&["SUN","CLOUDS"])];
        for f in [flat,split] {
            let keys=sub_program(&f,&names,&[], &Parameters::default())?.keywords;
            assert_eq!(select(&candidates,&keys).unwrap().blob_index,2);
        }
        Ok(())
    }

    #[test]
    fn program_lookup_handles_legacy_and_segment_relative_offsets() -> Result<()> {
        // Header-only containers exercise lookup, not bytecode translation.
        let container=|id:u8| {
            let mut c=vec![id;32];
            c[..4].copy_from_slice(b"DXBC");
            c[24..28].copy_from_slice(&32u32.to_le_bytes());
            c
        };
        let fields=|blocks:&[Vec<u8>],split:bool| {
            let mut bytes=Vec::new();
            let mut table=[Vec::new(),Vec::new(),Vec::new()];
            for block in blocks {
                let compressed=lz4_flex::block::compress(block);
                table[0].push(Value::Int(bytes.len() as i64));
                table[1].push(Value::Int(compressed.len() as i64));
                table[2].push(Value::Int(block.len() as i64));
                bytes.extend(compressed);
            }
            let mut f=Fields(vec![("compressedBlob".into(),Value::Bytes(bytes)),("platforms".into(),Value::Array(vec![Value::Int(4)]))]);
            for (name,mut column) in ["offsets","compressedLengths","decompressedLengths"].into_iter().zip(table) {
                let v=if split { Value::Array(column) } else { column.remove(0) };
                f.0.push((name.into(),Value::Array(vec![v])));
            }
            f
        };
        let words=|v:&[u32]| v.iter().flat_map(|n|n.to_le_bytes()).collect::<Vec<_>>();
        let legacy=[words(&[2,20,32,52,32]),container(1),container(2)].concat();
        let flat=d3d11_blob(&fields(&[legacy],false))?;
        let second=[vec![0;7],container(2)].concat();
        let first=[words(&[2,28,32,0,7,32,1]),container(1)].concat();
        let split=d3d11_blob(&fields(&[first,second],true))?;
        for i in 0..2 {
            assert_eq!(program(&flat,i)?, container(i as u8+1));
            assert_eq!(program(&flat,i)?, program(&split,i)?);
        }
        for entry in [[1,0,32,2], [1,1,32,1], [2,0,32,1]] {
            assert!(d3d11_blob(&fields(&[words(&entry),container(1)],true)).is_err());
        }
        Ok(())
    }

    fn variant(index: u32, keywords: &[&str]) -> SubProgram {
        SubProgram { blob_index: index, keywords: keywords.iter().map(|k| (*k).to_owned()).collect(), tier: 0, gpu_type: 0, buffers: Vec::new(), loose: Vec::new(), textures: Vec::new(), samplers: Vec::new(), resources: Vec::new(), stored: None }
    }

    fn set(keywords: &[&str]) -> BTreeSet<String> {
        keywords.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn select_prefers_exact_then_most_matched_then_fewest_extra() {
        let variants = [variant(0, &["DIRECTIONAL", "LOD_FADE_PERCENTAGE", "GEOM_TYPE_BRANCH"]), variant(1, &["DIRECTIONAL", "LOD_FADE_PERCENTAGE", "GEOM_TYPE_FROND"]), variant(2, &["DIRECTIONAL", "LOD_FADE_CROSSFADE", "GEOM_TYPE_FROND"])];
        // A multi_compile without an empty option: neither LOD keyword on.
        assert_eq!(select(&variants, &set(&["DIRECTIONAL", "GEOM_TYPE_FROND"])).unwrap().blob_index, 1);
        assert_eq!(select(&variants, &set(&["DIRECTIONAL", "GEOM_TYPE_FROND", "LOD_FADE_CROSSFADE"])).unwrap().blob_index, 2);
        let plain = [variant(0, &[]), variant(1, &["_NORMALMAP"]), variant(2, &["_NORMALMAP", "_EMISSION"])];
        assert_eq!(select(&plain, &set(&["_NORMALMAP", "DIRECTIONAL"])).unwrap().blob_index, 1);
        assert_eq!(select(&plain, &set(&["DIRECTIONAL"])).unwrap().blob_index, 0);
    }
}
