// SPDX-License-Identifier: MPL-2.0
//! Program draws: geometry drawn by client-supplied shader programs (WGSL
//! translated from original bytecode) instead of the PBR material model.
//! The immutable part (stages, vertex streams, indices, binding layout)
//! is an uploaded package asset; constant data, textures, samplers and
//! fixed-function state are per entity and replaceable (`set_program`).
//!
//! The package is a GLB container: its JSON carries
//! `extras.crysirror_program` ([`ProgramPackage`]) and the BIN chunk the
//! vertex and index data it addresses by byte range.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
pub mod cube;
pub mod volume;

/// Vertex attribute format of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeFormat {
    Float32x1,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32x4,
    Sint32x4,
    Unorm8x4,
}

impl AttributeFormat {
    pub fn size(self) -> u32 {
        match self {
            Self::Float32x1 => 4,
            Self::Float32x2 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 | Self::Uint32x4 | Self::Sint32x4 => 16,
            Self::Unorm8x4 => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribute {
    pub location: u32,
    pub format: AttributeFormat,
    pub offset: u32,
}

/// One vertex buffer: `stride` bytes per vertex from `bytes` of the BIN chunk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VertexStream {
    pub stride: u32,
    pub attributes: Vec<Attribute>,
    /// Byte range in the BIN chunk.
    pub bytes: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureKind {
    D1,
    D2,
    D2Array,
    D3,
    Cube,
    CubeArray,
    D2Multisampled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureSample {
    Float,
    Sint,
    Uint,
    Depth,
}

/// A binding a program stage declares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BindingLayout {
    /// Constant buffer of `size` 16-byte registers.
    Uniform { group: u32, binding: u32, size: u32 },
    Texture { group: u32, binding: u32, dim: TextureKind, sample: TextureSample },
    /// Read-only storage buffer of 32-bit words.
    Storage { group: u32, binding: u32 },
    Sampler { group: u32, binding: u32, comparison: bool },
}

impl BindingLayout {
    pub fn slot(&self) -> (u32, u32) {
        match *self {
            Self::Uniform { group, binding, .. } | Self::Texture { group, binding, .. } | Self::Storage { group, binding } | Self::Sampler { group, binding, .. } => (group, binding),
        }
    }
}

/// The immutable part of a program draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramPackage {
    /// WGSL of the vertex stage (entry `vs_main`).
    pub vertex: String,
    /// WGSL of the fragment stage (entry `fs_main`); vertex group 0,
    /// fragment group 1.
    pub fragment: String,
    pub streams: Vec<VertexStream>,
    /// u32 index data byte range, or none for non-indexed draws.
    pub indices: Option<[u32; 2]>,
    pub vertex_count: u32,
    pub bindings: Vec<BindingLayout>,
    /// Vertex deformation before the vertex stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<ProgramSkin>,
}

/// Blend shapes and linear blend skinning applied to Float32x4 streams
/// (stride 16, one attribute at offset 0) before the vertex stage, the way
/// engines deform meshes ahead of their vertex programs: active blend
/// shapes add their deltas, then each vertex becomes
/// `Σ weight · palette[joint] · v` (positions with w = 1, normals and
/// tangent directions with w = 0; tangent w is kept).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSkin {
    /// Indices of the deformed streams in `streams`.
    pub positions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normals: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangents: Option<u32>,
    /// Per vertex: four u32 joint indices, then (`weights`) four f32
    /// weights; empty ranges for blend shapes only.
    pub joints: [u32; 2],
    pub weights: [u32; 2],
    /// Blend shape delta ranges, each of [`MORPH_DELTA_BYTES`] records:
    /// vertex index (u32), position, normal and tangent deltas (3 × f32 each).
    #[serde(default)]
    pub morphs: Vec<[u32; 2]>,
}

/// Bytes of one blend shape delta record.
pub const MORPH_DELTA_BYTES: u32 = 40;

/// The per-frame deformation of a skinned program draw.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinPose {
    /// Column-major joint matrices (into the draw's object space).
    pub palette: Vec<[f32; 16]>,
    /// Active blend shapes: (index in `ProgramSkin::morphs`, weight).
    #[serde(default)]
    pub morphs: Vec<(u32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compare {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Factor {
    Zero,
    One,
    Src,
    OneMinusSrc,
    SrcAlpha,
    OneMinusSrcAlpha,
    Dst,
    OneMinusDst,
    DstAlpha,
    OneMinusDstAlpha,
    SrcAlphaSaturated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendOp {
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendComponent {
    pub src: Factor,
    pub dst: Factor,
    pub op: BlendOp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cull {
    None,
    Front,
    Back,
}

/// Fixed-function state of a program draw.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramState {
    /// Color and alpha blending; none writes the fragment unblended.
    pub blend: Option<[BlendComponent; 2]>,
    /// RGBA write mask bits (1 = R ... 8 = A).
    pub write_mask: u8,
    pub depth_compare: Compare,
    pub depth_write: bool,
    pub cull: Cull,
    pub depth_bias: i32,
    pub depth_bias_slope: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Address {
    Repeat,
    Clamp,
    Mirror,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplerSpec {
    pub group: u32,
    pub binding: u32,
    pub mag: Filter,
    pub min: Filter,
    pub mip: Filter,
    pub address: [Address; 3],
    pub compare: Option<Compare>,
    pub anisotropy: u16,
}

/// Constant data of one uniform binding (16-byte registers as u32 words).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniformData {
    pub group: u32,
    pub binding: u32,
    pub words: Vec<u32>,
}

/// A texture binding: a client image asset, a frame texture of the
/// renderer (`scene`), or a 1×1 texel (`fallback`, linear RGBA) when the
/// original references none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureData {
    pub group: u32,
    pub binding: u32,
    pub image: Option<String>,
    #[serde(default)]
    pub srgb: bool,
    pub fallback: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneTexture>,
    /// Store the image's bottom row first (texture coordinate v = 0 at the
    /// image bottom, as Unity's Direct3D textures are laid out).
    #[serde(default)]
    pub bottom_up: bool,
}

/// Frame textures a program may sample. `Color` and `ReversedDepth` carry
/// this frame's values only for draws after the opaque stage (queue > 2500;
/// opaque draws get `fallback`); `ShadowMask` is bound for every draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneTexture {
    /// The opaque HDR color before the transparent stage (linear).
    Color,
    /// The opaque depth, reversed (near 1, far 0) in the red channel and
    /// bottom row first, as Direct3D-convention programs read a camera
    /// depth render texture by clip-space screen position. (`Color` keeps
    /// the top row first, as a copy of the presented target.)
    ReversedDepth,
    /// Primary opaque color encoded for the original UC1 LogLuv consumer.
    PrimaryLogLuv,
    /// Positive eye-space perspective W in alpha, at the primary depth
    /// sample positions used by the original UC1 water receiver.
    CameraDepthAlpha,
    /// Current opaque camera depth in the original A/R/G D24 byte
    /// representation. UC1 volumetric particles decode A first, not
    /// the metric alpha or reversed-red read by other native materials.
    NativePackedDepth,
    /// This frame's actual mirrored opaque-scene color, not primary color.
    PlanarColor,
    /// The original UC1 packed sun depth atlas, sampled by a comparison
    /// sampler. This is not the screen-sized shadow visibility below.
    NativeSunAtlasDepth,
    /// Four RGBA32F transforms produced with the same native sun atlas.
    NativeSunAtlasLookup,
    /// Sun shadow visibility (1 lit, 0 shadowed, the light's shadow
    /// strength applied) of the opaque depth in red, bottom row first: a
    /// screen-space shadow mask addressed by clip-space screen position.
    ShadowMask,
}

/// The per-entity part of a program draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSpec {
    /// Client asset of the [`ProgramPackage`] container.
    pub package: String,
    pub uniforms: Vec<UniformData>,
    pub textures: Vec<TextureData>,
    pub samplers: Vec<SamplerSpec>,
    pub state: ProgramState,
    /// Render queue: up to 2500 in the opaque stage, then in order in the
    /// transparent stage.
    pub queue: u16,
    /// Deformation of a package with a [`ProgramSkin`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<SkinPose>,
    /// Buffers whose data other draws read too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<SharedData>,
}

/// A uniform or storage binding that reads a block the client set with
/// `set_program_block`; it reads zeros past the block's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedData {
    pub group: u32,
    pub binding: u32,
    pub block: u32,
}

/// Words of one shared block, and shared blocks of one client.
pub const MAX_BLOCK_WORDS: usize = 1 << 18;
pub const MAX_BLOCKS_PER_CLIENT: usize = 1024;

fn asset_path(p: &str) -> Result<()> {
    ensure!(!p.is_empty() && p.len() <= 4096 && !p.starts_with('/') && !p.contains("..") && !p.contains('\\'), "invalid program asset reference");
    Ok(())
}

impl ProgramSpec {
    /// The constant blocks to send with `set_program_uniforms` when `next`
    /// differs from `self` only in uniform words; `None` when anything
    /// else (including a block's binding or size) changed.
    pub fn uniform_delta(&self, next: &Self) -> Option<Vec<(u32, Vec<u32>)>> {
        let Self { package, uniforms, textures, samplers, state, queue, skin, shared } = self;
        if package != &next.package || textures != &next.textures || samplers != &next.samplers
            || state != &next.state || queue != &next.queue || skin != &next.skin
            || shared != &next.shared
            || uniforms.len() != next.uniforms.len()
        {
            return None;
        }
        let mut blocks = Vec::new();
        for (index, (a, b)) in uniforms.iter().zip(&next.uniforms).enumerate() {
            if a.group != b.group || a.binding != b.binding || a.words.len() != b.words.len() {
                return None;
            }
            if a.words != b.words {
                blocks.push((index as u32, b.words.clone()));
            }
        }
        Some(blocks)
    }

    pub fn validate(&self) -> Result<()> {
        asset_path(&self.package)?;
        ensure!(self.uniforms.len() <= 32 && self.textures.len() <= 64 && self.samplers.len() <= 32, "program binding count");
        for u in &self.uniforms {
            ensure!(u.group < 2 && u.binding < 32 && u.words.len() <= 4096 * 4 && u.words.len() % 4 == 0, "program uniform data");
        }
        for t in &self.textures {
            ensure!(t.group < 2 && t.fallback.iter().all(|v| v.is_finite()), "program texture binding");
            if let Some(i) = &t.image {
                asset_path(i)?;
            }
        }
        for s in &self.samplers {
            ensure!(s.group < 2 && (1..=16).contains(&s.anisotropy.max(1)), "program sampler");
        }
        ensure!(self.shared.len() <= 64 && self.shared.iter().all(|s| s.group < 2), "program shared data");
        ensure!(self.state.depth_bias_slope.is_finite(), "program depth bias");
        if let Some(k) = &self.skin {
            ensure!(k.palette.len() <= 4096 && k.morphs.len() <= 4096, "program skin size");
            ensure!(k.palette.iter().flatten().all(|v| v.is_finite()) && k.morphs.iter().all(|(_, w)| w.is_finite()), "program skin values");
        }
        Ok(())
    }
}

/// A material's authored sky variants use different camera constants
/// and must be routed to separate color targets. Existing ordinary
/// program assets omit the field and retain their earlier behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgramTarget {
    #[default]
    Scene,
    PrimarySky,
    PlanarSky,
}

/// A [`ProgramPackage`] as a GLB container: JSON `extras.crysirror_program`
/// and the vertex/index bytes as its BIN chunk.
pub fn encode_package(package: &ProgramPackage, bin: &[u8]) -> Result<Vec<u8>> {
    encode_target_package(package,bin,ProgramTarget::Scene)
}

pub fn encode_target_package(package:&ProgramPackage,bin:&[u8],target:ProgramTarget)->Result<Vec<u8>> {
    let mut extras=serde_json::json!({"crysirror_program":package});
    if target!=ProgramTarget::Scene {
        extras["crysirror_program_target"]=serde_json::to_value(target)?;
    }
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program package"},
        "buffers": [{"byteLength": bin.len()}],
        "extras": extras,
    }),bin)
}

/// Read a [`encode_package`] container, validating its ranges.
pub fn decode_package(bytes: &[u8]) -> Result<(ProgramPackage, &[u8])> {
    let (package,bin,_)=decode_target_package(bytes)?;
    Ok((package,bin))
}

pub fn decode_target_package(bytes:&[u8])->Result<(ProgramPackage,&[u8],ProgramTarget)> {
    let (value, bin) = read_glb(bytes)?;
    let target=value.pointer("/extras/crysirror_program_target")
        .map(ProgramTarget::deserialize).transpose()?.unwrap_or_default();
    let Some(p) = value.get("extras").and_then(|e| e.get("crysirror_program")) else { bail!("GLB without a program package") };
    let package: ProgramPackage = serde_json::from_value(p.clone())?;
    let inside = |r: [u32; 2]| r[0] <= r[1] && (r[1] as usize) <= bin.len();
    ensure!(package.streams.iter().all(|s| inside(s.bytes) && s.stride > 0 && s.attributes.iter().all(|a| a.offset + a.format.size() <= s.stride)), "program vertex streams");
    ensure!(package.indices.is_none_or(|r| inside(r) && (r[1] - r[0]) % 4 == 0), "program indices");
    ensure!(package.vertex.len() <= 4 << 20 && package.fragment.len() <= 4 << 20, "program source size");
    if let Some(k) = &package.skin {
        let n = package.vertex_count;
        let deformable = |i: u32| package.streams.get(i as usize).is_some_and(|s| s.stride == 16 && s.bytes[1] - s.bytes[0] == n * 16 && s.attributes.len() == 1 && s.attributes[0].offset == 0 && s.attributes[0].format == AttributeFormat::Float32x4);
        ensure!(deformable(k.positions) && k.normals.is_none_or(deformable) && k.tangents.is_none_or(deformable), "program skin streams");
        let skinned = k.joints[1] > k.joints[0];
        ensure!(inside(k.joints) && inside(k.weights) && (!skinned || (k.joints[1] - k.joints[0] == n * 16 && k.weights[1] - k.weights[0] == n * 16)), "program skin influences");
        ensure!(k.morphs.len() <= 4096 && k.morphs.iter().all(|&r| inside(r) && (r[1] - r[0]) % MORPH_DELTA_BYTES == 0), "program blend shapes");
    }
    Ok((package, bin, target))
}

/// A program texture as a GLB container whose BIN chunk is one encoded
/// image (PNG). Generated model assets carry it, so the image is not kept
/// as a decoded upload.
pub fn encode_texture(png: &[u8]) -> Result<Vec<u8>> {
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": png.len()}],
        "extras": {"crysirror_texture": {"encoding": "png"}},
    }), png)
}

/// The encoded image of an [`encode_texture`] container.
pub fn decode_texture(bytes: &[u8]) -> Result<&[u8]> {
    let (value, bin) = read_glb(bytes)?;
    ensure!(value.get("extras").and_then(|e| e.get("crysirror_texture")).is_some(), "GLB without a program texture");
    let len = value.pointer("/buffers/0/byteLength").and_then(serde_json::Value::as_u64).context("program texture length")? as usize;
    bin.get(..len).context("program texture bytes")
}

/// Host-only transport for pixels that must be uploaded as RGBA. Lossless
/// LZ4 avoids PNG filtering/deflate on both sides of the renderer boundary.
pub fn encode_rgba_texture(surface: &crysirror_image::ImageSurface) -> Result<Vec<u8>> {
    encode_rgba_texture_pixels(surface.width, surface.height, &surface.rgba)
}

/// Encode directly from an existing pixel allocation. A shared render
/// texture or cached asset need not be copied into an owned ImageSurface.
pub fn encode_rgba_texture_pixels(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let len = rgba_texture_len(width, height)?;
    ensure!(rgba.len() == len, "program texture RGBA length");
    let payload = lz4_flex::block::compress(rgba);
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": payload.len()}],
        "extras": {"crysirror_texture": {
            "encoding": "rgba8-lz4", "width": width, "height": height,
        }},
    }), &payload)
}

/// Frequently rewritten, single-level render targets. The exact authored
/// mip policy must survive transport without recompressing each frame.
pub fn encode_rgba_base_level(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    ensure!(rgba.len() == rgba_texture_len(width, height)?, "program texture RGBA length");
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": rgba.len()}],
        "extras": {"crysirror_texture": {
            "encoding": "rgba8-base", "width": width, "height": height,
        }},
    }), rgba)
}

/// Keep the original bottom-up BC base level as the program texture backing.
/// This is *not* native BC sampling: the renderer still receives the exact
/// top-down RGBA8 surface, then applies its usual sRGB and mip rules.
pub fn encode_bc_rgba_texture(width: u32, height: u32, format: BcFormat, blocks: &[u8]) -> Result<Vec<u8>> {
    bc_rgba_len(width, height, format, blocks)?;
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": blocks.len()}],
        "extras": {"crysirror_texture": {
            "encoding": "bc-base-to-rgba8", "format": format, "width": width, "height": height,
        }},
    }), blocks)
}

fn bc_rgba_len(width: u32, height: u32, format: BcFormat, blocks: &[u8]) -> Result<()> {
    crysirror_image::rgba_len(width, height)?;
    if width.is_multiple_of(4) && height.is_multiple_of(4) && format != BcFormat::Bc7 {
        ensure!(width <= 8192 && height <= 8192, "DDS dimensions");
    }
    ensure!(blocks.len() == format.level_bytes(width, height), "program texture BC level length");
    Ok(())
}

fn rgba_texture_len(width: u32, height: u32) -> Result<usize> {
    ensure!(width > 0 && height > 0, "empty program texture");
    let len = u64::from(width).checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4)).context("program texture extent overflow")?;
    ensure!(len <= 256 * 1024 * 1024, "program texture exceeds 256 MiB decoded");
    Ok(len as usize)
}

/// Decode both old PNG renders and the internal compressed RGBA transport.
pub fn decode_texture_surface(bytes: &[u8]) -> Result<crysirror_image::ImageSurface> {
    Ok(decode_texture_with_mips(bytes)?.0)
}

/// Return the surface and whether the consumer should generate mip levels.
pub fn decode_texture_with_mips(bytes: &[u8]) -> Result<(crysirror_image::ImageSurface, bool)> {
    let (value, bin) = read_glb(bytes)?;
    let spec = value.pointer("/extras/crysirror_texture").context("GLB without a program texture")?;
    let len = value.pointer("/buffers/0/byteLength").and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok()).context("program texture length")?;
    let payload = bin.get(..len).context("program texture bytes")?;
    let extent = |key| spec.get(key).and_then(serde_json::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok()).context("program texture extent");
    let surface = match spec.get("encoding").and_then(serde_json::Value::as_str) {
        None | Some("png") => crysirror_image::decode_standard(payload),
        Some("bc-base-to-rgba8") => {
            let (width, height) = (extent("width")?, extent("height")?);
            let format = BcFormat::deserialize(spec.get("format").context("program BC texture format")?)?;
            bc_rgba_len(width, height, format, payload)?;
            let mut surface = format.legacy_base(width, height, payload)?;
            surface.flip_rows()?;
            Ok(surface)
        }
        Some("rgba8-base") => {
            let width = extent("width")?;
            let height = extent("height")?;
            ensure!(payload.len() == rgba_texture_len(width, height)?, "program texture RGBA length");
            return Ok((crysirror_image::ImageSurface { width, height, rgba: payload.to_vec() }, false));
        }
        Some("rgba8-lz4") => {
            let width = extent("width")?;
            let height = extent("height")?;
            let len = rgba_texture_len(width, height)?;
            let mut rgba = vec![0; len];
            ensure!(lz4_flex::block::decompress_into(payload, &mut rgba)? == len, "program texture RGBA length");
            Ok(crysirror_image::ImageSurface { width, height, rgba })
        }
        Some(_) => anyhow::bail!("unsupported program texture encoding"),
    }?;
    Ok((surface, true))
}

#[test]
fn dynamic_base_texture_keeps_bytes_and_skips_mip_generation() -> Result<()> {
    let raw: Vec<_> = (0..24).collect();
    let bytes = encode_rgba_base_level(3, 2, &raw)?;
    let (surface, generate) = decode_texture_with_mips(&bytes)?;
    assert!(!generate);
    assert_eq!((surface.width, surface.height, surface.rgba), (3, 2, raw.clone()));
    assert!(decode_texture_with_mips(&encode_rgba_texture_pixels(3, 2, &raw)?)?.1);
    assert!(encode_rgba_base_level(3, 2, &raw[..23]).is_err());
    assert!(decode_texture_with_mips(&bytes[..bytes.len() - 4]).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn program_rgba_transport_preserves_every_byte_and_bounds_decode() -> Result<()> {
    let rgba: Vec<_> = (0..4 * 23 * 17).map(|i| (i * 17 + i / 19) as u8).collect();
    let original = crysirror_image::ImageSurface { width: 23, height: 17, rgba };
    let packed = encode_rgba_texture(&original)?;
    assert_eq!(packed, encode_rgba_texture_pixels(original.width, original.height, &original.rgba)?);
    assert!(encode_rgba_texture_pixels(0, original.height, &original.rgba).is_err());
    assert!(encode_rgba_texture_pixels(original.width, original.height, &original.rgba[1..]).is_err());
    let decoded = decode_texture_surface(&packed)?;
    assert_eq!((decoded.width, decoded.height), (23, 17));
    assert_eq!(decoded.rgba, original.rgba);
    let png = crysirror_image::encode_png(&original)?;
    assert_eq!(decode_texture_surface(&encode_texture(&png)?)?.rgba, original.rgba);
    let bogus = glb(serde_json::json!({
        "buffers": [{"byteLength": 1}],
        "extras": {"crysirror_texture": {"encoding":"rgba8-lz4","width":4294967295u64,"height":4294967295u64}},
    }), &[0])?;
    assert!(decode_texture_surface(&bogus).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn program_bc_rgba_transport_preserves_legacy_dxt_alpha_and_orientation() -> Result<()> {
    // A block of four different rows: interpolated green/red, then both
    // endpoints. DXT5 uses a non-opaque alpha endpoint and independent indices.
    let color = [0xe0, 0x07, 0x00, 0xf8, 0, 0x55, 0xaa, 0xff];
    let dxt5 = [vec![201, 17, 0x80, 0x5a, 0xaa, 0x89, 0xcd, 0xef], color.to_vec()].concat();
    for (kind, format, block) in [
        (crysirror_image::block_compressed::Block::Bc1, BcFormat::Bc1, color.as_slice()),
        (crysirror_image::block_compressed::Block::Bc3, BcFormat::Bc3, dxt5.as_slice()),
        (crysirror_image::block_compressed::Block::Bc7, BcFormat::Bc7, &[0x40, 0x09, 0xf3, 0x23, 0xab, 0x22, 0x0b, 0xde, 0x23, 0x46, 0x89, 0x1a, 0x01, 0xcd, 0xab, 0x62]),
    ] {
        for (width, height) in [(4, 8), (3, 7)] {
            let blocks = block.repeat(2);
            let packed = encode_bc_rgba_texture(width, height, format, &blocks)?;
            assert!(decode_bc_texture(&packed)?.is_none(), "not a native BC route");
            let actual = decode_texture_surface(&packed)?;
            let rgba = if width == 4 && format != BcFormat::Bc7 {
                crysirror_image::decode_dxt_level(kind, width, height, &blocks)?.rgba
            } else {
                crysirror_image::block_compressed::decode(kind, width, height, &blocks)?.rgba
            };
            let expected: Vec<_> = rgba.chunks_exact(width as usize * 4).rev().flatten().copied().collect();
            assert_eq!((actual.width, actual.height), (width, height));
            assert_eq!(actual.rgba, expected);
            let old = encode_rgba_texture_pixels(width, height, &expected)?;
            assert_eq!(actual, decode_texture_surface(&old)?);
        }
        assert!(encode_bc_rgba_texture(8, 8, format, block).is_err());
        assert!(encode_bc_rgba_texture(0, 8, format, block).is_err());
        assert!(encode_bc_rgba_texture(u32::MAX, 8, format, block).is_err());
    }
    Ok(())
}

/// Authored block compression used by ordinary Unity Texture2D color maps.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BcFormat { Bc1, Bc2, Bc3, Bc7 }

impl BcFormat {
    pub fn block_bytes(self) -> u32 {
        match self { Self::Bc1 => 8, Self::Bc2 | Self::Bc3 | Self::Bc7 => 16 }
    }
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        (u64::from(width.div_ceil(4)) * u64::from(height.div_ceil(4)) * u64::from(self.block_bytes())) as usize
    }
    pub fn decode(self, width: u32, height: u32, bytes: &[u8]) -> Result<crysirror_image::ImageSurface> {
        use crysirror_image::block_compressed::{Block, decode};
        decode(match self { Self::Bc1 => Block::Bc1, Self::Bc2 => Block::Bc2, Self::Bc3 => Block::Bc3, Self::Bc7 => Block::Bc7 }, width, height, bytes)
    }

    fn legacy_base(self, width: u32, height: u32, bytes: &[u8]) -> Result<crysirror_image::ImageSurface> {
        use crysirror_image::block_compressed::Block;
        if width.is_multiple_of(4) && height.is_multiple_of(4) && self != Self::Bc7 {
            let kind = match self {
                Self::Bc1 => Block::Bc1, Self::Bc2 => Block::Bc2, Self::Bc3 => Block::Bc3,
                Self::Bc7 => unreachable!(),
            };
            crysirror_image::decode_dxt_level(kind, width, height, bytes)
        } else {
            self.decode(width, height, bytes)
        }
    }
}

#[derive(Serialize, Deserialize)]
struct BcHeader {
    format: BcFormat,
    width: u32,
    height: u32,
    // Old low-tier GLBs and their portable decoding are unchanged.
    #[serde(default, skip_serializing_if = "is_false")]
    legacy_rgba_fallback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    authored_mip_count: Option<u32>,
}
fn is_false(value: &bool) -> bool { !*value }

pub struct BcTexture<'a> {
    pub format: BcFormat,
    /// Authored Unity storage orientation: scanlines start at the bottom.
    pub levels: Vec<(u32, u32, &'a [u8])>,
    legacy_rgba_fallback: bool,
}
impl BcTexture<'_> {
    /// Fallback base image in authored bottom-up storage order. The renderer
    /// uses its pre-existing software mip generator and shader sampling state.
    pub fn rgba_fallback_base(&self) -> Result<crysirror_image::ImageSurface> {
        let &(w, h, data) = self.levels.first().context("missing base BC level")?;
        if self.legacy_rgba_fallback {
            self.format.legacy_base(w, h, data)
        } else {
            self.format.decode(w, h, data)
        }
    }
}

#[cfg(test)]
#[test]
fn native_bc_preserves_authored_levels_and_falls_back_to_default_rgba_base() -> Result<()> {
    let color = [0xe0, 0x07, 0x00, 0xf8, 0, 0x55, 0xaa, 0xff];
    let dxt5 = [vec![201, 17, 0x80, 0x5a, 0xaa, 0x89, 0xcd, 0xef], color.to_vec()].concat();
    for (format, block) in [(BcFormat::Bc1, color.as_slice()), (BcFormat::Bc3, dxt5.as_slice())] {
        let mut last = block.to_vec();
        // Distinct authored alpha/color in the last mip proves the wrapper
        // doesn't regenerate the pyramid from its base.
        last[0] ^= 64;
        let levels = vec![block.repeat(2), block.to_vec(), block.to_vec(), last];
        let packed = encode_full_bc_texture(8, 4, format, levels.clone())?;
        let compressed = decode_bc_texture(&packed)?.context("full BC chain")?;
        assert_eq!(compressed.levels.iter().map(|x| x.2).collect::<Vec<_>>(),
            levels.iter().map(Vec::as_slice).collect::<Vec<_>>());
        let mut expected = decode_texture_surface(&encode_bc_rgba_texture(8, 4, format, &levels[0])?)?;
        expected.flip_rows()?;
        assert_eq!(compressed.rgba_fallback_base()?, expected);
        let legacy = encode_bc_texture(8, 4, format, levels.clone())?;
        assert_ne!(legacy, packed);
        assert!(!decode_bc_texture(&legacy)?.unwrap().legacy_rgba_fallback);
        assert!(encode_full_bc_texture(2048, 1024, format, levels).is_err());
    }
    Ok(())
}

fn bc_sizes(width: u32, height: u32) -> Result<Vec<(u32, u32)>> {
    rgba_texture_len(width, height)?;
    ensure!(width >= 4 && height >= 4 && width.is_power_of_two() && height.is_power_of_two(), "BC base extent");
    Ok((0..=width.max(height).ilog2()).map(|shift| ((width >> shift).max(1), (height >> shift).max(1))).collect())
}

pub fn encode_bc_texture(width: u32, height: u32, format: BcFormat, levels: Vec<Vec<u8>>) -> Result<Vec<u8>> {
    encode_bc_texture_impl(width, height, format, levels, false, None)
}

/// Full original levels for a capability-guarded native GPU upload. Readers
/// without BC sampling reuse the legacy RGBA base decoder, not native mip data.
pub fn encode_full_bc_texture(width: u32, height: u32, format: BcFormat, levels: Vec<Vec<u8>>) -> Result<Vec<u8>> {
    encode_bc_texture_impl(width, height, format, levels, true, None)
}

/// Preserve an exact shorter chain from an original resource. A
/// base-only texture must not acquire regenerated mips on supported GPUs.
pub fn encode_authored_bc_prefix(width:u32,height:u32,format:BcFormat,levels:Vec<Vec<u8>>) -> Result<Vec<u8>> {
    let count=u32::try_from(levels.len())?;
    encode_bc_texture_impl(width,height,format,levels,true,Some(count))
}

fn encode_bc_texture_impl(width: u32, height: u32, format: BcFormat, levels: Vec<Vec<u8>>, legacy_rgba_fallback: bool, authored_mip_count:Option<u32>) -> Result<Vec<u8>> {
    let mut sizes = bc_sizes(width, height)?;
    if let Some(count)=authored_mip_count {
        ensure!(count>0 && (count as usize)<=sizes.len(),"invalid authored BC level count");
        sizes.truncate(count as usize);
    }
    ensure!(sizes.len() == levels.len()
        && sizes.iter().zip(&levels).all(|(&(w, h), l)| l.len() == format.level_bytes(w, h)),
        "invalid authored BC mip chain");
    let bytes: Vec<_> = levels.into_iter().flatten().collect();
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": bytes.len()}],
        "extras": {"crysirror_bc_texture": BcHeader { width, height, format, legacy_rgba_fallback, authored_mip_count }},
    }), &bytes)
}

pub fn decode_bc_texture(bytes: &[u8]) -> Result<Option<BcTexture<'_>>> {
    let (value, bin) = read_glb(bytes)?;
    let Some(header) = value.pointer("/extras/crysirror_bc_texture") else { return Ok(None); };
    let header = BcHeader::deserialize(header)?;
    let mut extent = bc_sizes(header.width, header.height)?;
    if let Some(count)=header.authored_mip_count {
        ensure!(count>0 && (count as usize)<=extent.len(),"invalid authored BC level count");
        extent.truncate(count as usize);
    }
    let len = value.pointer("/buffers/0/byteLength").and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok()).context("program BC texture length")?;
    let mut data = bin.get(..len).context("program BC texture bytes")?;
    let mut levels = Vec::with_capacity(extent.len());
    for (w, h) in extent {
        let n = header.format.level_bytes(w, h);
        let (level, rest) = data.split_at_checked(n).context("truncated BC mip")?;
        levels.push((w, h, level));
        data = rest;
    }
    ensure!(data.is_empty(), "extra BC data");
    Ok(Some(BcTexture { format: header.format, levels, legacy_rgba_fallback: header.legacy_rgba_fallback }))
}

#[cfg(test)]
#[test]
fn program_bc_preserves_full_mip_chain_and_color() -> Result<()> {
    let block = [0, 248, 0, 248, 0, 0, 0, 0];
    let encoded = encode_bc_texture(8, 4, BcFormat::Bc1,
        vec![block.repeat(2), block.to_vec(), block.to_vec(), block.to_vec()])?;
    let texture = decode_bc_texture(&encoded)?.unwrap();
    assert_eq!(texture.levels.iter().map(|&(w,h,d)| (w,h,d.len())).collect::<Vec<_>>(),
        [(8,4,16),(4,2,8),(2,1,8),(1,1,8)]);
    assert_eq!(texture.format.decode(8, 4, texture.levels[0].2)?.rgba, [255,0,0,255].repeat(32));
    assert!(encode_bc_texture(8, 4, BcFormat::Bc1, vec![block.to_vec()]).is_err());
    let base=encode_authored_bc_prefix(8,4,BcFormat::Bc1,vec![block.repeat(2)])?;
    assert_eq!(decode_bc_texture(&base)?.unwrap().levels,vec![(8,4,&block.repeat(2)[..])]);
    Ok(())
}

#[test]
fn program_bc2_preserves_explicit_alpha_and_all_authored_mips() -> Result<()> {
    let block = [0x10,0x32,0x54,0x76,0x98,0xba,0xdc,0xfe,0,248,0,248,0,0,0,0];
    let bytes=encode_bc_texture(4,4,BcFormat::Bc2,vec![block.to_vec();3])?;
    let p=decode_bc_texture(&bytes)?.unwrap();
    assert_eq!(p.format,BcFormat::Bc2);
    assert_eq!(p.levels,vec![(4,4,&block[..]),(2,2,&block[..]),(1,1,&block[..])]);
    let rgba=p.format.decode(4,4,p.levels[0].2)?.rgba;
    assert_eq!(rgba.chunks_exact(4).map(|px|px[3]).collect::<Vec<_>>(),(0..16).map(|i|i*17).collect::<Vec<_>>());
    assert!(rgba.chunks_exact(4).all(|px|px[..3]==[255,0,0]));
    Ok(())
}

fn glb(json: serde_json::Value, bin: &[u8]) -> Result<Vec<u8>> {
    let mut json = serde_json::to_vec(&json)?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let pad = (4 - bin.len() % 4) % 4;
    let total = 12 + 8 + json.len() + 8 + bin.len() + pad;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(u32::try_from(total)?).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&((bin.len() + pad) as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(bin);
    out.extend(std::iter::repeat_n(0, pad));
    Ok(out)
}

fn read_glb(bytes: &[u8]) -> Result<(serde_json::Value, &[u8])> {
    let word = |at: usize| -> Result<usize> { Ok(u32::from_le_bytes(bytes.get(at..at + 4).context("truncated program GLB")?.try_into()?) as usize) };
    ensure!(bytes.get(..4) == Some(b"glTF") && word(4)? == 2, "program asset is not a GLB container");
    let json_len = word(12)?;
    ensure!(bytes.get(16..20) == Some(b"JSON"), "program GLB JSON chunk");
    let json = bytes.get(20..20 + json_len).context("program GLB JSON")?;
    let at = 20 + json_len;
    let bin = if at + 8 <= bytes.len() {
        let len = word(at)?;
        ensure!(bytes.get(at + 4..at + 8) == Some(b"BIN\0"), "program GLB BIN chunk");
        bytes.get(at + 8..at + 8 + len).context("program GLB BIN")?
    } else {
        &[]
    };
    Ok((serde_json::from_slice(json)?, bin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_container_roundtrips_unpadded_bytes() {
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
        let glb = encode_texture(&png).unwrap();
        assert_eq!(glb.len() % 4, 0);
        assert_eq!(decode_texture(&glb).unwrap(), png);
        assert!(decode_package(&glb).is_err());
    }

    #[test]
    fn package_round_trips_through_its_glb_container() {
        let p = ProgramPackage {
            vertex: "@vertex fn vs_main() {}".into(),
            fragment: "@fragment fn fs_main() {}".into(),
            streams: vec![VertexStream { stride: 12, attributes: vec![Attribute { location: 0, format: AttributeFormat::Float32x3, offset: 0 }], bytes: [0, 36] }],
            indices: Some([36, 48]),
            vertex_count: 3,
            bindings: vec![BindingLayout::Uniform { group: 0, binding: 0, size: 4 }],
            skin: None,
        };
        let bin: Vec<u8> = (0..48).collect();
        let glb = encode_package(&p, &bin).unwrap();
        let (q, b) = decode_package(&glb).unwrap();
        assert_eq!(q, p);
        assert_eq!(&b[..48], &bin[..]);
    }

    #[test]
    fn skin_ranges_must_cover_every_vertex_of_a_float4_stream() {
        let stream = VertexStream { stride: 16, attributes: vec![Attribute { location: 0, format: AttributeFormat::Float32x4, offset: 0 }], bytes: [0, 32] };
        let skin = ProgramSkin { positions: 0, normals: None, tangents: None, joints: [32, 64], weights: [64, 96], morphs: vec![[96, 136]] };
        let package = |skin: ProgramSkin| ProgramPackage { vertex: String::new(), fragment: String::new(), streams: vec![stream.clone()], indices: None, vertex_count: 2, bindings: Vec::new(), skin: Some(skin) };
        let bin = vec![0u8; 136];
        assert!(decode_package(&encode_package(&package(skin.clone()), &bin).unwrap()).is_ok());
        // Influences for one vertex only, a partial blend-shape record, a
        // missing stream.
        for bad in [ProgramSkin { weights: [64, 80], ..skin.clone() }, ProgramSkin { morphs: vec![[96, 130]], ..skin.clone() }, ProgramSkin { normals: Some(1), ..skin.clone() }] {
            assert!(decode_package(&encode_package(&package(bad), &bin).unwrap()).is_err());
        }
        // Blend shapes alone need no influences.
        assert!(decode_package(&encode_package(&package(ProgramSkin { joints: [32, 32], weights: [32, 32], ..skin }), &bin).unwrap()).is_ok());
    }
}

#[cfg(test)]
#[test]
fn uniform_delta_only_reports_changed_constant_words() {
    let spec = ProgramSpec {
        package: "test.glb".into(),
        uniforms: vec![
            UniformData { group: 0, binding: 0, words: vec![1, 2, 3] },
            UniformData { group: 0, binding: 1, words: vec![4, 5] },
        ],
        textures: vec![],
        samplers: vec![],
        shared: Vec::new(), skin: None,
        queue: 2000,
        state: ProgramState {
            blend: None, write_mask: 15, depth_compare: Compare::Less, depth_write: true,
            cull: Cull::Back, depth_bias: 0, depth_bias_slope: 0.,
        },
    };
    assert_eq!(spec.uniform_delta(&spec), Some(vec![]));
    let mut next = spec.clone();
    next.uniforms[1].words[1] = 9;
    assert_eq!(spec.uniform_delta(&next), Some(vec![(1, vec![4, 9])]));
    let mut resized = spec.clone();
    resized.uniforms[0].words.push(0);
    assert_eq!(spec.uniform_delta(&resized), None);
    let mut other = next.clone();
    other.queue = 3000;
    assert_eq!(spec.uniform_delta(&other), None);
}

#[cfg(test)]
#[test]
fn shared_blocks_keep_their_size_and_outlive_their_draws() -> Result<()> {
    use crate::world::{World, WorldCommand};
    let client = crysirror_core::state::ClientId(1);
    let command = |v: serde_json::Value| serde_json::from_value::<WorldCommand>(v).unwrap();
    let set = |words: Option<Vec<u32>>| command(serde_json::json!({"op": "set_program_block", "block": 3, "words": words}));
    let spawn = command(serde_json::json!({"op": "spawn", "entity": {"id": 1, "name": "draw", "geometry": crate::model::Geometry::Program(ProgramSpec {
        package: "test.glb".into(),
        uniforms: vec![],
        shared: vec![SharedData { group: 1, binding: 2, block: 3 }],
        textures: vec![],
        samplers: vec![],
        skin: None,
        queue: 2000,
        state: ProgramState {
            blend: None, write_mask: 15, depth_compare: Compare::Less, depth_write: true,
            cull: Cull::Back, depth_bias: 0, depth_bias_slope: 0.,
        },
    })}}));
    let mut world = World::default();
    assert!(world.apply_batch(client, std::slice::from_ref(&spawn)).is_err());
    world.apply_batch(client, &[set(Some(vec![1, 2])), spawn])?;
    world.apply_batch(client, &[set(Some(vec![5, 6]))])?;
    assert_eq!(*world.program_blocks()[&(1, 3)], [5, 6]);
    assert!(world.apply_batch(client, &[set(Some(vec![1]))]).is_err());
    assert!(world.apply_batch(client, &[set(None)]).is_err());
    world.apply_batch(client, &[command(serde_json::json!({"op": "despawn", "id": 1})), set(None)])?;
    assert!(world.program_blocks().is_empty());
    Ok(())
}
