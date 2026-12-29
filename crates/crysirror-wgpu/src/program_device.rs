// SPDX-License-Identifier: MPL-2.0
//! The GPU [`ProgramDevice`]: client-scoped RGBA8 surfaces with Stencil8
//! planes on the presenter's device, and draws of GLSL programs translated
//! by `crysirror_shaders::glsl_program::translate_top_left` (glslang ->
//! SPIR-V -> naga -> WGSL) with the kzgpu device's pipeline state. Each run
//! records one command stream; reads copy into staging buffers mapped after
//! the final submission, and CPU edits fence, read, edit and write back in
//! order. Validation failures are returned as errors, never panics.
//!
//! Native consoles resolve both modules against their offline library before
//! creating a pipeline. Missing script pairs return an adapter error.
use super::Gpu;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{
    AttributeValues, Blend, BlendFactor, BlendOp, DeviceOp, EditTarget, Primitive, ProgramDevice,
    ProgramDeviceProvider, ProgramDraw, ProgramSource, SamplerDesc, Stencil, SurfaceId, SurfaceLevel, Wrap,
};
use crysirror_core::state::ClientId;
use crysirror_shaders::{
    glsl_filter::Scalar,
    glsl_program::{self, TextureKind},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
};
use wgpu::util::DeviceExt;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const STENCIL: wgpu::TextureFormat = wgpu::TextureFormat::Stencil8;
const MAX_PROGRAMS: usize = 256;

type Prepare = dyn Fn(&str, &str) -> Result<(), String> + Send + Sync;

/// Hands out one device per client over the presenter's GPU.
pub struct ProgramDevices {
    prepare: Option<Arc<Prepare>>,
    gpu: Arc<Gpu>,
}
impl ProgramDevices {
    pub fn new(gpu: Arc<Gpu>) -> Arc<Self> {
        Arc::new(Self { gpu, prepare: None })
    }
    /// Only switch a client away from CPU surfaces if its entire built-in
    /// library is available. Never split a surface history across devices.
    pub fn precompiled(
        gpu: Arc<Gpu>,
        prepare: impl Fn(&str, &str) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        for (name, vs, fs) in crysirror_shaders::kzgpu::PROGRAMS {
            let p = glsl_program::translate_console(vs, fs).with_context(|| format!("Canvas {name}"))?;
            prepare(&p.vertex_wgsl, &p.fragment_wgsl).map_err(|e| anyhow::anyhow!("Canvas {name}: {e}"))?;
        }
        Ok(Arc::new(Self { gpu, prepare: Some(Arc::new(prepare)) }))
    }
}
impl ProgramDeviceProvider for ProgramDevices {
    fn client(self: Arc<Self>, _client: ClientId) -> crysirror_core::Result<Arc<dyn ProgramDevice>> {
        Ok(Arc::new(Device { gpu: self.gpu.clone(), prepare: self.prepare.clone(), state: Mutex::default() }))
    }
}

struct Surf {
    texture: wgpu::Texture,
    /// Every level, for sampling.
    sampled: wgpu::TextureView,
    /// Level 0, for rendering.
    target: wgpu::TextureView,
    size: [u32; 2],
    stencil: Option<(wgpu::Texture, wgpu::TextureView)>,
}
struct Compiled {
    id: u64,
    info: glsl_program::Program,
    literals: glsl_program::ConsoleLiterals,
    vertex: wgpu::ShaderModule,
    fragment: wgpu::ShaderModule,
    textures: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PipeKey {
    program: u64,
    primitive: Primitive,
    blend: Option<Blend>,
    color_write: bool,
    /// 0 none, 1 equal, 2 replace.
    stencil: u8,
    cull_back: bool,
}
#[derive(Default)]
struct State {
    surf: HashMap<SurfaceId, Surf>,
    programs: HashMap<Arc<ProgramSource>, std::result::Result<Arc<Compiled>, String>>,
    next_program: u64,
    pipelines: HashMap<PipeKey, wgpu::RenderPipeline>,
    samplers: HashMap<(bool, [Wrap; 2], bool), wgpu::Sampler>,
    uniforms: Option<wgpu::BindGroupLayout>,
    white: Option<(wgpu::Texture, wgpu::TextureView)>,
}
pub struct Device {
    prepare: Option<Arc<Prepare>>,
    gpu: Arc<Gpu>,
    state: Mutex<State>,
}

fn core(e: impl std::fmt::Display) -> crysirror_core::Error {
    crysirror_core::Error::Io(e.to_string())
}
fn factor(f: BlendFactor) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as W;
    match f {
        BlendFactor::Zero => W::Zero,
        BlendFactor::One => W::One,
        BlendFactor::SrcColor => W::Src,
        BlendFactor::OneMinusSrcColor => W::OneMinusSrc,
        BlendFactor::DstColor => W::Dst,
        BlendFactor::OneMinusDstColor => W::OneMinusDst,
        BlendFactor::SrcAlpha => W::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha => W::OneMinusSrcAlpha,
        BlendFactor::DstAlpha => W::DstAlpha,
        BlendFactor::OneMinusDstAlpha => W::OneMinusDstAlpha,
    }
}
fn component((op, src, dst): (BlendOp, BlendFactor, BlendFactor)) -> wgpu::BlendComponent {
    let operation = match op {
        BlendOp::Add => wgpu::BlendOperation::Add,
        BlendOp::Subtract => wgpu::BlendOperation::Subtract,
        BlendOp::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
        BlendOp::Min => wgpu::BlendOperation::Min,
        BlendOp::Max => wgpu::BlendOperation::Max,
    };
    // Min and max ignore the factors; wgpu requires them to be One.
    let (src, dst) = match op {
        BlendOp::Min | BlendOp::Max => (wgpu::BlendFactor::One, wgpu::BlendFactor::One),
        _ => (factor(src), factor(dst)),
    };
    wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation }
}
fn address(w: Wrap) -> wgpu::AddressMode {
    match w {
        Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
        Wrap::Repeat => wgpu::AddressMode::Repeat,
        Wrap::Mirror => wgpu::AddressMode::MirrorRepeat,
    }
}
fn padded(width: u32, bytes_per_pixel: u32) -> u32 {
    (width * bytes_per_pixel).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

/// A staging copy mapped after submission.
struct Pending {
    buffer: wgpu::Buffer,
    stride: u32,
    size: [u32; 2],
    bpp: u32,
}
impl Pending {
    fn take(self, gpu: &Gpu) -> Result<Vec<u8>> {
        let slice = self.buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        gpu.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(20)) })
            .context("GPU readback completion timeout")?;
        rx.recv_timeout(std::time::Duration::from_secs(5)).context("GPU readback callback missing")??;
        let data = slice.get_mapped_range()?;
        let row = (self.size[0] * self.bpp) as usize;
        let mut out = Vec::with_capacity(row * self.size[1] as usize);
        for r in data.chunks(self.stride as usize).take(self.size[1] as usize) {
            out.extend_from_slice(&r[..row]);
        }
        drop(data);
        self.buffer.unmap();
        Ok(out)
    }
}

struct Run<'a> {
    prepare: Option<&'a Prepare>,
    gpu: &'a Gpu,
    st: &'a mut State,
    enc: Option<wgpu::CommandEncoder>,
    reads: Vec<Pending>,
}
impl Run<'_> {
    fn enc(&mut self) -> &mut wgpu::CommandEncoder {
        let device = &self.gpu.device;
        self.enc.get_or_insert_with(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("program device") }))
    }
    fn submit(&mut self) {
        if let Some(e) = self.enc.take() {
            self.gpu.queue.submit([e.finish()]);
        }
    }
    fn surf(&self, id: SurfaceId) -> Result<&Surf> {
        self.st.surf.get(&id).with_context(|| format!("GPU surface {id} is not resident"))
    }
    fn create(&mut self, id: SurfaceId, mut levels: Vec<SurfaceLevel>) -> Result<()> {
        ensure!(!levels.is_empty(), "GPU surface without levels");
        let [w, h] = [levels[0].width, levels[0].height];
        let max = self.gpu.device.limits().max_texture_dimension_2d;
        ensure!(w > 0 && h > 0 && w <= max && h <= max, "GPU surface size {w}x{h} outside the device limit {max}");
        // The script's StretchBlt result can be an arbitrary non-increasing
        // size. Keep its filtering, then fit that image to the physical level.
        // LOD clamps at the last addressable level (1x1).
        levels.truncate((w.max(h).ilog2()+1) as usize);
        for (n, l) in levels.iter_mut().enumerate() {
            let [width,height]=[(w >> n).max(1), (h >> n).max(1)];
            ensure!(l.rgba.len()==crysirror_image::rgba_len(l.width,l.height)?, "GPU surface level size");
            if [l.width,l.height]!=[width,height] {
                let src=crysirror_image::ImageSurface{width:l.width,height:l.height,rgba:std::mem::take(&mut l.rgba)};
                let dst=if width<=src.width && height<=src.height{
                    crysirror_image::area_resample::reduce(&src,width,height)?
                }else{
                    src.apply_effect(&crysirror_image::effects::ImageEffect::ResizeRegion{
                        source:[0.,0.,src.width as f64,src.height as f64],width,height,bilinear:true,filter:None
                    })?
                };
                *l=SurfaceLevel{width,height,rgba:dst.rgba};
            }
        }
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program surface"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // A new texture has no earlier commands, so queue writes keep order.
        for (n, l) in levels.iter().enumerate() {
            self.gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: n as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &l.rgba,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(l.width * 4), rows_per_image: Some(l.height) },
                wgpu::Extent3d { width: l.width, height: l.height, depth_or_array_layers: 1 },
            );
        }
        let sampled = texture.create_view(&Default::default());
        let target = texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() });
        self.st.surf.insert(id, Surf { texture, sampled, target, size: [w, h], stencil: None });
        Ok(())
    }
    /// Rows into level 0 through a staging buffer, in command order.
    fn upload(&mut self, id: SurfaceId, at: [u32; 2], size: [u32; 2], rgba: &[u8], aspect: wgpu::TextureAspect) -> Result<()> {
        let bpp = if aspect == wgpu::TextureAspect::StencilOnly { 1 } else { 4 };
        let s = self.surf(id)?;
        let w = size[0].min(s.size[0].saturating_sub(at[0]));
        let h = size[1].min(s.size[1].saturating_sub(at[1]));
        ensure!(rgba.len() == (size[0] * size[1] * bpp) as usize, "GPU upload size");
        if w == 0 || h == 0 {
            return Ok(());
        }
        let stride = padded(w, bpp);
        let mut data = vec![0u8; (stride * h) as usize];
        for y in 0..h as usize {
            let src = y * (size[0] * bpp) as usize;
            data[y * stride as usize..][..(w * bpp) as usize].copy_from_slice(&rgba[src..src + (w * bpp) as usize]);
        }
        let buffer = self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("program upload"),
            contents: &data,
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        let texture = match aspect {
            wgpu::TextureAspect::StencilOnly => s.stencil.as_ref().context("stencil plane absent")?.0.clone(),
            _ => s.texture.clone(),
        };
        self.enc().copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
            },
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d { x: at[0], y: at[1], z: 0 }, aspect },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Ok(())
    }
    fn read(&mut self, id: SurfaceId, rect: [u32; 4], aspect: wgpu::TextureAspect) -> Result<Pending> {
        let [x, y, w, h] = rect;
        let s = self.surf(id)?;
        ensure!(x + w <= s.size[0] && y + h <= s.size[1] && w > 0 && h > 0, "capture area outside the target");
        let bpp = if aspect == wgpu::TextureAspect::StencilOnly { 1 } else { 4 };
        let texture = match aspect {
            wgpu::TextureAspect::StencilOnly => s.stencil.as_ref().context("stencil plane absent")?.0.clone(),
            _ => s.texture.clone(),
        };
        let stride = padded(w, bpp);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("program readback"),
            size: u64::from(stride) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        self.enc().copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Ok(Pending { buffer, stride, size: [w, h], bpp })
    }
    /// The stencil plane, created and zeroed when absent.
    fn stencil(&mut self, id: SurfaceId) -> Result<wgpu::TextureView> {
        let s = self.surf(id)?;
        if let Some((_, v)) = &s.stencil {
            return Ok(v.clone());
        }
        let size = s.size;
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program stencil"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: STENCIL,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.enc().begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program stencil clear"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Store }),
            }),
            ..Default::default()
        });
        self.st.surf.get_mut(&id).unwrap().stencil = Some((texture, view.clone()));
        Ok(view)
    }
    fn copy(&mut self, src: SurfaceId, from: [u32; 2], dst: SurfaceId, to: [u32; 2], size: [u32; 2]) -> Result<()> {
        let (s, d) = (self.surf(src)?, self.surf(dst)?);
        let w = size[0].min(s.size[0].saturating_sub(from[0])).min(d.size[0].saturating_sub(to[0]));
        let h = size[1].min(s.size[1].saturating_sub(from[1])).min(d.size[1].saturating_sub(to[1]));
        if w == 0 || h == 0 {
            return Ok(());
        }
        let (st, dt) = (s.texture.clone(), d.texture.clone());
        let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let at = |t, o: [u32; 2]| wgpu::TexelCopyTextureInfo {
            texture: t,
            mip_level: 0,
            origin: wgpu::Origin3d { x: o[0], y: o[1], z: 0 },
            aspect: wgpu::TextureAspect::All,
        };
        if src == dst {
            // A texture cannot be both copy source and destination.
            let tmp = self.scratch([w, h]);
            self.enc().copy_texture_to_texture(at(&st, from), at(&tmp, [0, 0]), extent);
            self.enc().copy_texture_to_texture(at(&tmp, [0, 0]), at(&dt, to), extent);
        } else {
            self.enc().copy_texture_to_texture(at(&st, from), at(&dt, to), extent);
        }
        Ok(())
    }
    fn scratch(&self, size: [u32; 2]) -> wgpu::Texture {
        self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program snapshot"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }
    fn clear(&mut self, id: SurfaceId, color: [f32; 4]) -> Result<()> {
        let view = self.surf(id)?.target.clone();
        let c = color.map(|v| f64::from(v.clamp(0., 1.)));
        self.enc().begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: c[0], g: c[1], b: c[2], a: c[3] }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        Ok(())
    }
    fn clear_stencil(&mut self, id: SurfaceId) -> Result<()> {
        let existed = self.surf(id)?.stencil.is_some();
        let view = self.stencil(id)?;
        if existed {
            self.enc().begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("program stencil clear"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &view,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Store }),
                }),
                ..Default::default()
            });
        }
        Ok(())
    }
    fn edit(&mut self, id: SurfaceId, edit: Box<crysirror_core::service::SurfaceEdit>, check: &dyn Fn() -> crysirror_core::Result<()>) -> Result<()> {
        let [w, h] = self.surf(id)?.size;
        let color = self.read(id, [0, 0, w, h], wgpu::TextureAspect::All)?;
        let had_stencil = self.surf(id)?.stencil.is_some();
        let stencil = if had_stencil { Some(self.read(id, [0, 0, w, h], wgpu::TextureAspect::StencilOnly)?) } else { None };
        self.submit();
        let mut rgba = color.take(self.gpu)?;
        let mut plane = match stencil {
            Some(p) => p.take(self.gpu)?,
            None => vec![0; w as usize * h as usize],
        };
        let before = (!had_stencil).then(|| plane.clone());
        {
            let mut t = EditTarget { width: w, height: h, rgba: &mut rgba, stencil: &mut plane };
            edit(&mut t, check).map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        self.upload(id, [0, 0], [w, h], &rgba, wgpu::TextureAspect::All)?;
        if before.is_none_or(|b| b != plane) {
            self.stencil(id)?;
            self.upload(id, [0, 0], [w, h], &plane, wgpu::TextureAspect::StencilOnly)?;
        }
        Ok(())
    }

    fn program(&mut self, source: &Arc<ProgramSource>) -> Result<Arc<Compiled>> {
        if let Some(p) = self.st.programs.get(source) {
            return p.clone().map_err(|e| anyhow::anyhow!("{e}"));
        }
        let compiled = self.compile(source).map_err(|e| format!("ShaderProgram: {e:#}"));
        if self.st.programs.len() >= MAX_PROGRAMS {
            self.st.programs.clear();
            self.st.pipelines.clear();
        }
        self.st.programs.insert(source.clone(), compiled.clone());
        compiled.map_err(|e| anyhow::anyhow!("{e}"))
    }
    fn compile(&mut self, source: &ProgramSource) -> Result<Arc<Compiled>> {
        let mut literals = glsl_program::ConsoleLiterals::default();
        let info = if let Some(prepare) = self.prepare {
            let p = glsl_program::translate_console(&source.vertex, &source.fragment)?;
            match prepare(&p.vertex_wgsl, &p.fragment_wgsl) {
                Ok(()) => p,
                Err(exact) => {
                    let (variant, values) = glsl_program::translate_console_variant(&source.vertex, &source.fragment)
                        .with_context(|| format!("Canvas exact pair: {exact}; no dynamic variant"))?;
                    prepare(&variant.vertex_wgsl, &variant.fragment_wgsl)
                        .map_err(|e| anyhow::anyhow!("Canvas exact pair: {exact}; dynamic variant: {e}"))?;
                    literals = values;
                    variant
                }
            }
        } else {
            glsl_program::translate_top_left(&source.vertex, &source.fragment)?
        };
        for t in &info.textures {
            ensure!(t.kind == TextureKind::D2, "sampler {} is not a sampler2D", t.name);
        }
        for (k, (_, n)) in info.attribute_types.iter().enumerate() {
            ensure!(*n <= 4, "attribute {} has {n} components", info.attributes[k].0);
        }
        let device = &self.gpu.device;
        let module = |label, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) })
        };
        let vertex = module("program vertex", &info.vertex_wgsl);
        let fragment = module("program fragment", &info.fragment_wgsl);
        let mut entries = Vec::new();
        for t in &info.textures {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: t.texture_binding,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: t.sampler_binding,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
        }
        let textures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("program textures"), entries: &entries });
        let uniforms = self.uniform_layout().clone();
        let layout = self.gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("program layout"),
            bind_group_layouts: &[Some(&uniforms), Some(&textures)],
            immediate_size: 0,
        });
        self.st.next_program += 1;
        Ok(Arc::new(Compiled { id: self.st.next_program, info, literals, vertex, fragment, textures, layout }))
    }
    fn uniform_layout(&mut self) -> &wgpu::BindGroupLayout {
        let device = &self.gpu.device;
        self.st.uniforms.get_or_insert_with(|| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("program uniforms"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                }],
            })
        })
    }
    fn pipeline(&mut self, p: &Compiled, d: &ProgramDraw) -> wgpu::RenderPipeline {
        let s = &d.state;
        let key = PipeKey {
            program: p.id,
            primitive: d.primitive,
            blend: s.blend,
            color_write: s.color_write,
            stencil: match s.stencil {
                Stencil::Off => 0,
                Stencil::Equal(_) => 1,
                Stencil::Replace(_) => 2,
            },
            cull_back: s.cull_back,
        };
        if let Some(pl) = self.st.pipelines.get(&key) {
            return pl.clone();
        }
        let n = p.info.attributes.len();
        let attributes: Vec<wgpu::VertexAttribute> = p
            .info
            .attributes
            .iter()
            .zip(&p.info.attribute_types)
            .enumerate()
            .map(|(k, ((_, location), (scalar, comps)))| wgpu::VertexAttribute {
                format: match (scalar, comps) {
                    (Scalar::Int, 1) => wgpu::VertexFormat::Sint32,
                    (Scalar::Int, 2) => wgpu::VertexFormat::Sint32x2,
                    (Scalar::Int, 3) => wgpu::VertexFormat::Sint32x3,
                    (Scalar::Int, _) => wgpu::VertexFormat::Sint32x4,
                    (_, 1) => wgpu::VertexFormat::Float32,
                    (_, 2) => wgpu::VertexFormat::Float32x2,
                    (_, 3) => wgpu::VertexFormat::Float32x3,
                    _ => wgpu::VertexFormat::Float32x4,
                },
                offset: 16 * k as u64,
                shader_location: *location,
            })
            .collect();
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: (16 * n.max(1)) as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        let strip = matches!(d.primitive, Primitive::LineStrip | Primitive::TriangleStrip);
        let stencil_face = |compare, pass| wgpu::StencilFaceState { compare, fail_op: wgpu::StencilOperation::Keep, depth_fail_op: wgpu::StencilOperation::Keep, pass_op: pass };
        let depth_stencil = match s.stencil {
            Stencil::Off => None,
            st => {
                let (face, write) = match st {
                    Stencil::Equal(_) => (stencil_face(wgpu::CompareFunction::Equal, wgpu::StencilOperation::Keep), 0),
                    _ => (stencil_face(wgpu::CompareFunction::Always, wgpu::StencilOperation::Replace), 0xff),
                };
                Some(wgpu::DepthStencilState {
                    format: STENCIL,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState { front: face, back: face, read_mask: 0xff, write_mask: write },
                    bias: Default::default(),
                })
            }
        };
        let pipeline = self.gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("program pipeline"),
            layout: Some(&p.layout),
            vertex: wgpu::VertexState { module: &p.vertex, entry_point: None, compilation_options: Default::default(), buffers: if n == 0 { &[] } else { &buffers } },
            primitive: wgpu::PrimitiveState {
                topology: match d.primitive {
                    Primitive::Points => wgpu::PrimitiveTopology::PointList,
                    Primitive::Lines => wgpu::PrimitiveTopology::LineList,
                    Primitive::LineStrip => wgpu::PrimitiveTopology::LineStrip,
                    Primitive::Triangles => wgpu::PrimitiveTopology::TriangleList,
                    Primitive::TriangleStrip => wgpu::PrimitiveTopology::TriangleStrip,
                },
                strip_index_format: strip.then_some(wgpu::IndexFormat::Uint32),
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: s.cull_back.then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &p.fragment,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR,
                    blend: s.blend.map(|b| wgpu::BlendState { color: component(b.color), alpha: component(b.alpha) }),
                    write_mask: if s.color_write { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() },
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        self.st.pipelines.insert(key, pipeline.clone());
        pipeline
    }
    fn sampler(&mut self, desc: SamplerDesc, mips: bool) -> wgpu::Sampler {
        let device = &self.gpu.device;
        self.st
            .samplers
            .entry((desc.linear, desc.wrap, mips))
            .or_insert_with(|| {
                let f = if desc.linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("program sampler"),
                    address_mode_u: address(desc.wrap[0]),
                    address_mode_v: address(desc.wrap[1]),
                    mag_filter: f,
                    min_filter: f,
                    // GetSamplerDesc: textures with levels filter linearly between them.
                    mipmap_filter: if mips { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest },
                    ..Default::default()
                })
            })
            .clone()
    }
    fn white(&mut self) -> wgpu::TextureView {
        if let Some((_, v)) = &self.st.white {
            return v.clone();
        }
        let t = self.gpu.device.create_texture_with_data(
            &self.gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("program white"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[255; 4],
        );
        let v = t.create_view(&Default::default());
        self.st.white = Some((t, v.clone()));
        v
    }

    fn draw(&mut self, d: &ProgramDraw) -> Result<()> {
        let p = self.program(&d.program)?;
        let size = self.surf(d.target)?.size;
        let [vw, vh] = d.state.viewport;
        ensure!(vw > 0 && vh > 0 && vw <= size[0] && vh <= size[1], "viewport {vw}x{vh} outside the {}x{} target", size[0], size[1]);
        let mut rect = [0i64, 0, i64::from(vw), i64::from(vh)];
        if let Some([x, y, w, h]) = d.state.scissor {
            let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
            rect = [rect[0].max(x), rect[1].max(y), rect[2].min(x + w), rect[3].min(y + h)];
        }
        if rect[2] <= rect[0] || rect[3] <= rect[1] || d.indices.is_empty() {
            return Ok(());
        }
        // Vertices: one vec4 slot per attribute.
        let n = p.info.attributes.len();
        let count = d.attributes.first().map_or(0, |a| a.1.len());
        ensure!(count <= 1 << 22, "draw vertex budget");
        let mut verts = vec![0u8; count.max(1) * 16 * n.max(1)];
        for (k, ((name, _), (scalar, _))) in p.info.attributes.iter().zip(&p.info.attribute_types).enumerate() {
            let values = d.attribute(name).with_context(|| format!("{name} not found in shader"))?;
            ensure!(values.len() == count, "attribute {name} has {} vertices, not {count}", values.len());
            for i in 0..count {
                let words: [u32; 4] = match (values, scalar) {
                    (AttributeValues::Float(v), Scalar::Float) => v[i].map(f32::to_bits),
                    (AttributeValues::Float(v), Scalar::Int) => v[i].map(|x| (x as i32) as u32),
                    (AttributeValues::Int(v), Scalar::Int) => v[i].map(|x| x as u32),
                    (AttributeValues::Int(v), Scalar::Float) => v[i].map(|x| (x as f32).to_bits()),
                };
                let at = (i * n + k) * 16;
                verts[at..at + 16].copy_from_slice(bytemuck::cast_slice(&words));
            }
        }
        for &i in &d.indices {
            ensure!((i as usize) < count, "index {i} outside the {count} vertices");
        }
        // Uniform block (std140 placement of the translation).
        let mut block = vec![0u8; p.info.block_size as usize];
        for u in &p.info.uniforms {
            let words = p.literals.words(&u.name).unwrap_or_else(|| d.uniform(&u.name));
            let mut put = |off: usize, w: u32| {
                if off + 4 <= block.len() {
                    block[off..off + 4].copy_from_slice(&w.to_le_bytes());
                }
            };
            if u.columns > 0 {
                let rows = u.components / u.columns;
                for element in 0..u.count {
                    for c in 0..u.columns {
                        for r in 0..rows {
                            let word = element * u.components + c * rows + r;
                            if let Some(w) = words.get(word as usize) {
                                put((u.offset + element * u.stride + 16 * c + 4 * r) as usize, *w);
                            }
                        }
                    }
                }
            } else {
                for e in 0..u.count {
                    let stride = if u.count > 1 { u.stride } else { 0 };
                    for c in 0..u.components {
                        if let Some(w) = words.get((e * u.components + c) as usize) {
                            put((u.offset + e * stride + 4 * c) as usize, *w);
                        }
                    }
                }
            }
        }
        let uniform_layout = self.uniform_layout().clone();
        let device = &self.gpu.device;
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("program uniforms"),
            contents: &block,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let ugroup = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("program uniforms"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
        });
        // Textures; a target that is also sampled is read from a snapshot.
        let mut views = Vec::new();
        for t in &p.info.textures {
            let bound = d.textures.iter().find(|x| x.0 == t.name).and_then(|x| x.1);
            let (view, sampler) = match bound {
                None => (self.white(), self.sampler(SamplerDesc::default(), false)),
                Some((id, desc)) if id == d.target => {
                    let snap = self.scratch(size);
                    let src = self.surf(id)?.texture.clone();
                    self.enc().copy_texture_to_texture(src.as_image_copy(), snap.as_image_copy(), wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 });
                    (snap.create_view(&Default::default()), self.sampler(desc, false))
                }
                Some((id, desc)) => {
                    let s = self.surf(id)?;
                    let (view, mips) = (s.sampled.clone(), s.texture.mip_level_count() > 1);
                    (view, self.sampler(desc, mips))
                }
            };
            views.push((t.texture_binding, t.sampler_binding, view, sampler));
        }
        let mut entries = Vec::new();
        for (tb, sb, view, sampler) in &views {
            entries.push(wgpu::BindGroupEntry { binding: *tb, resource: wgpu::BindingResource::TextureView(view) });
            entries.push(wgpu::BindGroupEntry { binding: *sb, resource: wgpu::BindingResource::Sampler(sampler) });
        }
        let tgroup = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("program textures"), layout: &p.textures, entries: &entries });
        let pipeline = self.pipeline(&p, d);
        let stencil = match d.state.stencil {
            Stencil::Off => None,
            Stencil::Equal(r) | Stencil::Replace(r) => Some((self.stencil(d.target)?, r)),
        };
        let device = &self.gpu.device;
        let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program vertices"), contents: &verts, usage: wgpu::BufferUsages::VERTEX });
        let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("program indices"),
            contents: bytemuck::cast_slice(&d.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let target = self.surf(d.target)?.target.clone();
        let mut pass = self.enc().begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program draw"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: stencil.as_ref().map(|(view, _)| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_viewport(0., 0., vw as f32, vh as f32, 0., 1.);
        pass.set_scissor_rect(rect[0] as u32, rect[1] as u32, (rect[2] - rect[0]) as u32, (rect[3] - rect[1]) as u32);
        if let Some((_, r)) = stencil {
            pass.set_stencil_reference(u32::from(r));
        }
        pass.set_bind_group(0, &ugroup, &[]);
        pass.set_bind_group(1, &tgroup, &[]);
        if n > 0 {
            pass.set_vertex_buffer(0, vbuf.slice(..));
        }
        pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..d.indices.len() as u32, 0, 0..1);
        Ok(())
    }

    fn op(&mut self, op: DeviceOp, check: &dyn Fn() -> crysirror_core::Result<()>) -> Result<()> {
        match op {
            DeviceOp::Create { id, levels } => self.create(id, levels),
            DeviceOp::Upload { id, at, size, rgba } => self.upload(id, at, size, &rgba, wgpu::TextureAspect::All),
            DeviceOp::Copy { src, from, dst, to, size } => self.copy(src, from, dst, to, size),
            DeviceOp::Free(id) => {
                self.st.surf.remove(&id);
                Ok(())
            }
            DeviceOp::Clear { target, color } => self.clear(target, color),
            DeviceOp::ClearStencil(id) => self.clear_stencil(id),
            DeviceOp::Draw(d) => self.draw(&d),
            DeviceOp::Edit { target, edit } => self.edit(target, edit, check),
            DeviceOp::Read { target, rect } => {
                let r = self.read(target, rect, wgpu::TextureAspect::All)?;
                self.reads.push(r);
                Ok(())
            }
        }
    }
}

impl Device {
    fn run_ops(&self, ops: Vec<DeviceOp>, check: &dyn Fn() -> crysirror_core::Result<()>) -> Result<Vec<Vec<u8>>> {
        let mut st = self.state.lock().map_err(|_| anyhow::anyhow!("GPU program device poisoned"))?;
        let scope = self.gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut run = Run { gpu: &self.gpu, prepare: self.prepare.as_deref(), st: &mut st, enc: None, reads: Vec::new() };
        let mut result = Ok(());
        for op in ops {
            if let Err(e) = check().map_err(|e| anyhow::anyhow!("{e}")).and_then(|()| run.op(op, check)) {
                result = Err(e);
                break;
            }
        }
        run.submit();
        let reads = std::mem::take(&mut run.reads);
        if let Some(e) = pollster::block_on(scope.pop()) {
            bail!("GPU program device: {e}");
        }
        result?;
        reads.into_iter().map(|r| r.take(&self.gpu)).collect()
    }
}
impl ProgramDevice for Device {
    fn requires_host_thread(&self) -> bool {
        self.prepare.is_some()
    }
    fn backend(&self) -> &'static str {
        "wgpu"
    }
    fn run(&self, ops: Vec<DeviceOp>, check: &dyn Fn() -> crysirror_core::Result<()>) -> crysirror_core::Result<Vec<Vec<u8>>> {
        self.run_ops(ops, check).map_err(|e| core(format!("{e:#}")))
    }
}
