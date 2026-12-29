// SPDX-License-Identifier: MPL-2.0
//! Program draws ([`crysirror_scene::program`]): client shader programs
//! over package vertex data, drawn in the PBR opaque pass (queue ≤ 2500)
//! or after it in queue order. Shader modules, pipelines and package
//! buffers are cached by content; per-instance bind groups are rebuilt
//! only when the instance's resources change (constants alone are written
//! in place). Opaque draws also write the prepass depth, so later stages
//! test against them; draws after the opaque stage may sample its color
//! and (reversed) depth, and every draw may sample the screen-space sun
//! shadow mask drawn from the prepass depth before the opaque stage.
//! Packages with a `ProgramSkin` are deformed by compute before any program
//! draw: each instance copies its position/normal/tangent streams into one
//! buffer, adds active blend shapes, then applies its joint palette.
mod billboards;
use crate::Gpu;
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
use crysirror_runtime::assets::Assets;
use crysirror_scene::program::{self, BindingLayout, Compare, Cull, Factor, ProgramSpec, SceneTexture, TextureKind, TextureSample};
use std::collections::HashMap;
use std::sync::Arc;

struct Package {
    target:program::ProgramTarget,
    surface_sun:bool,
    vertex: wgpu::ShaderModule,
    fragment: wgpu::ShaderModule,
    layouts: [wgpu::BindGroupLayout; 2],
    pipeline_layout: wgpu::PipelineLayout,
    streams: Vec<(wgpu::Buffer, u64, Vec<wgpu::VertexAttribute>)>,
    index: Option<(wgpu::Buffer, u32)>,
    vertex_count: u32,
    bindings: Vec<BindingLayout>,
    hash: u64,
    skin: Option<PackageSkin>,
}

/// A package's deformation inputs (`ProgramSkin`).
struct PackageSkin {
    spec: program::ProgramSkin,
    /// Per vertex: four joint indices, then the four weights' bits.
    influences: wgpu::Buffer,
    /// All blend shape records; `morphs` gives (first record, records).
    deltas: wgpu::Buffer,
    morphs: Vec<(u32, u32)>,
    skinned: bool,
}

/// An instance's deformed streams and their compute bindings.
struct Deform {
    /// Deformed positions, normals and tangents, one region each.
    out: wgpu::Buffer,
    /// (stream index, byte offset in `out`) drawn instead of the package stream.
    outputs: Vec<(usize, u64)>,
    palette: wgpu::Buffer,
    /// `DeformParams` entries at `DEFORM_STRIDE`: skin, then active morphs.
    params: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

const DEFORM_STRIDE: u64 = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DeformParams {
    count: u32,
    /// Bit 0: normals, bit 1: tangents, bit 2: joint palette.
    flags: u32,
    weight: f32,
    first: u32,
    /// First normal and tangent element in the output.
    normals: u32,
    tangents: u32,
    pad: [u32; 2],
}

const DEFORM: &str = "
struct Params { count: u32, flags: u32, weight: f32, first: u32, normals: u32, tangents: u32 };
@group(0) @binding(0) var<uniform> params: Params;
// Positions, then normals and tangents from their element offsets.
@group(0) @binding(1) var<storage, read_write> out: array<vec4<f32>>;
// Per vertex: joint indices, then weight bits.
@group(0) @binding(2) var<storage, read> influences: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> palette: array<mat4x4<f32>>;
@group(0) @binding(4) var<storage, read> deltas: array<f32>;
// One blend shape: each record adds its weighted deltas to one vertex.
@compute @workgroup_size(64) fn morph(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.count { return; }
    let b = (params.first + id.x) * 10u;
    let v = bitcast<u32>(deltas[b]);
    if v >= params.normals { return; }
    let w = params.weight;
    out[v] = out[v] + vec4<f32>(deltas[b + 1u], deltas[b + 2u], deltas[b + 3u], 0.0) * w;
    if (params.flags & 1u) != 0u {
        let n = params.normals + v;
        out[n] = out[n] + vec4<f32>(deltas[b + 4u], deltas[b + 5u], deltas[b + 6u], 0.0) * w;
    }
    if (params.flags & 2u) != 0u {
        let t = params.tangents + v;
        out[t] = out[t] + vec4<f32>(deltas[b + 7u], deltas[b + 8u], deltas[b + 9u], 0.0) * w;
    }
}
// Linear blend skinning in place; without a palette only the directions
// are renormalized.
@compute @workgroup_size(64) fn skin(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.count { return; }
    var k = mat4x4<f32>(vec4<f32>(1.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 1.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 1.0));
    if (params.flags & 4u) != 0u {
        let j = influences[2u * i];
        let w = bitcast<vec4<f32>>(influences[2u * i + 1u]);
        let n = arrayLength(&palette);
        k = mat4x4<f32>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
        for (var c = 0u; c < 4u; c = c + 1u) {
            if w[c] != 0.0 && j[c] < n {
                k = k + palette[j[c]] * w[c];
            }
        }
    }
    out[i] = vec4<f32>((k * vec4<f32>(out[i].xyz, 1.0)).xyz, 1.0);
    if (params.flags & 1u) != 0u {
        let n = out[params.normals + i];
        out[params.normals + i] = vec4<f32>(normalize((k * vec4<f32>(n.xyz, 0.0)).xyz), n.w);
    }
    if (params.flags & 2u) != 0u {
        let t = out[params.tangents + i];
        out[params.tangents + i] = vec4<f32>(normalize((k * vec4<f32>(t.xyz, 0.0)).xyz), t.w);
    }
}
";

struct Instance {
    billboards: Option<billboards::Batch>,
    spec: ProgramSpec,
    package: Arc<Package>,
    groups: [wgpu::BindGroup; 2],
    deform: Option<Deform>,
    buffers: Vec<((u32, u32), wgpu::Buffer)>,
    views: HashMap<(u32, u32), wgpu::TextureView>,
    samplers: HashMap<(u32, u32), wgpu::Sampler>,
    /// Bindings that take this frame's scene textures.
    scene: Vec<((u32, u32), SceneTexture)>,
    missing_required_scene_view: bool,
    pipeline: u64,
    depth_pipeline: Option<u64>,
}

/// Pipeline variants of one program state.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Stage {
    Opaque,
    Transparent,
    /// Depth-only, into the prepass depth.
    Depth,
}

/// The reversed-depth copy programs sample as a camera depth texture.
struct DepthCopy {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    target: Option<(wgpu::Extent3d, wgpu::TextureView)>,
}

mod native_primary;
pub(crate) mod native_sun;
pub(crate) mod native_motion;
pub(crate) mod native_motion_depth;
mod native_planar;

#[derive(Default)]
pub(crate) struct ProgramRenderer {
    pub(crate) surface_frame:Option<wgpu::BindGroupLayout>,
    packages: HashMap<String, Arc<Package>>,
    pipelines: HashMap<u64, wgpu::RenderPipeline>,
    instances: HashMap<u64, Instance>,
    views_changed: bool,
    staged_texture_bytes: u64,
    images: HashMap<String, wgpu::TextureView>,
    cubes: HashMap<String, wgpu::TextureView>,
    fallbacks: HashMap<String, wgpu::TextureView>,
    /// This frame's shared data and its buffers by (client, block, bytes).
    blocks: std::collections::BTreeMap<(u32, u32), Arc<Vec<u32>>>,
    block_buffers: HashMap<(u32, u32, u64), (wgpu::Buffer, Arc<Vec<u32>>)>,
    /// Buffers of zeros by size, for constants no draw sets.
    zeros: HashMap<u64, wgpu::Buffer>,
    /// This frame's draws: (queue, instance key).
    frame: Vec<(u16, u64)>,
    depth_copy: Option<DepthCopy>,
    native_primary: Option<native_primary::Targets>,
    native_packed_depth: Option<native_motion_depth::MotionDepth>,
    native_planar: Option<native_planar::PlanarMips>,
    native_sun_frame: Option<(u32, native_sun::Frame)>,
    shadow_mask: Option<ShadowMask>,
    deform: Option<DeformPipelines>,
}

struct DeformPipelines {
    layout: wgpu::BindGroupLayout,
    morph: wgpu::ComputePipeline,
    skin: wgpu::ComputePipeline,
}

/// The screen-space sun shadow mask (`SceneTexture::ShadowMask`), drawn by
/// `crysirror_shaders::sun_shadow_mask` over the PBR frame bindings.
struct ShadowMask {
    pipeline: wgpu::RenderPipeline,
    target: Option<(wgpu::Extent3d, wgpu::TextureView)>,
}

const DEPTH_COPY: &str = include_str!("program/depth_copy.wgsl");

fn hash<T: std::hash::Hash>(v: T) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(v)
}

fn requires_native_sun(scene: &[((u32, u32), SceneTexture)]) -> bool {
    scene.iter().any(|(_, kind)| matches!(kind, SceneTexture::NativeSunAtlasDepth | SceneTexture::NativeSunAtlasLookup))
}

fn compare(c: Compare) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as C;
    match c {
        Compare::Never => C::Never,
        Compare::Less => C::Less,
        Compare::Equal => C::Equal,
        Compare::LessEqual => C::LessEqual,
        Compare::Greater => C::Greater,
        Compare::NotEqual => C::NotEqual,
        Compare::GreaterEqual => C::GreaterEqual,
        Compare::Always => C::Always,
    }
}

fn factor(f: Factor) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as F;
    match f {
        Factor::Zero => F::Zero,
        Factor::One => F::One,
        Factor::Src => F::Src,
        Factor::OneMinusSrc => F::OneMinusSrc,
        Factor::SrcAlpha => F::SrcAlpha,
        Factor::OneMinusSrcAlpha => F::OneMinusSrcAlpha,
        Factor::Dst => F::Dst,
        Factor::OneMinusDst => F::OneMinusDst,
        Factor::DstAlpha => F::DstAlpha,
        Factor::OneMinusDstAlpha => F::OneMinusDstAlpha,
        Factor::SrcAlphaSaturated => F::SrcAlphaSaturated,
    }
}

fn component(c: program::BlendComponent) -> wgpu::BlendComponent {
    use program::BlendOp as O;
    wgpu::BlendComponent {
        src_factor: factor(c.src),
        dst_factor: factor(c.dst),
        operation: match c.op {
            O::Add => wgpu::BlendOperation::Add,
            O::Subtract => wgpu::BlendOperation::Subtract,
            O::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
            O::Min => wgpu::BlendOperation::Min,
            O::Max => wgpu::BlendOperation::Max,
        },
    }
}

fn dimension(k: TextureKind) -> wgpu::TextureViewDimension {
    match k {
        TextureKind::D1 => wgpu::TextureViewDimension::D1,
        TextureKind::D2 | TextureKind::D2Multisampled => wgpu::TextureViewDimension::D2,
        TextureKind::D2Array => wgpu::TextureViewDimension::D2Array,
        TextureKind::D3 => wgpu::TextureViewDimension::D3,
        TextureKind::Cube => wgpu::TextureViewDimension::Cube,
        TextureKind::CubeArray => wgpu::TextureViewDimension::CubeArray,
    }
}

fn layout_entry(b: &BindingLayout) -> wgpu::BindGroupLayoutEntry {
    let vis = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let (binding, ty) = match *b {
        BindingLayout::Uniform { binding, size, .. } => (binding, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(u64::from(size) * 16) }),
        BindingLayout::Storage { binding, .. } => (binding, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }),
        BindingLayout::Texture { binding, dim, sample, .. } => (
            binding,
            wgpu::BindingType::Texture {
                sample_type: match sample {
                    TextureSample::Float => wgpu::TextureSampleType::Float { filterable: true },
                    TextureSample::Sint => wgpu::TextureSampleType::Sint,
                    TextureSample::Uint => wgpu::TextureSampleType::Uint,
                    TextureSample::Depth => wgpu::TextureSampleType::Depth,
                },
                view_dimension: dimension(dim),
                multisampled: dim == TextureKind::D2Multisampled,
            },
        ),
        BindingLayout::Sampler { binding, comparison, .. } => (binding, wgpu::BindingType::Sampler(if comparison { wgpu::SamplerBindingType::Comparison } else { wgpu::SamplerBindingType::Filtering })),
    };
    wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty, count: None }
}

fn attribute_format(f: program::AttributeFormat) -> wgpu::VertexFormat {
    use program::AttributeFormat as A;
    match f {
        A::Float32x1 => wgpu::VertexFormat::Float32,
        A::Float32x2 => wgpu::VertexFormat::Float32x2,
        A::Float32x3 => wgpu::VertexFormat::Float32x3,
        A::Float32x4 => wgpu::VertexFormat::Float32x4,
        A::Uint32x4 => wgpu::VertexFormat::Uint32x4,
        A::Sint32x4 => wgpu::VertexFormat::Sint32x4,
        A::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
    }
}

mod cube;
impl ProgramRenderer {
    fn package(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, asset: &str) -> Result<Arc<Package>> {
        let key = format!("{client}@{}:{asset}", assets.revision(ClientId(client)));
        if let Some(p) = self.packages.get(&key) {
            return Ok(p.clone());
        }
        ensure!(self.packages.len() < 4096, "program package limit");
        let bytes = assets.read_for(ClientId(client), asset)?;
        let (pkg,bin,target) = program::decode_target_package(&bytes)?;
        let d = &gpu.device;
        let module = |label: &str, src: &str| -> Result<wgpu::ShaderModule> {
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let m = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) });
            crate::pipeline::Validation::new(scope.pop()).with_context(|| format!("{label} {asset}"))?;
            Ok(m)
        };
        let vertex = module("program vertex", &pkg.vertex)?;
        let fragment = module("program fragment", &pkg.fragment)?;
        let layouts = [0u32, 1].map(|g| {
            let entries: Vec<_> = pkg.bindings.iter().filter(|b| b.slot().0 == g).map(layout_entry).collect();
            d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("program group"), entries: &entries })
        });
        let surface_sun=pkg.fragment.contains(crysirror_shaders::PROGRAM_SURFACE_SUN);
        let mut groups=vec![Some(&layouts[0]),Some(&layouts[1])];
        if surface_sun {groups.push(Some(self.surface_frame.as_ref().context("transparent sun requires a scene frame")?));}
        let pipeline_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program"), bind_group_layouts: &groups, immediate_size: 0 });
        use wgpu::util::DeviceExt;
        let stream_usage = if pkg.skin.is_some() { wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::VERTEX };
        let streams = pkg
            .streams
            .iter()
            .map(|s| {
                let data = &bin[s.bytes[0] as usize..s.bytes[1] as usize];
                let buffer = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program vertices"), contents: data, usage: stream_usage });
                let attrs = s.attributes.iter().map(|a| wgpu::VertexAttribute { format: attribute_format(a.format), offset: u64::from(a.offset), shader_location: a.location }).collect();
                (buffer, u64::from(s.stride), attrs)
            })
            .collect();
        let index = pkg.indices.map(|r| {
            let data = &bin[r[0] as usize..r[1] as usize];
            (d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program indices"), contents: data, usage: wgpu::BufferUsages::INDEX }), (data.len() / 4) as u32)
        });
        let skin = pkg.skin.as_ref().map(|k| {
            // Storage bindings need at least one element.
            let storage = |label: &str, data: &[u8]| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: if data.is_empty() { &[0; 16] } else { data }, usage: wgpu::BufferUsages::STORAGE });
            let range = |r: [u32; 2]| &bin[r[0] as usize..r[1] as usize];
            let mut deltas = Vec::new();
            let mut morphs = Vec::new();
            for &r in &k.morphs {
                let first = (deltas.len() / program::MORPH_DELTA_BYTES as usize) as u32;
                deltas.extend_from_slice(range(r));
                morphs.push((first, (r[1] - r[0]) / program::MORPH_DELTA_BYTES));
            }
            let skinned = k.joints[1] > k.joints[0];
            let mut influences = Vec::new();
            if skinned {
                for (j, w) in range(k.joints).chunks_exact(16).zip(range(k.weights).chunks_exact(16)) {
                    influences.extend_from_slice(j);
                    influences.extend_from_slice(w);
                }
            }
            PackageSkin { spec: k.clone(), influences: storage("program influences", &influences), deltas: storage("program blend shapes", &deltas), morphs, skinned }
        });
        let p = Arc::new(Package { target,surface_sun, vertex, fragment, layouts, pipeline_layout, streams, index, vertex_count: pkg.vertex_count, bindings: pkg.bindings, hash: hash((&pkg.vertex, &pkg.fragment, key.as_str())), skin });
        self.packages.insert(key, p.clone());
        Ok(p)
    }

    fn volume(
        &mut self,
        gpu: &Gpu,
        assets: &mut Assets,
        client: u32,
        path: &str,
        srgb: bool,
    ) -> Result<wgpu::TextureView> {
        let key = format!(
            "volume:{client}@{}:{srgb}:{path}",
            assets.revision(ClientId(client))
        );
        if let Some(v) = self.images.get(&key) {
            return Ok(v.clone());
        }
        let bytes = assets.read_for(ClientId(client), path)?;
        let (desc, mut src) = program::volume::Volume::decode(&bytes)?;
        let [width, height, depth_or_array_layers] = desc.extent;
        let limit = gpu.device.limits().max_texture_dimension_3d;
        ensure!(
            desc.extent.iter().all(|&n| n <= limit),
            "volume exceeds device limit"
        );
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers,
        };
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program volume"),
            size,
            mip_level_count: desc.levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format,
            view_formats: &[],
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        });
        for mip in 0..desc.levels {
            let [w, h, z] = desc.extent.map(|v| (v >> mip).max(1));
            let (level, remaining) = src.split_at(w as usize * h as usize * z as usize * 4);
            src = remaining;
            self.reserve_texture_staging_bytes(
                gpu,
                u64::from((w * 4).div_ceil(256) * 256) * u64::from(h) * u64::from(z),
            )?;
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                level,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: z,
                },
            );
        }
        let view = texture.create_view(&Default::default());
        self.images.insert(key, view.clone());
        Ok(view)
    }

    fn image(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, path: &str, srgb: bool, bottom_up: bool) -> Result<wgpu::TextureView> {
        let key = format!("{client}@{}:{srgb}:{bottom_up}:{path}", assets.revision(ClientId(client)));
        if let Some(v) = self.images.get(&key) {
            return Ok(v.clone());
        }
        let bytes = assets.read_for(ClientId(client), path)?;
        let compressed = if path.ends_with(".glb") { program::decode_bc_texture(&bytes)? } else { None };
        if let Some(bc) = compressed.as_ref()
            && let Some(format) = Self::authored_bc_format(gpu, bc, srgb, bottom_up)
        {
            let v = self.upload_authored_bc(gpu, bc, format)?;
            self.images.insert(key, v.clone());
            return Ok(v);
        }
        let (mut surface, generate) = if let Some(bc) = compressed.as_ref() {
            // A base-only native stream never gains synthesized levels
            // when the device falls back to software BC expansion.
            (bc.rgba_fallback_base()?, bc.levels.len()>1)
        } else if path.ends_with(".glb") {
            program::decode_texture_with_mips(&bytes)?
        } else {
            (crysirror_image::decode_standard(&bytes)?, true)
        };
        if bottom_up != compressed.is_some() {
            let row = surface.width as usize * 4;
            for y in 0..surface.height as usize / 2 {
                let (top, bottom) = surface.rgba.split_at_mut((surface.height as usize - 1 - y) * row);
                top[y * row..][..row].swap_with_slice(&mut bottom[..row]);
            }
        }
        let levels = if generate {
            crysirror_asset::pbr::mip_chain(surface.width, surface.height, surface.rgba, srgb)
        } else {
            vec![surface.rgba]
        };
        self.reserve_texture_staging(gpu, surface.width, surface.height, &levels)?;
        let (_, v) = crate::pbr::PbrRenderer::upload_rgba(gpu, surface.width, surface.height, &levels, srgb);
        self.images.insert(key, v.clone());
        Ok(v)
    }

    fn authored_bc_format(gpu: &Gpu, image: &program::BcTexture<'_>, srgb: bool, bottom_up: bool) -> Option<wgpu::TextureFormat> {
        use program::BcFormat;
        let &(w, h, _) = image.levels.first()?;
        if !bottom_up || !gpu.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            || w.max(h) > gpu.device.limits().max_texture_dimension_2d {
            return None;
        }
        let format = match (image.format, srgb) {
            (BcFormat::Bc1, false) => wgpu::TextureFormat::Bc1RgbaUnorm,
            (BcFormat::Bc1, true) => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            (BcFormat::Bc2, false) => wgpu::TextureFormat::Bc2RgbaUnorm,
            (BcFormat::Bc2, true) => wgpu::TextureFormat::Bc2RgbaUnormSrgb,
            (BcFormat::Bc3, false) => wgpu::TextureFormat::Bc3RgbaUnorm,
            (BcFormat::Bc3, true) => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
            (BcFormat::Bc7, false) => wgpu::TextureFormat::Bc7RgbaUnorm,
            (BcFormat::Bc7, true) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        };
        let caps = gpu.adapter.get_texture_format_features(format);
        (caps.allowed_usages.contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
            && caps.flags.contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)).then_some(format)
    }

    fn upload_authored_bc(&mut self, gpu: &Gpu, image: &program::BcTexture<'_>, format: wgpu::TextureFormat) -> Result<wgpu::TextureView> {
        let &(w, h, _) = image.levels.first().context("missing base BC level")?;
        let bytes_per_block = image.format.block_bytes();
        static TRACE_BC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRACE_BC.get_or_init(|| std::env::var_os("CRYSIRROR_BC_REPORT").is_some()) {
            eprintln!("native program BC upload {w}x{h} mips={} bytes={}",
                image.levels.len(), image.levels.iter().map(|&(_,_,bytes)| bytes.len()).sum::<usize>());
        }
        self.reserve_texture_staging_bytes(gpu, image.levels.iter().map(|&(w,h,_)|
            u64::from((w.div_ceil(4) * bytes_per_block).div_ceil(256) * 256) * u64::from(h.div_ceil(4))
        ).sum())?;
        let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("authored Unity BC texture"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: image.levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (mip, &(w,h,data)) in image.levels.iter().enumerate() {
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &t, mip_level: mip as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w.div_ceil(4) * bytes_per_block), rows_per_image: Some(h.div_ceil(4)) },
                (wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }).physical_size(format),
            );
        }
        Ok(t.create_view(&Default::default()))
    }

    fn reserve_texture_staging(&mut self, gpu: &Gpu, width: u32, height: u32, levels: &[Vec<u8>]) -> Result<()> {
        let (mut w, mut h) = (u64::from(width), u64::from(height));
        let bytes = levels.iter().map(|_| {
            let n = (w * 4).div_ceil(256) * 256 * h;
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
            n
        }).sum::<u64>();
        self.reserve_texture_staging_bytes(gpu, bytes)
    }

    fn reserve_texture_staging_bytes(&mut self, gpu: &Gpu, bytes: u64) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Limit write_texture staging blocks without submitting a partial frame.
            const BATCH: u64 = 128 * 1024 * 1024;
            if self.staged_texture_bytes != 0 && self.staged_texture_bytes.saturating_add(bytes) > BATCH {
                let submission = gpu.queue.submit([]);
                gpu.device.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: None })?;
                self.staged_texture_bytes = 0;
            }
            self.staged_texture_bytes += bytes;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (gpu, bytes);
        Ok(())
    }

    fn fallback(&mut self, gpu: &Gpu, dim: TextureKind, sample: TextureSample, value: [f32; 4]) -> wgpu::TextureView {
        let key = format!("{dim:?}{sample:?}{value:?}");
        if let Some(v) = self.fallbacks.get(&key) {
            return v.clone();
        }
        let layers = match dim {
            TextureKind::Cube | TextureKind::CubeArray => 6,
            _ => 1,
        };
        let (format, texel): (wgpu::TextureFormat, Vec<u8>) = match sample {
            TextureSample::Depth => (wgpu::TextureFormat::Depth32Float, 1f32.to_le_bytes().to_vec()),
            TextureSample::Sint => (wgpu::TextureFormat::Rgba32Sint, value.iter().flat_map(|v| (*v as i32).to_le_bytes()).collect()),
            TextureSample::Uint => (wgpu::TextureFormat::Rgba32Uint, value.iter().flat_map(|v| (*v as u32).to_le_bytes()).collect()),
            // Filterable, as the programs' samplers expect.
            TextureSample::Float => (wgpu::TextureFormat::Rgba16Float, value.iter().flat_map(|v| half_bits(*v).to_le_bytes()).collect()),
        };
        let size = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers };
        let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program fallback"),
            size,
            mip_level_count: 1,
            sample_count: if dim == TextureKind::D2Multisampled { 4 } else { 1 },
            dimension: match dim {
                TextureKind::D1 => wgpu::TextureDimension::D1,
                TextureKind::D3 => wgpu::TextureDimension::D3,
                _ => wgpu::TextureDimension::D2,
            },
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | if dim == TextureKind::D2Multisampled || sample == TextureSample::Depth { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::empty() },
            view_formats: &[],
        });
        if dim != TextureKind::D2Multisampled && sample != TextureSample::Depth {
            for layer in 0..layers {
                gpu.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All },
                    &texel,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(texel.len() as u32), rows_per_image: Some(1) },
                    wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let v = t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension(dim)), ..Default::default() });
        self.fallbacks.insert(key, v.clone());
        v
    }

    fn pipeline(&mut self, gpu: &Gpu, p: &Package, spec: &ProgramSpec, samples: u32, stage: Stage) -> Result<u64> {
        let s = &spec.state;
        let key = hash((p.hash, format!("{s:?}"), samples, stage));
        if self.pipelines.contains_key(&key) {
            return Ok(key);
        }
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffers: Vec<wgpu::VertexBufferLayout<'_>> = p.streams.iter().map(|(_, stride, attrs)| wgpu::VertexBufferLayout { array_stride: *stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: attrs }).collect();
        let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = buffers.into_iter().map(Some).collect();
        let color = [Some(wgpu::ColorTargetState {
            format: crate::pbr::HDR,
            blend: s.blend.map(|[c, a]| wgpu::BlendState { color: component(c), alpha: component(a) }),
            write_mask: wgpu::ColorWrites::from_bits_truncate(u32::from(s.write_mask & 0xf)),
        })];
        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some("program"),
            layout: Some(&p.pipeline_layout),
            vertex: wgpu::VertexState { module: &p.vertex, entry_point: Some("vs_main"), buffers: &buffers, compilation_options: Default::default() },
            // The depth variant keeps the fragment stage for its discards;
            // its color output has no target.
            fragment: Some(wgpu::FragmentState {
                module: &p.fragment,
                entry_point: Some("fs_main"),
                targets: if stage == Stage::Depth { &[] } else { &color },
                compilation_options: Default::default(),
            }),
            // Clip positions come from the original programs, whose front
            // faces wind clockwise (Direct3D).
            primitive: wgpu::PrimitiveState {
                front_face: wgpu::FrontFace::Cw,
                cull_mode: match s.cull {
                    Cull::None => None,
                    Cull::Back => Some(wgpu::Face::Back),
                    Cull::Front => Some(wgpu::Face::Front),
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::pbr::DEPTH,
                // The transparent stage tests the prepass depth read-only.
                depth_write_enabled: Some(s.depth_write && stage != Stage::Transparent),
                depth_compare: Some(compare(s.depth_compare)),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState { constant: s.depth_bias, slope_scale: s.depth_bias_slope, clamp: 0. },
            }),
            multisample: wgpu::MultisampleState { count: if stage == Stage::Opaque { samples } else { 1 }, ..Default::default() },
            multiview_mask: None,
        });
        crate::pipeline::Validation::new(scope.pop()).context("program pipeline")?;
        self.pipelines.insert(key, pipeline);
        Ok(key)
    }

    /// Prepare this frame's program draws.
    pub(crate) fn prepare(&mut self, gpu: &Gpu, assets: &mut Assets, scene: &crysirror_scene::view::PbrScene, samples: u32) -> Result<Vec<String>> {
        let mut errors = Vec::new();
        self.frame.clear();
        self.native_sun_frame = None;
        self.staged_texture_bytes = 0;
        self.update_blocks(gpu, &scene.program_blocks);
        let mut live = std::collections::HashSet::new();
        let mut sources = billboards::sources(scene)?;
        for inst in &scene.instances {
            let crysirror_scene::view::PbrDrawable::Program { client, spec } = &inst.drawable else { continue };
            live.insert(inst.key);
            let source = sources.remove(&inst.key);
            let prepared = self.instance(gpu, assets, *client, inst.key, spec, samples).and_then(|_| {
                let i = self.instances.get_mut(&inst.key).context("prepared program")?;
                i.missing_required_scene_view = requires_native_sun(&i.scene);
                i.stream(gpu,source.as_ref(),&scene.camera)
            });
            match prepared {
                Ok(true) => self.frame.push((spec.queue, inst.key)),
                Ok(false) => {},
                Err(e) => errors.push(format!("program draw {}: {e:#}", inst.key)),
            }
        }
        for key in sources.keys() { errors.push(format!("missing program draw for billboard emitter {key}")); }
        let before = self.instances.len();
        self.instances.retain(|k, _| live.contains(k));
        if self.views_changed || before != self.instances.len() {
            self.retire_unbound_views();
            self.views_changed = false;
        }
        self.frame.sort_by_key(|&(q, k)| (q, k));
        Ok(errors)
    }

    /// Bring the buffers of shared data to this frame's words.
    fn update_blocks(&mut self, gpu: &Gpu, blocks: &std::collections::BTreeMap<(u32, u32), Arc<Vec<u32>>>) {
        self.block_buffers.retain(|&(client, block, bytes), (buffer, old)| {
            let Some(words) = blocks.get(&(client, block)) else { return false };
            if !Arc::ptr_eq(old, words) {
                if old != words {
                    let count = words.len().min(bytes as usize / 4);
                    gpu.queue.write_buffer(buffer, 0, bytemuck::cast_slice(&words[..count]));
                }
                *old = words.clone();
            }
            true
        });
        self.blocks.clone_from(blocks);
    }

    /// The buffer of a shared block, `bytes` long and zero past its words.
    fn block_buffer(&mut self, gpu: &Gpu, client: u32, block: u32, bytes: u64) -> Result<wgpu::Buffer> {
        if let Some((buffer, _)) = self.block_buffers.get(&(client, block, bytes)) {
            return Ok(buffer.clone());
        }
        use wgpu::util::DeviceExt;
        let words = self.blocks.get(&(client, block)).with_context(|| format!("shared program block {block}"))?.clone();
        let mut data = words[..words.len().min(bytes as usize / 4)].to_vec();
        data.resize(bytes as usize / 4, 0);
        let buffer = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("shared program data"),
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        self.block_buffers.insert((client, block, bytes), (buffer.clone(), words));
        Ok(buffer)
    }

    // A changing render target may upload a different image every frame.
    // Match by actual GPU view, including shared textures and old revisions.
    // In-flight command buffers retain their own references.
    fn retire_unbound_views(&mut self) {
        let bound: std::collections::HashSet<_> = self.instances.values()
            .flat_map(|i| i.views.values()).collect();
        self.images.retain(|_, v| bound.contains(&*v));
        self.cubes.retain(|_, v| bound.contains(&*v));
    }

    fn instance(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, key: u64, spec: &ProgramSpec, samples: u32) -> Result<()> {
        if let Some(i) = self.instances.get_mut(&key) {
            if i.spec == *spec {
                return Ok(());
            }
            // Same resources: write the constants in place.
            let same = i.spec.package == spec.package && i.spec.textures == spec.textures && i.spec.samplers == spec.samplers && i.spec.state == spec.state && i.spec.queue == spec.queue && i.spec.shared == spec.shared;
            if same && spec.uniforms.len() == i.spec.uniforms.len()
                && spec.uniforms.iter().zip(&i.spec.uniforms).all(|(u, old)|
                    (u.group, u.binding, u.words.len()) == (old.group, old.binding, old.words.len()))
                && spec.uniforms.iter().all(|u| i.buffers.iter().any(|(s, b)| *s == (u.group, u.binding) && b.size() >= (u.words.len() * 4) as u64)) {
                for (u, old) in spec.uniforms.iter().zip(&i.spec.uniforms) {
                    if u.words == old.words { continue; }
                    let (_, buffer) = i.buffers.iter().find(|(s, _)| *s == (u.group, u.binding)).expect("checked above");
                    gpu.queue.write_buffer(buffer, 0, bytemuck::cast_slice(&u.words));
                }
                i.spec.uniforms.clone_from(&spec.uniforms);
                i.spec.skin.clone_from(&spec.skin);
                return Ok(());
            }
        }
        self.views_changed = true;
        let package = self.package(gpu, assets, client, &spec.package)?;
        ensure!(!package.surface_sun||spec.queue>2500,"surface-sun shader requires the transparent pass");
        if package.target!=program::ProgramTarget::Scene {
            ensure!(spec.queue<=2500 && !spec.state.depth_write && spec.state.blend.is_none()
                && spec.skin.is_none() && package.skin.is_none() && !package.surface_sun
                && spec.textures.iter().all(|texture|texture.scene.is_none()),
                "a sky target can only read material textures and write opaque background color");
        }
        let d = &gpu.device;
        let limit = u64::from(d.limits().max_uniform_buffer_binding_size);
        for b in &package.bindings {
            if let BindingLayout::Uniform { size, .. } = b {
                ensure!(u64::from(*size) * 16 <= limit, "program constants of {} bytes; this device binds {limit}", u64::from(*size) * 16);
            }
        }
        use wgpu::util::DeviceExt;
        let mut buffers = Vec::new();
        let mut views: HashMap<(u32, u32), wgpu::TextureView> = HashMap::new();
        let mut samplers: HashMap<(u32, u32), wgpu::Sampler> = HashMap::new();
        let mut scene = Vec::new();
        for b in package.bindings.clone() {
            let shared = spec.shared.iter().find(|s| (s.group, s.binding) == b.slot()).map(|s| s.block);
            match b {
                BindingLayout::Uniform { group, binding, size } if let Some(block) = shared => {
                    buffers.push(((group, binding), self.block_buffer(gpu, client, block, u64::from(size) * 16)?));
                }
                BindingLayout::Storage { group, binding } if let Some(block) = shared => {
                    let bytes = self.blocks.get(&(client, block)).map_or(0, |w| w.len() as u64 * 4).max(16);
                    ensure!(bytes <= u64::from(d.limits().max_storage_buffer_binding_size), "shared program block of {bytes} bytes");
                    buffers.push(((group, binding), self.block_buffer(gpu, client, block, bytes)?));
                }
                BindingLayout::Uniform { group, binding, size } if !spec.uniforms.iter().any(|u| u.group == group && u.binding == binding) => {
                    let bytes = u64::from(size) * 16;
                    let zeros = self.zeros.entry(bytes).or_insert_with(|| d.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("program zeros"), size: bytes, usage: wgpu::BufferUsages::UNIFORM, mapped_at_creation: false,
                    }));
                    buffers.push(((group, binding), zeros.clone()));
                }
                BindingLayout::Uniform { group, binding, size } => {
                    let mut words = spec.uniforms.iter().find(|u| u.group == group && u.binding == binding).map_or_else(Vec::new, |u| u.words.clone());
                    words.resize(size as usize * 4, 0);
                    buffers.push(((group, binding), d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program constants"), contents: bytemuck::cast_slice(&words), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })));
                }
                BindingLayout::Storage { group, binding } => {
                    let words = spec.uniforms.iter().find(|u| u.group == group && u.binding == binding).map_or_else(|| vec![0u32; 4], |u| u.words.clone());
                    buffers.push(((group, binding), d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program storage"), contents: bytemuck::cast_slice(&words), usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST })));
                }
                BindingLayout::Texture { group, binding, dim, sample } => {
                    let t = spec.textures.iter().find(|t| t.group == group && t.binding == binding);
                    if let Some(texture) = t && let Some(kind) = texture.scene {
                        if matches!(kind, SceneTexture::NativeSunAtlasDepth | SceneTexture::NativeSunAtlasLookup) {
                            let expected = if kind == SceneTexture::NativeSunAtlasDepth {
                                TextureSample::Depth
                            } else { TextureSample::Float };
                            ensure!(dim == TextureKind::D2 && sample == expected && spec.queue > 2500
                                && texture.image.is_none(),
                                "native sun atlas requires a typed transparent frame texture");
                            scene.push(((group, binding), kind));
                        } else if dim == TextureKind::D2 && sample == TextureSample::Float
                            && (spec.queue > 2500 || kind == SceneTexture::ShadowMask) {
                            scene.push(((group, binding), kind));
                        }
                    }
                    let view = match t.and_then(|t| t.image.as_ref().map(|i| (i, t.srgb, t.bottom_up))) {
                        Some((image, srgb, bottom_up)) if dim == TextureKind::D2 && sample == TextureSample::Float => self.image(gpu, assets, client, image, srgb, bottom_up)?,
                        Some((image, srgb, _)) if dim == TextureKind::D3 && sample == TextureSample::Float => self.volume(gpu, assets, client, image, srgb)?,
                        Some((image, srgb, _)) if dim == TextureKind::Cube && sample == TextureSample::Float => self.cube(gpu, assets, client, image, srgb)?,
                        _ => self.fallback(gpu, dim, sample, t.map_or([0., 0., 0., 1.], |t| t.fallback)),
                    };
                    views.insert((group, binding), view);
                }
                BindingLayout::Sampler { group, binding, comparison } => {
                    let s = spec.samplers.iter().find(|s| s.group == group && s.binding == binding);
                    let filter = |f: program::Filter| if f == program::Filter::Linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
                    let mip = |f: program::Filter| if f == program::Filter::Linear { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest };
                    let address = |a: program::Address| match a {
                        program::Address::Repeat => wgpu::AddressMode::Repeat,
                        program::Address::Clamp => wgpu::AddressMode::ClampToEdge,
                        program::Address::Mirror => wgpu::AddressMode::MirrorRepeat,
                    };
                    let (mag, min, mipf) = (s.map_or(wgpu::FilterMode::Linear, |s| filter(s.mag)), s.map_or(wgpu::FilterMode::Linear, |s| filter(s.min)), s.map_or(wgpu::MipmapFilterMode::Linear, |s| mip(s.mip)));
                    // Anisotropy requires linear filtering throughout.
                    let all_linear = mag == wgpu::FilterMode::Linear && min == wgpu::FilterMode::Linear && mipf == wgpu::MipmapFilterMode::Linear;
                    let desc = wgpu::SamplerDescriptor {
                        label: Some("program sampler"),
                        address_mode_u: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[0])),
                        address_mode_v: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[1])),
                        address_mode_w: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[2])),
                        mag_filter: mag,
                        min_filter: min,
                        mipmap_filter: mipf,
                        compare: if comparison { Some(s.and_then(|s| s.compare).map_or(wgpu::CompareFunction::LessEqual, compare)) } else { None },
                        anisotropy_clamp: if all_linear { s.map_or(1, |s| s.anisotropy.clamp(1, 16)) } else { 1 },
                        ..Default::default()
                    };
                    samplers.insert((group, binding), d.create_sampler(&desc));
                }
            }
        }
        let groups = groups(gpu, &package, &buffers, &views, &samplers);
        let opaque = spec.queue <= 2500;
        let pipeline = self.pipeline(gpu, &package, spec, samples, if opaque { Stage::Opaque } else { Stage::Transparent })?;
        let depth_pipeline = if opaque && spec.state.depth_write { Some(self.pipeline(gpu, &package, spec, samples, Stage::Depth)?) } else { None };
        let deform = match &package.skin {
            Some(k) => Some(self.deform_instance(gpu, &package, k, spec.skin.as_ref().map_or(1, |p| p.palette.len().clamp(1, 4096)))?),
            None => None,
        };
        let missing_required_scene_view = requires_native_sun(&scene);
        if missing_required_scene_view {
            for want in [SceneTexture::NativeSunAtlasDepth, SceneTexture::NativeSunAtlasLookup] {
                ensure!(scene.iter().filter(|(_, kind)| *kind == want).count() == 1,
                    "native sun receiver must bind the depth and lookup pair exactly once");
            }
        }
        self.instances.insert(key, Instance { billboards: None, spec: spec.clone(), package, groups, deform, buffers, views, samplers, scene, missing_required_scene_view, pipeline, depth_pipeline });
        Ok(())
    }

    /// Admit the current frame's paired atlas/lookup only after the native
    /// caster pass has recorded it. `prepare` invalidates it every frame.
    pub(crate) fn needs_native_sun(&self, owner: u32) -> bool {
        self.frame.iter().any(|(_, key)| (*key >> 32) as u32 == owner && self.instances.get(key).is_some_and(|i| {
            let uses = |search| i.scene.iter().any(|(_, kind)| *kind == search);
            uses(SceneTexture::NativeSunAtlasDepth) && uses(SceneTexture::NativeSunAtlasLookup)
        }))
    }

    pub(crate) fn publish_native_sun(&mut self, owner: u32, frame: native_sun::Frame) {
        self.native_sun_frame = Some((owner, frame));
    }

    /// Bind this frame's scene textures to the draws after the opaque
    /// stage that sample them: `color` (the opaque HDR copy) and `depth`
    /// (the prepass depth, converted here to reversed depth).
    pub(crate) fn bind_scene(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView, depth: &wgpu::TextureView, size: wgpu::Extent3d,
        planar: Option<&wgpu::TextureView>, projection: glam::Mat4, far: f32,
    ) {
        let live: Vec<u64> = self.frame.iter().map(|&(_, k)| k).filter(|k| self.instances.get(k).is_some_and(|i| i.scene.iter().any(|(_, s)| *s != SceneTexture::ShadowMask))).collect();
        if live.is_empty() {
            return;
        }
        let needs_depth = live.iter().any(|k| self.instances[k].scene.iter().any(|(_, s)| *s == SceneTexture::ReversedDepth));
        let reversed = needs_depth.then(|| self.reversed_depth(gpu, encoder, depth, size));
        let needs_native = live.iter().any(|k| self.instances[k].scene.iter().any(|(_, kind)|
            matches!(kind, SceneTexture::PrimaryLogLuv | SceneTexture::CameraDepthAlpha)));
        let native = needs_native.then(|| self.native_primary.get_or_insert_with(|| native_primary::Targets::new(gpu))
            .render(gpu, encoder, color, depth, size, projection, far));
        let needs_packed = live.iter().any(|k| self.instances[k].scene.iter()
            .any(|(_,kind)| *kind==SceneTexture::NativePackedDepth));
        let packed=needs_packed.then(||self.native_packed_depth.get_or_insert_with(||native_motion_depth::MotionDepth::new(gpu))
            .encode(gpu,encoder,depth,size));
        let needs_planar = live.iter().any(|k| self.instances[k].scene.iter()
            .any(|(_,s)| *s==SceneTexture::PlanarColor));
        let planar = planar.filter(|_|needs_planar).map(|src|self.native_planar
            .get_or_insert_with(||native_planar::PlanarMips::new(gpu)).render(gpu,encoder,src,size));
        for k in live {
            let i = self.instances.get_mut(&k).expect("live instance");
            let mut changed = false;
            i.missing_required_scene_view = false;
            for &(slot, kind) in &i.scene {
                let view = match kind {
                    SceneTexture::Color => color.clone(),
                    SceneTexture::PrimaryLogLuv => native.as_ref().expect("primary attachments")[0].clone(),
                    SceneTexture::CameraDepthAlpha => native.as_ref().expect("primary attachments")[1].clone(),
                    SceneTexture::NativePackedDepth => packed.as_ref().expect("current packed camera depth").clone(),
                    SceneTexture::PlanarColor => {
                        let Some(view) = planar.as_ref() else {
                            // A receiver cannot reuse a previous frame's view.
                            i.missing_required_scene_view = true;
                            continue;
                        };
                        view.clone()
                    }
                    SceneTexture::NativeSunAtlasDepth | SceneTexture::NativeSunAtlasLookup => {
                        let Some((_, frame)) = self.native_sun_frame.as_ref().filter(|(owner, _)| *owner == (k >> 32) as u32) else {
                            i.missing_required_scene_view = true;
                            continue;
                        };
                        if kind == SceneTexture::NativeSunAtlasDepth {
                            frame.depth.clone()
                        } else { frame.lookup.clone() }
                    }
                    SceneTexture::ReversedDepth => reversed.clone().expect("reversed depth"),
                    // Bound before the opaque stage.
                    SceneTexture::ShadowMask => continue,
                };
                if i.views.get(&slot) != Some(&view) {
                    i.views.insert(slot, view);
                    changed = true;
                }
            }
            if changed {
                i.groups = groups(gpu, &i.package, &i.buffers, &i.views, &i.samplers);
            }
        }
    }

    fn deform_pipelines(&mut self, gpu: &Gpu) -> Result<&DeformPipelines> {
        if self.deform.is_none() {
            let d = &gpu.device;
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None }, count: None };
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("program deform"),
                entries: &[
                    wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(32) }, count: None },
                    storage(1, false),
                    storage(2, true),
                    storage(3, true),
                    storage(4, true),
                ],
            });
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("program deform"), source: wgpu::ShaderSource::Wgsl(DEFORM.into()) });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program deform"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = |entry: &str| d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("program deform"), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: None });
            let (morph, skin) = (pipeline("morph"), pipeline("skin"));
            crate::pipeline::Validation::new(scope.pop()).context("program deform pipelines")?;
            self.deform = Some(DeformPipelines { layout, morph, skin });
        }
        Ok(self.deform.as_ref().expect("created above"))
    }

    fn deform_instance(&mut self, gpu: &Gpu, package: &Package, k: &PackageSkin, joints: usize) -> Result<Deform> {
        let d = &gpu.device;
        let region = u64::from(package.vertex_count) * 16;
        let outputs: Vec<(usize, u64)> = [Some(k.spec.positions), k.spec.normals, k.spec.tangents].into_iter().flatten().enumerate().map(|(n, i)| (i as usize, n as u64 * region)).collect();
        let out = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program deformed vertices"), size: region.max(16) * outputs.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let palette = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program palette"), size: 64 * joints as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let params = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program deform params"), size: DEFORM_STRIDE * (1 + k.morphs.len() as u64), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let pipes = self.deform_pipelines(gpu)?;
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("program deform"),
            layout: &pipes.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &params, offset: 0, size: wgpu::BufferSize::new(32) }) },
                wgpu::BindGroupEntry { binding: 1, resource: out.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: k.influences.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: palette.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: k.deltas.as_entire_binding() },
            ],
        });
        Ok(Deform { out, outputs, palette, params, bind })
    }

    /// Deform this frame's skinned and blend-shape draws (before any
    /// program draw is recorded).
    pub(crate) fn deform(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder) {
        let Some(pipes) = self.deform.as_ref() else { return };
        let mut jobs = Vec::new();
        for &(_, key) in &self.frame {
            let Some(i) = self.instances.get(&key) else { continue };
            let (Some(df), Some(k)) = (&i.deform, &i.package.skin) else { continue };
            for &(s, offset) in &df.outputs {
                let base = &i.package.streams[s].0;
                encoder.copy_buffer_to_buffer(base, 0, &df.out, offset, base.size());
            }
            let pose = i.spec.skin.clone().unwrap_or_default();
            let flags = u32::from(k.spec.normals.is_some()) | (u32::from(k.spec.tangents.is_some()) << 1) | (u32::from(k.skinned && !pose.palette.is_empty()) << 2);
            if !pose.palette.is_empty() {
                let n = pose.palette.len().min((df.palette.size() / 64) as usize);
                gpu.queue.write_buffer(&df.palette, 0, bytemuck::cast_slice(&pose.palette[..n]));
            }
            // Element offsets of the normal and tangent regions (the morph
            // pass bounds vertex indices by the first).
            let at = |i: Option<u32>| i.and_then(|i| df.outputs.iter().find(|(s, _)| *s == i as usize)).map_or(0, |(_, o)| (o / 16) as u32);
            let base = DeformParams { count: i.package.vertex_count, flags, weight: 0., first: 0, normals: at(k.spec.normals).max(i.package.vertex_count), tangents: at(k.spec.tangents), pad: [0; 2] };
            let mut entries = vec![(base, false)];
            for &(m, weight) in &pose.morphs {
                if let Some(&(first, count)) = k.morphs.get(m as usize).filter(|_| weight != 0.) {
                    entries.push((DeformParams { count, weight, first, ..base }, true));
                }
            }
            for (n, (p, _)) in entries.iter().enumerate() {
                gpu.queue.write_buffer(&df.params, n as u64 * DEFORM_STRIDE, bytemuck::bytes_of(p));
            }
            jobs.push((key, entries));
        }
        if jobs.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("program deform"), timestamp_writes: None });
        for (key, entries) in &jobs {
            let df = self.instances[key].deform.as_ref().expect("deformed instance");
            // Blend shapes first, then skinning (entry 0).
            pass.set_pipeline(&pipes.morph);
            for (n, (p, _)) in entries.iter().enumerate().skip(1) {
                pass.set_bind_group(0, &df.bind, &[(n as u64 * DEFORM_STRIDE) as u32]);
                pass.dispatch_workgroups(p.count.div_ceil(64).min(65535), 1, 1);
            }
            pass.set_pipeline(&pipes.skin);
            pass.set_bind_group(0, &df.bind, &[0]);
            pass.dispatch_workgroups(entries[0].0.count.div_ceil(64).min(65535), 1, 1);
        }
    }

    /// Whether this frame's draws sample the sun shadow mask.
    pub(crate) fn needs_shadow_mask(&self) -> bool {
        self.frame.iter().any(|(_, k)| self.instances.get(k).is_some_and(|i| i.scene.iter().any(|(_, s)| *s == SceneTexture::ShadowMask)))
    }

    /// Draw the sun shadow mask of the prepass depth bound in `frame_bind`
    /// (the PBR frame group) and bind it to the draws that sample it.
    pub(crate) fn bind_shadow_mask(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, frame_layout: &wgpu::BindGroupLayout, frame_bind: &wgpu::BindGroup, size: wgpu::Extent3d) -> Result<()> {
        let d = &gpu.device;
        if self.shadow_mask.is_none() {
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("sun shadow mask"), source: wgpu::ShaderSource::Wgsl(crysirror_shaders::sun_shadow_mask().into()) });
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("sun shadow mask"), bind_group_layouts: &[Some(frame_layout)], immediate_size: 0 });
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("sun shadow mask"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_shadow_mask"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_shadow_mask"), targets: &[Some(wgpu::TextureFormat::R8Unorm.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
            });
            crate::pipeline::Validation::new(scope.pop()).context("sun shadow mask pipeline")?;
            self.shadow_mask = Some(ShadowMask { pipeline, target: None });
        }
        let mask = self.shadow_mask.as_mut().expect("created above");
        if mask.target.as_ref().is_none_or(|(s, _)| *s != size) {
            let t = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("sun shadow mask"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            mask.target = Some((size, t.create_view(&Default::default())));
        }
        let target = mask.target.as_ref().expect("target").1.clone();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&mask.pipeline);
            pass.set_bind_group(0, frame_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let live: Vec<u64> = self.frame.iter().map(|&(_, k)| k).collect();
        for k in live {
            let Some(i) = self.instances.get_mut(&k) else { continue };
            let mut changed = false;
            for &(slot, kind) in &i.scene {
                if kind == SceneTexture::ShadowMask && i.views.get(&slot) != Some(&target) {
                    i.views.insert(slot, target.clone());
                    changed = true;
                }
            }
            if changed {
                i.groups = groups(gpu, &i.package, &i.buffers, &i.views, &i.samplers);
            }
        }
        Ok(())
    }

    fn reversed_depth(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView, size: wgpu::Extent3d) -> wgpu::TextureView {
        let d = &gpu.device;
        let copy = self.depth_copy.get_or_insert_with(|| {
            // Filterable 32-bit float when the device allows it.
            let format = if d.features().contains(wgpu::Features::FLOAT32_FILTERABLE) { wgpu::TextureFormat::R32Float } else { wgpu::TextureFormat::R16Float };
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("program depth copy"),
                entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }],
            });
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("program depth copy"), source: wgpu::ShaderSource::Wgsl(DEPTH_COPY.into()) });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program depth copy"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("program depth copy"),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[Some(format.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
            });
            DepthCopy { pipeline, layout, format, target: None }
        });
        if copy.target.as_ref().is_none_or(|(s, _)| *s != size) {
            let t = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("program reversed depth"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: copy.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            copy.target = Some((size, t.create_view(&Default::default())));
        }
        let target = copy.target.as_ref().expect("target").1.clone();
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("program depth copy"), layout: &copy.layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) }] });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program reversed depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&copy.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        target
    }

    pub(crate) fn draw_count(&self) -> usize {
        self.frame.len()
    }

    pub(crate) fn has_transparent(&self) -> bool {
        self.frame.iter().any(|(q, _)| *q > 2500)
    }

    /// Whether opaque draws write depth (for the prepass stage).
    pub(crate) fn has_depth(&self) -> bool {
        self.frame.iter().any(|(_, k)| self.instances.get(k).is_some_and(|i| i.depth_pipeline.is_some()))
    }

    /// Record the opaque draws' depth into the prepass depth.
    pub(crate) fn draw_depth<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.record(pass,None, |q, i| (q <= 2500).then_some(i.depth_pipeline).flatten());
    }

    /// Record the opaque (queue ≤ 2500) or transparent draws.
    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, transparent: bool, frame:&'a wgpu::BindGroup) {
        self.record(pass,Some(frame), |q, i| (i.package.target==program::ProgramTarget::Scene
            && (q > 2500) == transparent).then_some(i.pipeline));
    }

    pub(crate) fn draw_sky<'a>(&'a self,pass:&mut wgpu::RenderPass<'a>,planar:bool)->bool {
        let target=if planar{program::ProgramTarget::PlanarSky}else{program::ProgramTarget::PrimarySky};
        let ready=self.frame.iter().any(|(_,key)|self.instances.get(key)
            .is_some_and(|i|i.package.target==target && !i.missing_required_scene_view));
        if ready {
            self.record(pass,None,|_,i|(i.package.target==target).then_some(i.pipeline));
        }
        ready
    }

    fn record<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, frame:Option<&'a wgpu::BindGroup>, pick: impl Fn(u16, &Instance) -> Option<u64>) {
        for &(queue, key) in &self.frame {
            let Some(i) = self.instances.get(&key) else { continue };
            if i.missing_required_scene_view { continue; }
            let Some(pipeline) = pick(queue, i).and_then(|p| self.pipelines.get(&p)) else { continue };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &i.groups[0], &[]);
            pass.set_bind_group(1, &i.groups[1], &[]);
            if i.package.surface_sun {pass.set_bind_group(2,frame.expect("transparent world shadows"),&[]);}
            if let Some(batch) = &i.billboards {
                let size = u64::from(batch.count) * 16;
                for slot in 0..i.package.streams.len() {
                    let start = slot as u64 * size;
                    pass.set_vertex_buffer(slot as u32, batch.buffer.slice(start..start+size));
                }
                pass.draw(0..batch.count,0..1);
                continue;
            }
            for (slot, (buffer, _, _)) in i.package.streams.iter().enumerate() {
                match i.deform.as_ref().and_then(|d| d.outputs.iter().find(|(s, _)| *s == slot).map(|(_, o)| (&d.out, *o))) {
                    Some((out, offset)) => pass.set_vertex_buffer(slot as u32, out.slice(offset..offset + buffer.size())),
                    None => pass.set_vertex_buffer(slot as u32, buffer.slice(..)),
                }
            }
            match &i.package.index {
                Some((buffer, count)) => {
                    pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*count, 0, 0..1);
                }
                None => pass.draw(0..i.package.vertex_count, 0..1),
            }
        }
    }
}

fn groups(gpu: &Gpu, package: &Package, buffers: &[((u32, u32), wgpu::Buffer)], views: &HashMap<(u32, u32), wgpu::TextureView>, samplers: &HashMap<(u32, u32), wgpu::Sampler>) -> [wgpu::BindGroup; 2] {
    [0u32, 1].map(|g| {
        let entries: Vec<wgpu::BindGroupEntry<'_>> = package
            .bindings
            .iter()
            .filter(|b| b.slot().0 == g)
            .map(|b| {
                let slot = b.slot();
                let resource = match b {
                    BindingLayout::Uniform { .. } | BindingLayout::Storage { .. } => buffers.iter().find(|(s, _)| *s == slot).expect("program buffer").1.as_entire_binding(),
                    BindingLayout::Texture { .. } => wgpu::BindingResource::TextureView(&views[&slot]),
                    BindingLayout::Sampler { .. } => wgpu::BindingResource::Sampler(&samplers[&slot]),
                };
                wgpu::BindGroupEntry { binding: slot.1, resource }
            })
            .collect();
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("program group"), layout: &package.layouts[g as usize], entries: &entries })
    })
}

/// IEEE binary16 bits of a finite f32 (round to nearest).
fn half_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = b & 0x7f_ffff;
    if exp <= 0 {
        return sign;
    }
    if exp >= 31 {
        return sign | 0x7c00;
    }
    let half = sign | ((exp as u16) << 10) | ((mant >> 13) as u16);
    if mant & 0x1000 != 0 { half + 1 } else { half }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Vec3, Vec4};

    #[test]
    #[ignore = "requires GPU; replace a program texture with two live consumers"]
    fn retire_replaced_program_images() -> Result<()> {
        let gpu = pollster::block_on(Gpu::request(&wgpu::Instance::default(), None))?;
        let temp = tempfile::tempdir()?;
        let mut assets = Assets::new(temp.path())?;
        let client = ClientId(1);
        assets.register(client, "")?;
        let mut r = ProgramRenderer::default();
        let package = program::ProgramPackage {
            vertex: "@vertex fn vs_main(@location(0) p:vec4f)->@builtin(position) vec4f{return p;}".into(),
            fragment: "@group(1) @binding(0) var img:texture_2d<f32>; @fragment fn fs_main()->@location(0) vec4f{return textureLoad(img,vec2i(0),0);}".into(),
            streams: vec![program::VertexStream { stride:16, attributes:vec![program::Attribute {
                location:0, format:program::AttributeFormat::Float32x4, offset:0,
            }], bytes:[0,48] }],
            indices:None, vertex_count:3, skin:None,
            bindings:vec![BindingLayout::Texture { group:1,binding:0,dim:TextureKind::D2,sample:TextureSample::Float }],
        };
        let path = "__crysirror/test/surface.glb";
        assets.register_generated(client, path, program::encode_package(&package,&[0;48])?)?;
        let mut spec = ProgramSpec {
            package:path.into(),uniforms:vec![],samplers:vec![],shared: Vec::new(), skin:None,queue:2000,
            textures:vec![program::TextureData { group:1,binding:0,image:None,srgb:false,fallback:[0.;4],scene:None,bottom_up:true }],
            state:program::ProgramState {blend:None,write_mask:15,depth_compare:Compare::LessEqual,depth_write:true,cull:Cull::None,depth_bias:0,depth_bias_slope:0.},
        };
        for i in 0..16 {
            let name = format!("__crysirror/test/image{i}.glb");
            let surface = crysirror_image::ImageSurface { width:64,height:64,rgba:vec![i;64*64*4] };
            let bytes = if i % 2 == 0 {
                program::encode_rgba_texture(&surface)?
            } else {
                program::encode_texture(&crysirror_image::encode_png(&surface)?)?
            };
            assets.register_generated(client,&name,bytes)?;
            spec.textures[0].image = Some(name);
            r.instance(&gpu,&mut assets,1,7,&spec,1)?;
            if i == 0 {
                r.instance(&gpu,&mut assets,1,8,&spec,1)?;
            }
            r.retire_unbound_views();
            assert_eq!(r.images.len(), if i == 0 {1} else {2});
            assert!(r.images.values().any(|v| v == &r.instances[&8].views[&(1,0)]));
        }
        r.instances.remove(&8);
        r.retire_unbound_views();
        assert_eq!(r.images.len(),1);
        assert_eq!(r.images.values().next().unwrap(),&r.instances[&7].views[&(1,0)]);
        r.instances.clear();
        r.retire_unbound_views();
        assert!(r.images.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires real GPU; deformed vertex readback"]
    fn blend_shapes_then_skinning_deform_the_drawn_positions() {
        let gpu = pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut assets = Assets::new(temp.path()).unwrap();
        assets.register(ClientId(1), "").unwrap();
        // Three vertices; vertex 1 gains +y from blend shape 0, then joint 0
        // translates by +10 x and joint 1 scales by 2.
        let mut bin = Vec::new();
        for p in [[1f32, 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]] {
            bin.extend_from_slice(bytemuck::cast_slice(&p));
        }
        let joints_at = bin.len() as u32;
        for j in [[0u32, 0, 0, 0], [0, 1, 0, 0], [1, 0, 0, 0]] {
            bin.extend_from_slice(bytemuck::cast_slice(&j));
        }
        let weights_at = bin.len() as u32;
        for w in [[1f32, 0., 0., 0.], [0.5, 0.5, 0., 0.], [1., 0., 0., 0.]] {
            bin.extend_from_slice(bytemuck::cast_slice(&w));
        }
        let morph_at = bin.len() as u32;
        bin.extend_from_slice(&1u32.to_le_bytes());
        bin.extend_from_slice(bytemuck::cast_slice(&[0f32, 1., 0., 0., 0., 0., 0., 0., 0.]));
        let package = program::ProgramPackage {
            vertex: "@vertex fn vs_main(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> { return p; }".into(),
            fragment: "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }".into(),
            streams: vec![program::VertexStream { stride: 16, attributes: vec![program::Attribute { location: 0, format: program::AttributeFormat::Float32x4, offset: 0 }], bytes: [0, 48] }],
            indices: None,
            vertex_count: 3,
            bindings: Vec::new(),
            skin: Some(program::ProgramSkin { positions: 0, normals: None, tangents: None, joints: [joints_at, weights_at], weights: [weights_at, morph_at], morphs: vec![[morph_at, morph_at + 40]] }),
        };
        let path = "__crysirror/test/deform.glb";
        assets.register_generated(ClientId(1), path, program::encode_package(&package, &bin).unwrap()).unwrap();
        let spec = ProgramSpec {
            package: path.into(),
            uniforms: Vec::new(),
            textures: Vec::new(),
            samplers: Vec::new(),
            state: program::ProgramState { blend: None, write_mask: 15, depth_compare: Compare::LessEqual, depth_write: true, cull: Cull::None, depth_bias: 0, depth_bias_slope: 0. },
            queue: 2000,
            shared: Vec::new(), skin: Some(program::SkinPose {
                palette: vec![Mat4::from_translation(Vec3::new(10., 0., 0.)).to_cols_array(), Mat4::from_scale(Vec3::splat(2.)).to_cols_array()],
                morphs: vec![(0, 0.5)],
            }),
        };
        let mut r = ProgramRenderer::default();
        r.instance(&gpu, &mut assets, 1, 7, &spec, 1).unwrap();
        r.frame = vec![(2000, 7)];
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        r.deform(&gpu, &mut encoder);
        let out = &r.instances[&7].deform.as_ref().unwrap().out;
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 48, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        encoder.copy_buffer_to_buffer(out, 0, &read, 0, 48);
        gpu.queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = read.slice(..).get_mapped_range().unwrap();
        let v: &[[f32; 4]] = bytemuck::cast_slice(&data);
        let expected = [Vec4::new(11., 0., 0., 1.), Vec4::new(5., 2.25, 0., 1.), Vec4::new(0., 0., 2., 1.)];
        for (got, want) in v.iter().map(|g| Vec4::from_array(*g)).zip(expected) {
            assert!(got.abs_diff_eq(want, 1e-5), "{got} != {want}");
        }
    }

    #[test]
    fn helper_programs_validate() {
        crate::effect::validate(&crysirror_shaders::sun_shadow_mask(), "sun shadow mask").unwrap();
        crate::effect::validate(super::DEPTH_COPY, "program depth copy").unwrap();
        crate::effect::validate(super::DEFORM, "program deform").unwrap();
    }
}
