// SPDX-License-Identifier: MPL-2.0
//! Puppet layers (ADR 0029): a [`PuppetFrame`] is drawn into a premultiplied
//! HDR target with stencil masks, then resolved to straight alpha into the
//! layer's texture, which the 2D compositor treats like an image.
//!
//! A frame's offscreen layers ([`PuppetFrame::layers`]) render just in time:
//! the pass ends at the part that composites a layer, the layer renders into
//! the target of its nesting depth (siblings reuse it) and resolves into that
//! depth's output, and the frame resumes with the output as the part's
//! texture, sampled at each fragment's own position.
use crate::puppet_backdrop::{Backdrop, Region};
use bytemuck::{Pod, Zeroable};
use crysirror_puppet::{PartBlend, PuppetFrame};
use std::collections::HashMap;
use std::sync::OnceLock;
use wgpu::util::DeviceExt;

/// Premultiplied part accumulation. Half float where the GPU can render to
/// it; otherwise 8-bit, the precision E-mote's own D3D9 targets use.
pub fn premultiplied_format(adapter: &wgpu::Adapter) -> wgpu::TextureFormat {
    let wide = wgpu::TextureFormat::Rgba16Float;
    let features = adapter.get_texture_format_features(wide);
    if features.allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
        && features.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
    {
        wide
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}
const STENCIL: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
pub const MAX_TARGET: u32 = 4096;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
    screen: [f32; 3],
    alpha_transfer: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BackdropInstance {
    origin: [u32; 2],
    extent: [u32; 2],
    cell: u32,
    grid: [f32; 4],
    /// Cubism blend: colour mode | alpha mode << 8.
    mode: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ClipMode {
    None,
    Inside,
    Outside,
    Coverage,
    InverseCoverage,
}

struct Target {
    size: [u32; 2],
    premul: wgpu::TextureView,
    premul_bind: wgpu::BindGroup,
    stencil: wgpu::TextureView,
}

/// The resolved output of one layer nesting depth.
struct LayerOutput {
    size: [u32; 2],
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Pipeline {
    Part(PartBlend, ClipMode, bool),
    Mask,
    Coverage,
    Resolve { layer: bool, stored: bool },
}

// Fixed, finite set. Per-instance Cubism modes and pixelation parameters
// must go through pipeline_blend before indexing it.
fn variants() -> impl Iterator<Item = Pipeline> {
    let blends = [
        PartBlend::Normal, PartBlend::Add, PartBlend::Subtract, PartBlend::Multiply,
        PartBlend::Screen, PartBlend::Darken, PartBlend::ColorDodge, PartBlend::Overlay,
        PartBlend::HardLight, PIXELATE_PIPELINE, CUBISM_PIPELINE,
    ];
    let clips = [ClipMode::None, ClipMode::Inside, ClipMode::Outside,
        ClipMode::Coverage, ClipMode::InverseCoverage];
    blends.into_iter().flat_map(move |blend| {
        clips.into_iter().flat_map(move |clip| {
            [false, true].map(|stored| Pipeline::Part(blend, clip, stored))
        })
    }).chain([Pipeline::Mask, Pipeline::Coverage])
      .chain([false, true].into_iter().flat_map(|layer| {
          [false, true].map(|stored| Pipeline::Resolve { layer, stored })
      }))
}

pub(super) struct PuppetPipelines {
    device: wgpu::Device,
    shader: OnceLock<wgpu::ShaderModule>,
    layout: wgpu::PipelineLayout,
    backdrop_layout: wgpu::PipelineLayout,
    covered_backdrop_layout: wgpu::PipelineLayout,
    output: wgpu::TextureFormat,
    premul: wgpu::TextureFormat,
    slots: OnceLock<HashMap<Pipeline, OnceLock<wgpu::RenderPipeline>>>,
    timings: crysirror_tasks::profile::Profiler,
}

pub struct PuppetRenderer {
    pipelines: std::sync::Arc<PuppetPipelines>,
    targets: HashMap<String, Target>,
    /// Per layer depth (1-based, index `depth − 1`).
    layer_outputs: Vec<LayerOutput>,
    backdrop: Option<Backdrop>,
    coverage: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

const PIXELATE_PIPELINE: PartBlend = PartBlend::Pixelate { columns: std::num::NonZeroU32::MIN };
/// Every Cubism blend shares a pipeline; the instance carries its modes.
const CUBISM_PIPELINE: PartBlend = PartBlend::Cubism { color: 0, alpha: 0 };

fn pipeline_blend(mode: PartBlend) -> PartBlend {
    match mode {
        PartBlend::Pixelate { .. } => PIXELATE_PIPELINE,
        PartBlend::Cubism { .. } => CUBISM_PIPELINE,
        _ => mode,
    }
}

fn blend_state(b: PartBlend) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
    let keep_alpha = C { src_factor: F::Zero, dst_factor: F::One, operation: O::Add };
    let over = C { src_factor: F::One, dst_factor: F::OneMinusSrcAlpha, operation: O::Add };
    Some(match b {
        PartBlend::Darken | PartBlend::ColorDodge | PartBlend::Overlay | PartBlend::HardLight | PartBlend::Pixelate { .. } | PartBlend::Cubism { .. } => return None, // Shader writes the final premultiplied colour.
        PartBlend::Normal => wgpu::BlendState { color: over, alpha: over },
        PartBlend::Add => wgpu::BlendState { color: C { src_factor: F::One, dst_factor: F::One, operation: O::Add }, alpha: keep_alpha },
        PartBlend::Subtract => wgpu::BlendState {
            color: C { src_factor: F::One, dst_factor: F::One, operation: O::ReverseSubtract },
            alpha: keep_alpha,
        },
        // Premultiplied multiply: src·dst + dst·(1 − a).
        PartBlend::Multiply => wgpu::BlendState { color: C { src_factor: F::Dst, dst_factor: F::OneMinusSrcAlpha, operation: O::Add }, alpha: keep_alpha },
        PartBlend::Screen => wgpu::BlendState { color: C { src_factor: F::OneMinusDst, dst_factor: F::One, operation: O::Add }, alpha: keep_alpha },
    })
}

impl PuppetPipelines {
    pub fn new(
        d: &wgpu::Device, texture_layout: &wgpu::BindGroupLayout,
        output: wgpu::TextureFormat, premul: wgpu::TextureFormat,
        timings: crysirror_tasks::profile::Profiler,
    ) -> Self {
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("puppet"),
            bind_group_layouts: &[Some(texture_layout)],
            immediate_size: 0,
        });
        let backdrop_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("puppet destination blend"),
            bind_group_layouts: &[Some(texture_layout), Some(texture_layout)],
            immediate_size: 0,
        });
        let covered_backdrop_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("puppet destination blend with coverage"),
            bind_group_layouts: &[Some(texture_layout), Some(texture_layout), Some(texture_layout)],
            immediate_size: 0,
        });
        Self {
            device: d.clone(), shader: OnceLock::new(), slots: OnceLock::new(),
            layout, backdrop_layout, covered_backdrop_layout, output, premul, timings,
        }
    }

    pub(super) fn prewarm(&self) {
        for key in variants() {
            self.get(key);
        }
    }

    fn get(&self, key: Pipeline) -> &wgpu::RenderPipeline {
        let slots = self.slots.get_or_init(|| {
            variants().map(|key| (key, OnceLock::new())).collect()
        });
        slots[&key].get_or_init(|| {
            let _span = self.timings.span(0, "puppet.first_use");
            self.create(key)
        })
    }

    fn create(&self, key: Pipeline) -> wgpu::RenderPipeline {
        let d = &self.device;
        let premul = self.premul;
        let shader = self.shader.get_or_init(|| {
            let _span = self.timings.span(0, "puppet.shader_module");
            d.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("puppet"),
                source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::PUPPET.into()),
            })
        });
        let region_origin = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<BackdropInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![3 => Uint32x4, 4 => Uint32, 5 => Float32x4, 6 => Uint32],
        };
        let vertex = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 7 => Float32x3, 8 => Float32x2],
        };
        let face = |compare, pass_op| wgpu::StencilFaceState { compare, fail_op: wgpu::StencilOperation::Keep, depth_fail_op: wgpu::StencilOperation::Keep, pass_op };
        let depth = |compare, pass_op| wgpu::DepthStencilState {
            format: STENCIL,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState { front: face(compare, pass_op), back: face(compare, pass_op), read_mask: 0xff, write_mask: 0xff },
            bias: Default::default(),
        };
        let pipeline = |label: &str, stored: bool, mode: Option<PartBlend>, mask: ClipMode, target: wgpu::ColorTargetState, ds: Option<wgpu::DepthStencilState>| {
            let plain = [Some(vertex.clone())];
            let buffered = [Some(vertex.clone()), Some(region_origin.clone())];
            let covered = matches!(mask, ClipMode::Coverage | ClipMode::InverseCoverage);
            let (vs, fs, layout, buffers) = match (mode, covered) {
                (Some(b), true) if b.reads_destination() => ("vs_backdrop", "fs_destination_covered", &self.covered_backdrop_layout, buffered.as_slice()),
                (Some(b), false) if b.reads_destination() => ("vs_backdrop", "fs_destination", &self.backdrop_layout, buffered.as_slice()),
                (Some(_), true) => ("vs_part", "fs_covered", &self.backdrop_layout, plain.as_slice()),
                (Some(_), false) => ("vs_part", "fs_part", &self.layout, plain.as_slice()),
                (None, true) => ("vs_part", "fs_coverage", &self.layout, plain.as_slice()),
                (None, false) => ("vs_part", "fs_mask", &self.layout, plain.as_slice()),
            };
            let destination_effect = match mode {
                Some(PartBlend::ColorDodge) => 1.,
                Some(PartBlend::Overlay) => 2.,
                Some(PartBlend::HardLight) => 3.,
                Some(PartBlend::Pixelate { .. }) => 4.,
                Some(PartBlend::Cubism { .. }) => 5.,
                _ => 0.,
            };
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor { cache: None,
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: shader, entry_point: Some(vs), buffers, compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some(fs), targets: &[Some(target)], compilation_options: wgpu::PipelineCompilationOptions { constants: &[
                    ("stored_channels", f64::from(stored)),
                    ("saturate_source", f64::from(stored && mode == Some(PartBlend::Normal))),
                    ("invert_coverage", f64::from(mask == ClipMode::InverseCoverage)),
                    ("destination_effect", destination_effect),
                ], ..Default::default() } }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: ds,
                multisample: Default::default(),
                multiview_mask: None,
            })
        };
        match key {
            Pipeline::Part(blend, clip, stored) => {
                let compare = match clip {
                    ClipMode::Inside => wgpu::CompareFunction::Equal,
                    ClipMode::Outside => wgpu::CompareFunction::NotEqual,
                    _ => wgpu::CompareFunction::Always,
                };
                pipeline("puppet part", stored, Some(blend), clip,
                    wgpu::ColorTargetState { format: premul, blend: blend_state(blend), write_mask: wgpu::ColorWrites::ALL },
                    Some(depth(compare, wgpu::StencilOperation::Keep)))
            }
            Pipeline::Mask => pipeline(
                "puppet mask", false, None, ClipMode::None,
                wgpu::ColorTargetState { format: premul, blend: None, write_mask: wgpu::ColorWrites::empty() },
                Some(depth(wgpu::CompareFunction::Always, wgpu::StencilOperation::Replace)),
            ),
            Pipeline::Coverage => pipeline("puppet alpha coverage", false, None, ClipMode::Coverage,
                wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::RED,
                }, None),
            Pipeline::Resolve { layer, stored } => {
                let format = if layer { premul } else { self.output };
                d.create_render_pipeline(&wgpu::RenderPipelineDescriptor { cache: None,
                    label: Some("puppet resolve"),
                    layout: Some(&self.layout),
                    vertex: wgpu::VertexState { module: shader, entry_point: Some("vs_full"), buffers: &[], compilation_options: Default::default() },
                    fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some("fs_unpremultiply"), targets: &[Some(format.into())], compilation_options: wgpu::PipelineCompilationOptions { constants: &[("stored_channels", f64::from(stored))], ..Default::default() } }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                })
            }
        }
    }
}

impl PuppetRenderer {
    pub(super) fn new(pipelines: std::sync::Arc<PuppetPipelines>) -> Self {
        Self {
            pipelines,
            targets: HashMap::new(), layer_outputs: Vec::new(), backdrop: None, coverage: None,
        }
    }

    /// Drops targets of puppet layers that no longer exist.
    pub fn retain(&mut self, keys: &std::collections::BTreeSet<String>) {
        // Offscreen layer targets ("key#depth") follow their puppet layer.
        self.targets.retain(|k, _| keys.contains(k.split_once('#').map_or(k.as_str(), |(base, _)| base)));
        if self.targets.is_empty() { self.backdrop = None; self.coverage = None; self.layer_outputs.clear(); }
    }

    pub(super) fn resource_counts(&self) -> serde_json::Value {
        serde_json::json!({
            "layer_color_targets": self.targets.len(),
            "offscreen_layer_outputs": self.layer_outputs.len(),
            "layer_stencil_targets": self.targets.len(),
            "coverage_targets": usize::from(self.coverage.is_some()),
            "destination_copies": usize::from(self.backdrop.is_some()),
        })
    }

    /// Renders `frame` fitted (aspect preserved, centred) into `output`.
    /// `bind(i)` is the bind group of the frame's texture `i`.
    #[allow(clippy::too_many_arguments)]
    pub fn encode<'a>(
        &mut self,
        d: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        key: &str,
        size: [u32; 2],
        frame: Option<&PuppetFrame>,
        bind: &dyn Fn(u32) -> Option<&'a wgpu::BindGroup>,
        output: &wgpu::TextureView,
    ) -> anyhow::Result<()> {
        self.encode_at(d, enc, texture_layout, sampler, key, 0, size, frame, bind, output)
    }

    /// Renders an offscreen layer at `depth` (≥ 1) into that depth's output.
    #[allow(clippy::too_many_arguments)]
    fn encode_layer<'a>(
        &mut self,
        d: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        key: &str,
        depth: usize,
        size: [u32; 2],
        layer: &PuppetFrame,
        bind: &dyn Fn(u32) -> Option<&'a wgpu::BindGroup>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(depth <= crysirror_puppet::MAX_LAYER_DEPTH, "puppet layer nesting limit");
        // Depths grow one at a time from the frame's own (0).
        if self.layer_outputs.get(depth - 1).is_none_or(|o| o.size != size) {
            let view = Self::layer_view(d, self.pipelines.premul, size);
            let bind = Self::bind_view(d, texture_layout, sampler, &view);
            let output = LayerOutput { size, view, bind };
            if depth > self.layer_outputs.len() {
                self.layer_outputs.push(output);
            } else {
                self.layer_outputs[depth - 1] = output;
            }
        }
        let output = self.layer_outputs[depth - 1].view.clone();
        self.encode_at(d, enc, texture_layout, sampler, key, depth, size, Some(layer), bind, &output)
    }

    fn layer_view(d: &wgpu::Device, format: wgpu::TextureFormat, size: [u32; 2]) -> wgpu::TextureView {
        d.create_texture(&wgpu::TextureDescriptor {
            label: Some("puppet offscreen layer"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }).create_view(&Default::default())
    }

    fn bind_view(d: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, view: &wgpu::TextureView) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("puppet offscreen layer"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_at<'a>(
        &mut self,
        d: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        key: &str,
        depth: usize,
        size: [u32; 2],
        frame: Option<&PuppetFrame>,
        bind: &dyn Fn(u32) -> Option<&'a wgpu::BindGroup>,
        output: &wgpu::TextureView,
    ) -> anyhow::Result<()> {
        let premul_format = self.pipelines.premul;
        let target_key = if depth == 0 { key.to_owned() } else { format!("{key}#{depth}") };
        // Owned while drawing: nested layers borrow the renderer mutably.
        let target = match self.targets.remove(&target_key) {
            Some(t) if t.size == size => t,
            _ => {
                let tex = |label, format, usage| {
                    d.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats: &[],
                    })
                };
                let premul = tex("puppet premultiplied", premul_format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC)
                    .create_view(&Default::default());
                let stencil = tex("puppet stencil", STENCIL, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default());
                let premul_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("puppet premultiplied"),
                    layout: texture_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&premul) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                    ],
                });
                Target { size, premul, premul_bind, stencil }
            }
        };
        let result = self.draw_target(d, enc, texture_layout, sampler, key, depth, size, frame, bind, output, &target);
        self.targets.insert(target_key, target);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_target<'a>(
        &mut self,
        d: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        key: &str,
        depth: usize,
        size: [u32; 2],
        frame: Option<&PuppetFrame>,
        bind: &dyn Fn(u32) -> Option<&'a wgpu::BindGroup>,
        output: &wgpu::TextureView,
        target: &Target,
    ) -> anyhow::Result<()> {
        let stored_channels = frame.is_some_and(|frame| frame.stored_rgb);
        let premul_format = self.pipelines.premul;
        let textures = frame.map_or(0, |f| f.textures.len());
        let layer_of = |texture: u32| (texture as usize).checked_sub(textures);
        // Fit the puppet canvas into the target.
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut ranges = Vec::new();
        let mut regions = Vec::new();
        let mut origins = Vec::new();
        let mut backdrop_extent = [0; 2];
        if let Some(f) = frame {
            let s = (size[0] as f32 / f.size[0]).min(size[1] as f32 / f.size[1]);
            let ox = (size[0] as f32 - f.size[0] * s) * 0.5;
            let oy = (size[1] as f32 - f.size[1] * s) * 0.5;
            for p in &f.parts {
                let cell = p.blend.pixel_cell(size[0]).unwrap_or(1);
                if p.visible && p.blend.reads_destination()
                    && let Some(region) = Region::clipped(&p.positions, [s; 2], [ox, oy], size, cell, stored_channels)
                {
                    backdrop_extent = [0, 1].map(|axis| backdrop_extent[axis].max(region.extent[axis]));
                    let mode = match p.blend {
                        PartBlend::Cubism { color, alpha } => u32::from(color) | u32::from(alpha) << 8,
                        _ => 0,
                    };
                    origins.push(BackdropInstance {
                        origin: region.origin, extent: region.extent, cell,
                        grid: region.grid_coefficients(cell), mode,
                    });
                    regions.push((ranges.len(), region));
                }
                let base = vertices.len() as u32;
                let start = indices.len() as u32;
                let layer = layer_of(p.texture).is_some();
                for i in 0..p.positions.len() {
                    let [x, y] = p.positions[i];
                    let (tx, ty) = ((x * s + ox) / size[0] as f32, (y * s + oy) / size[1] as f32);
                    vertices.push(Vertex {
                        position: [tx * 2. - 1., 1. - ty * 2.],
                        // A layer is sampled where the fragment lies.
                        uv: if layer { [tx, ty] } else { p.uvs[i] },
                        color: p.colors[i],
                        alpha_transfer: p.alpha_transfer.unwrap_or([1., 0.]),
                        screen: p.screen.get(i).copied().unwrap_or_default(),
                    });
                }
                indices.extend(p.indices.iter().map(|i| base + i));
                ranges.push(start..indices.len() as u32);
            }
        }
        let vb = (!vertices.is_empty()).then(|| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("puppet vertices"), contents: bytemuck::cast_slice(&vertices), usage: wgpu::BufferUsages::VERTEX })
        });
        let ib = (!indices.is_empty()).then(|| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("puppet indices"), contents: bytemuck::cast_slice(&indices), usage: wgpu::BufferUsages::INDEX })
        });
        Backdrop::prepare(&mut self.backdrop, d, texture_layout, sampler, premul_format, backdrop_extent);
        let origin_buffer = (!origins.is_empty()).then(|| d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("puppet backdrop origins"), contents: bytemuck::cast_slice(&origins), usage: wgpu::BufferUsages::VERTEX,
        }));
        let mut regions = regions.iter().enumerate().peekable();
        // Each masked part gets its own stencil reference; a new pass with a
        // cleared stencil starts when the 8-bit references run out.
        let mut next_part = 0usize;
        let parts = frame.map_or(&[][..], |f| &f.parts[..]);
        let use_coverage = frame.is_some_and(|f| f.coverage_masks)
            && parts.iter().any(|p| p.visible && !p.masks.is_empty());
        if use_coverage && self.coverage.as_ref().is_none_or(|(view, _)| {
            [view.texture().width(), view.texture().height()] != size
        }) {
            let view = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("puppet mask coverage"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }).create_view(&Default::default());
            let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("puppet mask coverage"),
                layout: texture_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                ],
            });
            self.coverage = Some((view, group));
        }
        let mut resident_masks: Option<&[usize]> = None;
        let mut first = true;
        // The part whose layer must render before the next pass, and the
        // part whose layer the current depth output holds.
        let mut pending_layer: Option<usize> = None;
        let mut layer_ready: Option<usize> = None;
        loop {
            if let Some(i) = pending_layer.take() {
                let f = frame.expect("layer parts come from a frame");
                let layer = &f.layers[layer_of(parts[i].texture).expect("a layer part")];
                self.encode_layer(d, enc, texture_layout, sampler, key, depth + 1, size, layer, bind)?;
                // The layer reused the shared coverage texture.
                resident_masks = None;
                layer_ready = Some(i);
            }
            if use_coverage && let Some(p) = parts.get(next_part)
                && p.visible && !p.masks.is_empty() && resident_masks != Some(&p.masks)
            {
                let (view, _) = self.coverage.as_ref().unwrap();
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("puppet coverage writers"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view, depth_slice: None, resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None,
                });
                if let (Some(vb), Some(ib)) = (&vb, &ib) {
                    pass.set_pipeline(self.pipelines.get(Pipeline::Coverage));
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    for &source in &p.masks {
                        let texture = parts[source].texture;
                        let mt = bind(texture).ok_or_else(|| anyhow::anyhow!("puppet mask texture {texture} not loaded"))?;
                        pass.set_bind_group(0, mt, &[]);
                        pass.draw_indexed(ranges[source].clone(), 0, 0..1);
                    }
                }
                resident_masks = Some(&p.masks);
            }
            // End the previous colour pass before copying. A first-part
            // backdrop must capture the clear performed by the initial pass.
            let captured = regions.peek().filter(|(_, (part, _))| !first && *part == next_part)
                .map(|(slot, (_, region))| {
                    self.backdrop.as_ref().unwrap().capture(enc, target.premul.texture(), region);
                    *slot
                });
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { multiview_mask: None,
                label: Some("puppet parts"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { depth_slice: None,
                    view: &target.premul,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if first { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.stencil,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.), store: wgpu::StoreOp::Store }),
                    stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Store }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            first = false;
            if let (Some(vb), Some(ib)) = (&vb, &ib) {
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            }
            let mut reference = 0u32;
            let mut restart = false;
            while next_part < parts.len() {
                let p = &parts[next_part];
                if !p.visible {
                    next_part += 1;
                    continue;
                }
                let layer = layer_of(p.texture);
                if layer.is_some() && layer_ready != Some(next_part) {
                    pending_layer = Some(next_part);
                    restart = true;
                    break;
                }
                let mut instance = 0;
                if p.blend.reads_destination() {
                    let Some(&(slot, (part, _))) = regions.peek() else {
                        next_part += 1;
                        continue;
                    };
                    if *part != next_part {
                        next_part += 1; // Fully outside the target.
                        continue;
                    }
                    if captured != Some(slot) {
                        restart = true;
                        break;
                    }
                    instance = slot as u32;
                }
                let tex = match layer {
                    Some(_) => &self.layer_outputs[depth].bind,
                    None => bind(p.texture).ok_or_else(|| anyhow::anyhow!("puppet texture {} not loaded", p.texture))?,
                };
                let mode = if p.masks.is_empty() {
                    ClipMode::None
                } else if use_coverage {
                    if resident_masks != Some(&p.masks) {
                        restart = true;
                        break;
                    }
                    if p.invert_mask { ClipMode::InverseCoverage } else { ClipMode::Coverage }
                } else {
                    if reference == 255 {
                        restart = true;
                        break;
                    }
                    reference += 1;
                    pass.set_stencil_reference(reference);
                    pass.set_pipeline(self.pipelines.get(Pipeline::Mask));
                    for m in &p.masks {
                        let mp = &parts[*m];
                        let Some(mt) = bind(mp.texture) else { anyhow::bail!("puppet mask texture {} not loaded", mp.texture) };
                        pass.set_bind_group(0, mt, &[]);
                        pass.draw_indexed(ranges[*m].clone(), 0, 0..1);
                    }
                    if p.invert_mask { ClipMode::Outside } else { ClipMode::Inside }
                };
                pass.set_pipeline(self.pipelines.get(Pipeline::Part(pipeline_blend(p.blend), mode, stored_channels)));
                pass.set_bind_group(0, tex, &[]);
                if p.blend.reads_destination() {
                    pass.set_bind_group(1, &self.backdrop.as_ref().unwrap().bind, &[]);
                    pass.set_vertex_buffer(1, origin_buffer.as_ref().unwrap().slice(..));
                    regions.next();
                }
                if use_coverage && !p.masks.is_empty() {
                    let slot = if p.blend.reads_destination() { 2 } else { 1 };
                    pass.set_bind_group(slot, &self.coverage.as_ref().unwrap().1, &[]);
                }
                pass.draw_indexed(ranges[next_part].clone(), 0, instance..instance + 1);
                next_part += 1;
            }
            if !restart {
                break;
            }
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { multiview_mask: None,
                label: Some("puppet resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { depth_slice: None,
                    view: output,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(self.pipelines.get(Pipeline::Resolve { layer: depth != 0, stored: stored_channels }));
            pass.set_bind_group(0, &target.premul_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(())
    }
}
