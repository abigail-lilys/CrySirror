// SPDX-License-Identifier: MPL-2.0
//! Layer fragment programs (`LayerFilter::program`): WebGL filter shaders
//! translated by `crysirror_shaders::glsl_filter` and drawn with the layer
//! quad vertex stage. Translated modules and pipelines are cached by source,
//! output form and blend; the parameter buffer and texture bindings of each
//! program draw are rebuilt every frame. Group 0 is the layer image with the
//! program's sampler, group 3 the parameter block and further images.
//!
//! Projected mesh part programs (`MeshProgram`) share this layout; their
//! vertex stage is the layer vertex stage passing vec4 varyings, read from a
//! per-draw second vertex buffer, to `mesh_varying_location`.
use super::*;
use crysirror_scene::layer::LayerProgram;
use crysirror_scene::projected_mesh::MeshProgram;
use std::collections::HashMap;
use wgpu::util::DeviceExt;

type ModuleKey = (blake3::Hash, bool);

pub(super) struct Programs {
    params_layout: wgpu::BindGroupLayout,
    pub(super) empty: wgpu::BindGroup,
    layout: wgpu::PipelineLayout,
    nearest: wgpu::Sampler,
    /// Mesh program samplers by (linear, repeat).
    samplers: HashMap<(bool, bool), wgpu::Sampler>,
    /// Mesh vertex stages by varying count.
    mesh_vertex: HashMap<usize, wgpu::ShaderModule>,
    /// Translated module and parameter block size, or the translation error.
    modules: HashMap<ModuleKey, std::result::Result<(wgpu::ShaderModule, u64), String>>,
    /// By module, blend slot and depth mode (0 none, 1 test, 2 test and
    /// write; mesh programs only).
    pipelines: HashMap<(ModuleKey, usize, u8), wgpu::RenderPipeline>,
    /// This frame's program draws.
    pub(super) frame: Vec<FrameDraw>,
}
pub(super) struct FrameDraw {
    key: (ModuleKey, usize, u8),
    image: wgpu::BindGroup,
    params: wgpu::BindGroup,
    /// A mesh draw's varyings, one vec4 per varying per vertex.
    pub(super) varyings: Option<wgpu::Buffer>,
}
/// Extra program images in group 3 (bindings 1, 3, ...).
const EXTRA_IMAGES: u32 = 7;
/// The layer vertex stage (quad.wgsl `vertex`) passing `n` vec4 varyings
/// (vertex inputs 6..) to their mesh locations; the layer UV, filter slot
/// and sample bounds, which mesh programs do not read, are dropped.
fn mesh_vertex_source(n: usize) -> String {
    use crysirror_shaders::glsl_filter::mesh_varying_location;
    let mut s = String::from(
        "struct Out {\n@builtin(position) position: vec4<f32>,\n@location(1) color: vec4<f32>,\n\
         @location(4) @interpolate(flat) clip_rect: vec4<f32>,\n@location(5) clip_position: vec3<f32>,\n",
    );
    for k in 0..n {
        s.push_str(&format!("@location({}) v{k}: vec4<f32>,\n", mesh_varying_location(k)));
    }
    s.push_str("}\n@vertex fn main(@location(0) position: vec4<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32>, @location(3) filter_slot: f32, @location(4) sample_bounds: vec4<f32>, @location(5) clip_rect: vec4<f32>");
    for k in 0..n {
        s.push_str(&format!(", @location({}) a{k}: vec4<f32>", 6 + k));
    }
    s.push_str(
        ") -> Out {\nvar out: Out;\nout.position = position;\nout.color = color;\nout.clip_rect = clip_rect;\n\
         out.clip_position = vec3<f32>(position.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5 * position.w), position.w);\n",
    );
    for k in 0..n {
        s.push_str(&format!("out.v{k} = a{k};\n"));
    }
    s.push_str("return out;\n}\n");
    s
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}
fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }
}

impl Programs {
    pub(super) fn new(d: &wgpu::Device, texture_layout: &wgpu::BindGroupLayout) -> Self {
        let mut entries = vec![wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        }];
        for k in 0..EXTRA_IMAGES {
            entries.push(texture_entry(1 + 2 * k));
            entries.push(sampler_entry(2 + 2 * k));
        }
        let params_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("layer program inputs"), entries: &entries });
        let empty_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("layer program unused group"), entries: &[] });
        let empty = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("layer program unused group"), layout: &empty_layout, entries: &[] });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer program layout"),
            bind_group_layouts: &[Some(texture_layout), Some(&empty_layout), Some(&empty_layout), Some(&params_layout)],
            immediate_size: 0,
        });
        let nearest = d.create_sampler(&wgpu::SamplerDescriptor { label: Some("layer program nearest"), ..Default::default() });
        Self { params_layout, empty, layout, nearest, samplers: HashMap::new(), mesh_vertex: HashMap::new(), modules: HashMap::new(), pipelines: HashMap::new(), frame: Vec::new() }
    }

    /// Prepares one program draw over `image` with further `extra` images and
    /// returns its index in this frame's list. A program that does not
    /// translate fails the frame; clients translate before submitting.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        d: &wgpu::Device,
        pipelines: &DrawPipelines,
        format: wgpu::TextureFormat,
        linear: &wgpu::Sampler,
        program: &LayerProgram,
        blend: Blend,
        image: &wgpu::TextureView,
        extra: &[&wgpu::TextureView],
    ) -> Result<usize> {
        let premultiplied = premultiplied_blend(blend);
        let key = (blake3::hash(program.glsl.as_bytes()), premultiplied);
        let entry = self.modules.entry(key).or_insert_with(|| match crysirror_shaders::glsl_filter::translate_with(&program.glsl, premultiplied) {
            Ok(p) => Ok((
                d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("layer program"), source: wgpu::ShaderSource::Wgsl(p.wgsl.into()) }),
                u64::from(p.block_size),
            )),
            Err(e) => Err(format!("{e:#}")),
        });
        let (module, block) = match entry {
            Ok(m) => m,
            Err(e) => anyhow::bail!("layer program: {e}"),
        };
        let slot = blend_slot(blend);
        if !self.pipelines.contains_key(&(key, slot, 0)) {
            let (color, alpha) = layer_blend(blend);
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("layer program"),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module: &pipelines.quads.shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<clip_sampling::LayerVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &LAYER_ATTR,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color, alpha }), write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
            });
            self.pipelines.insert((key, slot, 0), pipeline);
        }
        let sampler = if program.nearest { &self.nearest } else { linear };
        let image_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("layer program image"),
            layout: &pipelines.texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(image) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        });
        let mut bytes: Vec<u8> = program.params.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.resize((bytes.len() as u64).max(*block).next_multiple_of(16).max(16) as usize, 0);
        let buffer = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("layer program parameters"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }];
        for k in 0..EXTRA_IMAGES {
            let view = extra.get(k as usize).copied().unwrap_or(image);
            entries.push(wgpu::BindGroupEntry { binding: 1 + 2 * k, resource: wgpu::BindingResource::TextureView(view) });
            entries.push(wgpu::BindGroupEntry { binding: 2 + 2 * k, resource: wgpu::BindingResource::Sampler(sampler) });
        }
        let params_bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("layer program inputs"), layout: &self.params_layout, entries: &entries });
        self.frame.push(FrameDraw { key: (key, slot, 0), image: image_bind, params: params_bind, varyings: None });
        Ok(self.frame.len() - 1)
    }

    /// Prepares one projected mesh part program draw over `images` (one per
    /// declared sampler, with its sampler state) and the part's vertex
    /// `varyings` in drawing order; returns its index in this frame's list.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_mesh(
        &mut self,
        d: &wgpu::Device,
        pipelines: &DrawPipelines,
        format: wgpu::TextureFormat,
        program: &MeshProgram,
        blend: Blend,
        depth: Option<bool>,
        images: &[(&wgpu::TextureView, bool, bool)],
        varyings: &[[f32; 4]],
    ) -> Result<usize> {
        let premultiplied = premultiplied_blend(blend);
        let n = program.varyings.len();
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"mesh\0");
        hasher.update(program.glsl.as_bytes());
        for v in &program.varyings {
            hasher.update(b"\0");
            hasher.update(v.as_bytes());
        }
        let key = (hasher.finalize(), premultiplied);
        let entry = self.modules.entry(key).or_insert_with(|| match crysirror_shaders::glsl_filter::translate_mesh(&program.glsl, &program.varyings, premultiplied) {
            Ok(p) if p.samplers.len() == program.images.len() => Ok((
                d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("mesh program"), source: wgpu::ShaderSource::Wgsl(p.wgsl.into()) }),
                u64::from(p.block_size),
            )),
            Ok(p) => Err(format!("{} samplers declared, {} images bound", p.samplers.len(), program.images.len())),
            Err(e) => Err(format!("{e:#}")),
        });
        let (module, block) = match entry {
            Ok(m) => m,
            Err(e) => anyhow::bail!("mesh program: {e}"),
        };
        let vertex = self.mesh_vertex.entry(n).or_insert_with(|| {
            d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("mesh program vertex"), source: wgpu::ShaderSource::Wgsl(mesh_vertex_source(n).into()) })
        });
        let slot = blend_slot(blend);
        let mode = match depth {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        if !self.pipelines.contains_key(&(key, slot, mode)) {
            let (color, alpha) = layer_blend(blend);
            let attributes: Vec<wgpu::VertexAttribute> = (0..n)
                .map(|k| wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16 * k as u64, shader_location: 6 + k as u32 })
                .collect();
            let mut buffers = vec![Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<clip_sampling::LayerVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &LAYER_ATTR,
            })];
            if n > 0 {
                buffers.push(Some(wgpu::VertexBufferLayout { array_stride: 16 * n as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes }));
            }
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("mesh program"),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState { module: vertex, entry_point: Some("main"), compilation_options: Default::default(), buffers: &buffers },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color, alpha }), write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                // The frame's layer depth buffer, compared as GL_LEQUAL.
                depth_stencil: depth.map(|write| wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
            });
            self.pipelines.insert((key, slot, mode), pipeline);
        }
        for &(_, linear, repeat) in images {
            self.samplers.entry((linear, repeat)).or_insert_with(|| {
                let (address, filter) = (
                    if repeat { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge },
                    if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest },
                );
                d.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("mesh program sampler"),
                    address_mode_u: address,
                    address_mode_v: address,
                    mag_filter: filter,
                    min_filter: filter,
                    ..Default::default()
                })
            });
        }
        let (first, first_linear, first_repeat) = *images.first().context("mesh program without images")?;
        let image_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mesh program image"),
            layout: &pipelines.texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(first) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.samplers[&(first_linear, first_repeat)]) },
            ],
        });
        let mut bytes: Vec<u8> = program.params.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.resize((bytes.len() as u64).max(*block).next_multiple_of(16).max(16) as usize, 0);
        let buffer = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("mesh program parameters"), contents: &bytes, usage: wgpu::BufferUsages::UNIFORM });
        let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }];
        for k in 0..EXTRA_IMAGES {
            let (view, linear, repeat) = images.get(k as usize + 1).copied().unwrap_or((first, first_linear, first_repeat));
            entries.push(wgpu::BindGroupEntry { binding: 1 + 2 * k, resource: wgpu::BindingResource::TextureView(view) });
            entries.push(wgpu::BindGroupEntry { binding: 2 + 2 * k, resource: wgpu::BindingResource::Sampler(&self.samplers[&(linear, repeat)]) });
        }
        let params_bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("mesh program inputs"), layout: &self.params_layout, entries: &entries });
        let varyings = (n > 0).then(|| {
            d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh program varyings"),
                contents: bytemuck::cast_slice(varyings),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        self.frame.push(FrameDraw { key: (key, slot, mode), image: image_bind, params: params_bind, varyings });
        Ok(self.frame.len() - 1)
    }

    pub(super) fn pipeline(&self, index: usize) -> Option<(&wgpu::RenderPipeline, &wgpu::BindGroup, &wgpu::BindGroup, Option<&wgpu::Buffer>)> {
        let f = self.frame.get(index)?;
        Some((self.pipelines.get(&f.key)?, &f.image, &f.params, f.varyings.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use crysirror_scene::projected_mesh::{NO_INNER_ARC, NO_OUTER_ARC, Part, Ramp, RampAddress, Vertex, shade_distance_glyphs, shade_ramp, shade_unit_arcs};

    /// The shared mesh programs translate, with the parameters they are given.
    #[test]
    fn shared_mesh_programs_translate() {
        let part = || Part {
            vertices: vec![Vertex { position: [0., 0., 0.5, 1.], uv: [0.; 2], color: [1.; 4], varyings: Vec::new() }],
            indices: Vec::new(),
            texture: None,
            blend: None,
            add: [0.; 3],
            linear: true,
            program: None,
            depth_test: false,
            depth_write: false,
        };
        let arcs = [[NO_OUTER_ARC[0], NO_OUTER_ARC[1], NO_INNER_ARC[0], NO_INNER_ARC[1]]];
        let (mut arc, mut ramp, mut glyph) = (part(), part(), part());
        shade_unit_arcs(&mut arc, &arcs).unwrap();
        let strip = Ramp { address: RampAddress::Mirror, focus: Some([0.5, 0.]), origin: [0., 1.], extent: [1., 0.] };
        shade_ramp(&mut ramp, &strip, &arcs).unwrap();
        shade_distance_glyphs(&mut glyph, 0.5, 0., 0., 1., [1.; 4], [0.; 4]);
        for part in [arc, ramp, glyph] {
            let program = part.program.unwrap();
            for premultiplied in [false, true] {
                let translated = crysirror_shaders::glsl_filter::translate_mesh(&program.glsl, &program.varyings, premultiplied).unwrap();
                assert_eq!(translated.samplers.len(), program.images.len());
                // An empty block still takes one vector.
                assert_eq!(translated.block_size as usize, (program.params.len() * 4).max(16));
            }
        }
    }
}
