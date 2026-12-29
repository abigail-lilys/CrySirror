// SPDX-License-Identifier: MPL-2.0
//! Physically based renderer for `PbrScene` (ADR 0010).
//!
//! Frame graph: 4 sun shadow cascades → 1× depth/normal/motion prepass →
//! SSAO + depth-aware blur → 4×MSAA HDR opaque pass (+ sky) → resolve → TAA
//! (jittered projection, reprojection, YCoCg clamp) → bloom (dual filter) →
//! tonemap into the caller's sRGB target. Image-based lighting uses a GGX-prefiltered equirectangular map,
//! SH9 irradiance and a split-sum BRDF LUT. All GPU objects are rebuilt from
//! logical scene data; none are saved or exposed to VMs.
use crate::Gpu;
use anyhow::{ensure, Context, Result};
use crysirror_asset::pbr::{self as cpu, AlphaMode, PbrMaterial, PbrVertex};
use crysirror_core::state::ClientId;
use crysirror_runtime::assets::Assets;
use crysirror_scene::view::{PbrDrawable, PbrScene, Tonemap};
use glam::{Mat4, Vec3};
use std::{collections::HashMap, sync::Arc};
use wgpu::util::DeviceExt;

#[path = "hdr_probe.rs"]
mod hdr_probe;
mod model_images;
mod smaa;
pub(crate) const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(crate) const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const CASCADES: usize = 4;
const PREFILTER_W: u32 = 1024;
const PREFILTER_MIPS: u32 = 7;
const BLOOM_LEVELS: usize = 6;
const OBJECT_STRIDE: u64 = 256;

/// Rigid built-in shadow vertex position is exactly cascade * model * position.
/// Test only the four side planes in light space (never the camera frustum):
/// off-camera geometry can still shadow visible receivers.  Compare intervals
/// rather than corners so a caster surrounding the volume is kept.
fn rigid_shadow_xy_visible(clip: Mat4, bounds: (Vec3, Vec3)) -> bool {
    let (lo, hi) = bounds;
    if !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() { return true; }
    let center = clip * ((lo + hi) * 0.5).extend(1.0);
    let half = (hi - lo) * 0.5;
    let extent = clip.x_axis.abs() * half.x + clip.y_axis.abs() * half.y + clip.z_axis.abs() * half.z;
    if !center.is_finite() || !extent.is_finite() { return true; }
    // Projective coordinates aren't used by our directional cascades. If a
    // non-affine transform ever reaches this path, don't cull it.
    if extent.w != 0.0 || (center.w - 1.0).abs() > 1e-5 { return true; }
    let margin = 1e-4 * (1.0 + extent.x.max(extent.y));
    center.x.abs() <= 1.0 + extent.x + margin && center.y.abs() <= 1.0 + extent.y + margin
}

#[cfg(test)]
#[test]
fn rigid_shadow_xy_rejects_only_wholly_outside_affine_casters() {
    let b = (Vec3::splat(-0.5), Vec3::splat(0.5));
    let t = |x,y,z| Mat4::from_translation(Vec3::new(x,y,z));
    assert!(rigid_shadow_xy_visible(t(1.5,0.,2000.),b));
    assert!(!rigid_shadow_xy_visible(t(1.51,0.,0.),b));
    assert!(!rigid_shadow_xy_visible(t(0.,-1.51,0.),b));
    assert!(rigid_shadow_xy_visible(t(1.6,0.,0.) * Mat4::from_rotation_z(0.79),b));
    assert!(rigid_shadow_xy_visible(Mat4::IDENTITY,(Vec3::splat(-9.),Vec3::splat(9.))));
    assert!(rigid_shadow_xy_visible(t(3.,0.,0.),(Vec3::NAN,b.1)));
    assert!(rigid_shadow_xy_visible(Mat4::perspective_rh(1.,1.,0.1,100.),b));
}


struct VfxResident {
    generation: u64,
    progress: crysirror_vfx::GpuProgress,
    sim: crate::vfx_gpu::GpuSimulation,
    pending: Option<(crate::vfx_gpu::EncodedBatch, u64)>,
}

fn vfx_draw_metadata(g: &crysirror_vfx::GpuEmitterFrame) -> crysirror_vfx::EmitterFrame {
    crysirror_vfx::EmitterFrame {
        draw_stage:g.emitter.spec.draw_stage,root_priority:g.emitter.spec.root_priority,
        screen:None,screen_uvs:None,
        key: g.key,
        system_key: g.system_key,
        client: g.client,
        emitter_id: g.emitter.spec.id.clone(),
        transform: g.transform,
        space: g.emitter.spec.space,
        render: g.emitter.spec.render.clone(),
        particles: Arc::from([]),
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_vfx(
    gpu: &Gpu,
    renderer: &mut crate::vfx_render::VfxRenderer,
    residents: &mut HashMap<u64, VfxResident>,
    scene: &PbrScene,
    assets: &mut Assets,
    encoder: &mut wgpu::CommandEncoder,
    depth: &wgpu::TextureView,
    view: &crate::vfx_render::VfxView,
) -> Result<()> {
    let _span = assets
        .profiler
        .span(assets.profiler.frame(), "vfx.gpu_prepare_encode");
    renderer.begin_frame(view, scene.vfx_epoch)?;
    let empty = crysirror_vfx::FrameSnapshot::default();
    let frame = scene.vfx.as_deref().unwrap_or(&empty);
    ensure!(scene.vfx.is_some() || scene.emitters.is_empty(),"particle rendering requires an engine VFX snapshot; use Runtime.finish_vfx_offline for offline tools");
    renderer.prepare_cpu(gpu, frame, assets, depth)?;
    let total = frame
        .gpu_emitters
        .iter()
        .map(|g| g.emitter.spec.capacity as usize)
        .sum::<usize>();
    ensure!(
        total + frame.stats.live_particles <= crate::vfx_render::MAX_RENDER_PARTICLES,
        "VFX renderer's shared particle budget exceeded"
    );
    let wanted: std::collections::HashSet<_> = frame.gpu_emitters.iter().map(|g| g.key).collect();
    residents.retain(|key, _| wanted.contains(key));
    for g in &frame.gpu_emitters {
        let new = residents.get(&g.key).is_none_or(|r| {
            r.generation != g.generation
                || r.progress != g.progress
                || r.sim.stats().capacity != g.emitter.spec.capacity
        });
        if new {
            residents.insert(
                g.key,
                VfxResident {
                    generation: g.generation,
                    progress: g.progress.clone(),
                    sim: crate::vfx_gpu::GpuSimulation::new(&gpu.device, g.emitter.spec.capacity)?,
                    pending: None,
                },
            );
        }
        let r = residents.get_mut(&g.key).unwrap();
        let committed = r.sim.stats().committed_tick.unwrap_or(0);
        ensure!(g.tick>=committed,"VFX snapshot predates committed GPU state; reset its runtime/renderer epoch before rewinding");
        let metadata = vfx_draw_metadata(g);
        // Missing asynchronous geometry never stalls simulation. The draw pass
        // owns its actual per-view geometry count once the resource is ready.
        let vertex_count = renderer
            .gpu_vertex_count(gpu, assets, &metadata)?
            .unwrap_or(6);
        let mut steps = vec![];
        let mut births = 0u64;
        for s in g.steps.iter().filter(|s| s.tick > committed) {
            if steps.len() == crate::vfx_gpu::MAX_BATCH_STEPS
                || births + u64::from(s.count) > u64::from(crate::vfx_gpu::MAX_BATCH_SPAWNS)
            {
                break;
            }
            births += u64::from(s.count);
            steps.push(crate::vfx_gpu::SimulationStep {
                tick: s.tick,
                dt: s.dt,
                time: s.time,
                spawn_count: s.count,
                first_id: s.first_id,
                seed: s.seed,
                transform: s.transform,
                eye: view.camera.to_array(),
                vertex_count,
                sort_alpha: false,
                parameters: Some(s.parameters.clone()),
            });
        }
        if let Some(first) = steps.first() {
            if r.sim.stats().committed_tick.is_none() && first.tick > 1 {
                ensure!(
                    g.progress.submitted_tick() > 0,
                    "GPU VFX initial timeline was lost before first submission"
                );
                // Device/renderer replacement restarts derived GPU visuals;
                // that is explicitly diagnosed, never an exact checkpoint.
                r.sim.acknowledge_visual_restart(first.tick)?;
            }
            let last = steps.last().unwrap().tick;
            let token = r
                .sim
                .encode_batch(&gpu.device, encoder, &g.emitter, &steps)?;
            r.pending = Some((token, last));
        } else {
            ensure!(g.tick<=committed,"GPU VFX spawn request exceeds the per-batch work budget or its timeline is missing");
        }
    }
    let metadata = frame
        .gpu_emitters
        .iter()
        .map(vfx_draw_metadata)
        .collect::<Vec<_>>();
    let draws = frame
        .gpu_emitters
        .iter()
        .zip(&metadata)
        .filter_map(|(g, e)| {
            if scene
                .vfx_visible
                .as_ref()
                .is_some_and(|v| !v.contains(&g.system_key))
            {
                return None;
            }
            let r = &residents[&g.key];
            Some(crate::vfx_render::GpuEmitterDraw {
                emitter: e,
                particles: r.sim.draw_particles(),
                indices: r.sim.draw_indices(),
                indirect: r.sim.draw_indirect(),
                capacity: g.emitter.spec.capacity,
            })
        })
        .collect::<Vec<_>>();
    renderer.prepare_gpu(gpu, encoder, &draws, assets, depth)?;
    renderer.finish_frame();
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    view: [[f32; 4]; 4],
    view_proj_nojitter: [[f32; 4]; 4],
    prev_view_proj: [[f32; 4]; 4],
    cascades: [[[f32; 4]; 4]; CASCADES],
    splits: [f32; 4],
    camera_pos: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    env: [f32; 4],
    screen: [f32; 4],
    misc: [f32; 4],
    sh: [[f32; 4]; 9],
    /// x near, y far, z uploaded local lights, w 1/ln(far/near).
    clusters: [f32; 4],
    /// rgb color, a density
    fog_color: [f32; 4],
    /// x height falloff, y base height, z start distance, w max opacity (0 = off)
    fog_params: [f32; 4],
    /// x sun scattering, y sun exponent
    fog_sun: [f32; 4],
    /// x SSR intensity (0 = off), y roughness where SSR has faded out
    ssr: [f32; 4],
    /// Probe slots: [3k] position + intensity, [3k+1] half extent + blend, [3k+2].x parallax.
    probes: [[f32; 4]; 24],
    vsm_view: [[f32; 4]; 4],
    /// x level-0 texel, y levels, z/w depth range along the light.
    vsm: [f32; 4],
    /// x enabled, y pixel footprint per meter of distance.
    vsm2: [f32; 4],
    /// Irradiance volume (ADR 0028): centre + intensity, half extent + enabled, counts.
    gi_center: [f32; 4],
    gi_extent: [f32; 4],
    gi_counts: [f32; 4],
    rt_shadow: [f32; 4],
    /// Toon key light: xyz direction, w intensity; rgb colour.
    toon_dir: [f32; 4],
    toon_color: [f32; 4],
    baked_lighting: [f32; 4],
    planar_vp: [[f32;4];4],
    planar_clip: [f32;4],
    planar_mode: [f32;4],
    material_directional_radiance: [f32;4],
    fog_noise: [f32;4],
    snow_rim:[f32;4],
    snow_scatter:[f32;4],
    snow_angles:[f32;4],
    raster_inverse:[[f32;4];4],
    reduced_fog:[f32;4],
    post_fog_bank:[[f32;4];6],
}
/// Byte offset of the irradiance probes in the shadow-data buffer
/// (after 64 tile matrices and the virtual shadow page table).
const GI_OFFSET: u64 =
    64 * crate::lights::MAX_SHADOW_TILES as u64 + 8 * crate::vsm::TABLE_ENTRIES as u64;
const GI_PROBE_BYTES: u64 = 64;
/// Per-probe 8×8 octahedral distance moments after all probe states
/// (`GI_VIS` in pbr.wgsl): 32 vec4.
const GI_VIS_OFFSET: u64 = GI_OFFSET
    + GI_PROBE_BYTES * crysirror_scene::components::IrradianceVolumeSpec::MAX_PROBES as u64;
const GI_VIS_BYTES: u64 = 512;
const UV_MASK_OFFSET:u64=GI_VIS_OFFSET+GI_VIS_BYTES*crysirror_scene::components::IrradianceVolumeSpec::MAX_PROBES as u64;
/// Probes seeing more back faces than this fraction are inside geometry.
const GI_BACKFACE_LIMIT: f32 = 0.25;
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GiJob {
    probe: [u32; 4],
    faces: [[f32; 4]; 12],
    params: [f32; 4],
}
/// Irradiance volume refresh statistics (ADR 0028).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GiStats {
    pub probes: u32,
    /// Probe refreshes this frame and since the renderer was created.
    pub refreshed: u32,
    pub total_refreshed: u64,
    /// Complete passes over all probes since the last scene change.
    pub sweeps: u32,
    /// True once every probe has had three refreshes with nothing changed.
    pub converged: bool,
}
/// Irradiance volume update state (ADR 0028).
struct GiGpu {
    bgl: wgpu::BindGroupLayout,
    pipe: wgpu::ComputePipeline,
    key: Option<String>,
    /// Refresh order of the current sweep (nearest to the camera first).
    order: Vec<u32>,
    cursor: usize,
    /// Hash of lights, static object transforms, sun and environment.
    scene_hash: u64,
    stats: GiStats,
}
impl GiGpu {
    fn new(d: &wgpu::Device) -> Self {
        let bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gi project"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gi project"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::GI_PROJECT.into()),
        });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gi project"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: None,
            label: Some("gi project"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_project"),
            compilation_options: Default::default(),
        });
        Self {
            bgl,
            pipe,
            key: None,
            order: Vec::new(),
            cursor: 0,
            scene_hash: 0,
            stats: GiStats::default(),
        }
    }
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MarkUniform {
    inv_view_proj: [[f32; 4]; 4],
    light_view: [[f32; 4]; 4],
    camera: [f32; 4],
    params: [f32; 4],
    centers: [[i32; 4]; 8],
}
/// A change of geometry bounds, coverage or bound material invalidates
/// the cached pages intersecting either caster footprint.
#[derive(Clone, Copy, PartialEq)]
struct ShadowCasterState {
    center: Vec3,
    radius: f32,
    dither_step: u8,
    distance_factor: f32,
    material: u64,
}
/// GPU side of the sun's virtual shadow maps (ADR 0027).
struct VsmGpu {
    cache: crate::vsm::PageCache,
    mark_bgl: wgpu::BindGroupLayout,
    mark_pipe: wgpu::ComputePipeline,
    clear_pipe: wgpu::RenderPipeline,
    requests: wgpu::Buffer,
    staging: wgpu::Buffer,
    /// Marks copied this frame (window centres at marking time), mapped after submit.
    copied: Option<Vec<[i32; 2]>>,
    pending: Option<(
        std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
        Vec<[i32; 2]>,
    )>,
    requested: Vec<crate::vsm::PageKey>,
    /// Expand-only depth range along the light (moving casters must not
    /// change the cache key).
    depth: Option<[f32; 2]>,
    /// World bounding sphere of each opaque caster last frame (static/dynamic split).
    bounds: HashMap<u64, ShadowCasterState>,
}
impl VsmGpu {
    fn new(d: &wgpu::Device) -> Self {
        let bytes = 4 * crate::vsm::TABLE_ENTRIES as u64;
        let mark_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vsm mark"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("vsm mark"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::VSM_MARK.into()),
        });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vsm mark"),
            bind_group_layouts: &[Some(&mark_bgl)],
            immediate_size: 0,
        });
        let mark_pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: None,
            label: Some("vsm mark"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_mark"),
            compilation_options: Default::default(),
        });
        let clear = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow page clear"),
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
                    return vec4<f32>(p * 2.0 - 1.0, 1.0, 1.0);
                }"
                .into(),
            ),
        });
        let empty = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let clear_pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some("shadow page clear"),
            layout: Some(&empty),
            vertex: wgpu::VertexState {
                module: &clear,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: None,
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
        });
        Self {
            cache: crate::vsm::PageCache::new(),
            mark_bgl,
            mark_pipe,
            clear_pipe,
            requests: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vsm page requests"),
                size: bytes,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            staging: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vsm page readback"),
                size: bytes,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            copied: None,
            pending: None,
            requested: Vec::new(),
            depth: None,
            bounds: HashMap::new(),
        }
    }
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SsrUniform {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    reproject: [[f32; 4]; 4],
    params: [f32; 4],
    screen: [f32; 4],
    misc: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SsaoUniform {
    proj: [[f32; 4]; 4],
    inv_proj: [[f32; 4]; 4],
    params: [f32; 4],
    screen: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    emissive: [f32; 4],
    params: [f32; 4],
    alpha: [f32; 4],
    uv_transform: [f32; 4],
    surface: [f32; 4],
    effect_params: [[f32; 4]; 4],
    toon: [f32; 4],
    toon_light: [f32; 4],
    toon_shade: [f32; 4],
    shadow_tone_override: [f32; 4],
    line_color: [f32; 4],
    line_params: [[f32; 4]; 2],
    raster: [f32; 4],
    /// Liquid layer: tiling (xy scale, zw offset) and colour (rgb linear,
    /// a 1 when the layer's textures are bound).
    liquid_tiling: [f32; 4],
    liquid_color: [f32; 4],
    indirect: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ShadowUniform {
    view_proj: [[f32; 4]; 4],
    camera_time: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ObjectUniform {
    model: [[f32; 4]; 4],
    normal: [[f32; 4]; 4],
    prev_model: [[f32; 4]; 4],
    skin: [u32; 4],
    /// xy: UV0 offset (`AnimationState::uv_offsets`), z: toon blend-texture
    /// weight (`AnimationState::base_blend`).
    uv: [f32; 4],
    /// Liquid levels of the four regions (`AnimationState::liquid_levels`).
    liquid: [f32; 4],
    // Last 16 bytes of the existing 256-byte object stride; unobserved in production.
    diagnostic: [u32; 4],
}

struct GpuPrim {
    /// Joints (u16x4) + weights (f32x4) stream for skinned primitives.
    skin: Option<wgpu::Buffer>,
    /// `_AUX` (f32x4) stream of static primitives that carry one; drawn by
    /// the opaque `vs_aux` pipelines, other passes ignore it.
    aux: Option<wgpu::Buffer>,
    vertices: wgpu::Buffer,
    vertex_count: usize,
    indices: wgpu::Buffer,
    count: u32,
    material: usize,
    bounds: (Vec3, Vec3),
    /// Cluster DAG of a static primitive (ADR 0026).
    lod: Option<LodPrim>,
}
struct LodPrim {
    /// All clusters' triangles, cluster after cluster.
    indices: wgpu::Buffer,
    clusters: Vec<LodCluster>,
    /// Index count of the leaf level, an upper bound for any cut.
    leaf_indices: u32,
    /// GPU cluster table + source indices for `lod_select.wgsl`.
    gpu_bind: wgpu::BindGroup,
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuCluster {
    start: u32,
    count: u32,
    lod_error: f32,
    parent_error: f32,
    lod_bounds: [f32; 4],
    parent_bounds: [f32; 4],
    bounds: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LodParams {
    eye: [f32; 4],
    planes: [[f32; 4]; 6],
    misc: [f32; 4],
    slots: [u32; 4],
    firsts: [u32; 4],
}
const LOD_PARAMS_STRIDE: u64 = 256;
/// GPU cluster selection state (ADR 0026 step 2).
struct LodGpu {
    bgl0: wgpu::BindGroupLayout,
    bgl1: wgpu::BindGroupLayout,
    pipe: wgpu::ComputePipeline,
    out: wgpu::Buffer,
    args: wgpu::Buffer,
}
impl LodGpu {
    fn new(d: &wgpu::Device) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let storage = |read_only| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let bgl0 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lod select"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<LodParams>() as u64
                        ),
                    },
                ),
                entry(1, storage(false)),
                entry(2, storage(false)),
            ],
        });
        let bgl1 = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lod clusters"),
            entries: &[entry(0, storage(true)), entry(1, storage(true))],
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lod select"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::LOD_SELECT.into()),
        });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lod select"),
            bind_group_layouts: &[Some(&bgl0), Some(&bgl1)],
            immediate_size: 0,
        });
        let pipe = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            cache: None,
            label: Some("lod select"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cs_select"),
            compilation_options: Default::default(),
        });
        let (out, args) = Self::buffers(d, 4, 2);
        Self {
            bgl0,
            bgl1,
            pipe,
            out,
            args,
        }
    }
    fn buffers(d: &wgpu::Device, indices: u64, draws: u64) -> (wgpu::Buffer, wgpu::Buffer) {
        (
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cluster LOD output indices"),
                size: (indices * 4).max(16),
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDEX,
                mapped_at_creation: false,
            }),
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cluster LOD indirect args"),
                size: (draws * 20).max(20),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
        )
    }
}
struct LodCluster {
    start: u32,
    count: u32,
    bounds: crysirror_asset::cluster::Sphere,
    lod_error: f32,
    lod_bounds: crysirror_asset::cluster::Sphere,
    parent_error: f32,
    parent_bounds: crysirror_asset::cluster::Sphere,
}
/// Cluster-LOD statistics of the last frame (camera cut).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LodStats {
    pub lod_primitives: usize,
    pub source_triangles: usize,
    pub drawn_triangles: usize,
    pub clusters_drawn: usize,
}
#[derive(Clone, Copy, Default)]
struct RasterPolicy {
    queue: Option<crysirror_scene::material::RasterQueue>,
    distance_coverage: bool,
}
impl RasterPolicy {
    fn geometry(self, alpha: AlphaMode) -> bool {
        self.queue.map_or(!alpha.transparent(), |q| q.order <= 2500)
    }
    fn from_material<T>(material: &crysirror_scene::material::Material<T>) -> Self {
        let distance_coverage = material.toon.as_ref().is_some_and(|t|
            matches!(t.line_model, crysirror_scene::material::ToonLineModel::Cloth { width, edge_alpha, .. } if width > 0. && edge_alpha > 0.));
        Self { queue: material.raster_queue, distance_coverage }
    }
}
struct GpuMaterial {
    raster: RasterPolicy,
    shader: Option<String>,
    alpha: AlphaMode,
    bind: wgpu::BindGroup,
    double_sided: bool,
    /// Toon inverted-hull outline pass (`ToonShading::outline_width` > 0).
    outline: bool,
    /// Coverage inputs for ray-traced alpha testing (ADR 0055).
    rt: RtCoverage,
}
#[derive(Clone, Copy, Default)]
struct RtCoverage {
    /// A preset effect varies with position/time, so its coverage cannot be baked.
    effect: bool,
    cutoff: f32,
    uv_transform: [f32; 4],
    emissive: [f32; 3],
}
struct CachedMaterial {
    material: GpuMaterial,
    _textures: Vec<wgpu::Texture>,
    /// Revisions of live surface textures (`__surface/N`, published images)
    /// this material sampled; a newer revision rebuilds the material.
    live: Vec<(String, u64)>,
    /// Shared decoded-texture keys (`override_textures`) this material holds.
    texture_keys: Vec<String>,
}
struct GpuModel {
    /// CPU node/skin/animation data (images dropped) for posing scenes.
    cpu: Arc<cpu::PbrModel>,
    meshes: Vec<Vec<GpuPrim>>,
    /// Whether static primitives were given cluster DAGs at load.
    lod_built: bool,
    materials: Vec<GpuMaterial>,
    _textures: Vec<Arc<wgpu::Texture>>,
    /// Views of `_textures`, for materials derived from the model's.
    views: Vec<wgpu::TextureView>,
}
struct GpuEnv {
    key: String,
    source: wgpu::TextureView,
    prefiltered: wgpu::TextureView,
    sh: [[f32; 4]; 9],
    _textures: [wgpu::Texture; 2],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FogPatternUniform {
    inverse_vp:[[f32;4];4], view:[[f32;4];4],
    eye:[f32;4], far_scale:[f32;4], near_scale:[f32;4], far_offset:[f32;4], near_offset:[f32;4],
}
struct Targets {
    size: [u32; 2],
    msaa_color: Option<wgpu::TextureView>,
    msaa_depth: wgpu::TextureView,
    resolved: wgpu::TextureView,
    composite: wgpu::TextureView,
    pre_depth: wgpu::TextureView,
    dof_targets: Option<Vec<wgpu::TextureView>>,
    transparency_depth: Option<wgpu::TextureView>,
    normal: wgpu::TextureView,
    rt_ao: Option<wgpu::TextureView>,
    velocity: wgpu::TextureView,
    ao_raw: wgpu::TextureView,
    ao: wgpu::TextureView,
    history: [wgpu::TextureView; 2],
    history_valid: bool,
    bloom: Vec<(wgpu::TextureView, [u32; 2])>,
    /// SSR radiance (a = confidence) and the previous frame's final HDR color.
    ssr: wgpu::TextureView,
    pixel_gi: wgpu::TextureView,
    lighting_array: wgpu::TextureView,
    screen_surface: Option<wgpu::TextureView>,
    reduced_particles:Option<(wgpu::TextureView,wgpu::TextureView)>,
    normal_read: wgpu::TextureView,
    lighting_no_planar: wgpu::TextureView,
    planar_color: Option<wgpu::TextureView>,
    fog_pattern: Option<wgpu::TextureView>,
    prev_hdr: wgpu::TextureView,
    prev_valid: bool,
}
fn blend_state(alpha: AlphaMode) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent as B, BlendFactor as F, BlendOperation as O};
    match alpha {
        AlphaMode::Opaque | AlphaMode::Mask => None,
        AlphaMode::Blend => Some(wgpu::BlendState::ALPHA_BLENDING),
        AlphaMode::Premultiplied => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        AlphaMode::Additive | AlphaMode::SoftAdditive => Some(wgpu::BlendState {
            color: B {
                src_factor: if alpha == AlphaMode::SoftAdditive { F::OneMinusDst } else { F::SrcAlpha },
                dst_factor: F::One,
                operation: O::Add,
            },
            alpha: B {
                src_factor: F::Zero,
                dst_factor: F::One,
                operation: O::Add,
            },
        }),
    }
}
fn halton(mut i: u32, base: u32) -> f32 {
    let (mut f, mut r) = (1.0f32, 0.0f32);
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

pub struct PbrRenderer {
    pub(crate) quality: crysirror_scene::view::RasterQuality,
    pub(super) photo_alpha: bool,
    profiler: crysirror_tasks::profile::Profiler,
    profile_frame: u64,
    hardware_rt: Option<crate::rt_pbr::PbrRt>,
    hardware_encoded: bool,
    exposure: AutoExposureState,
    light_bufs: crate::lights::LightBuffers,
    lod_stats: LodStats,
    lod_gpu: LodGpu,
    vsm: VsmGpu,
    gi: GiGpu,
    local_shadows: LocalShadows,
    pipelines: SurfacePipelines,
    screen_surface_pipe: wgpu::RenderPipeline,
    native_scene_fog_pipe:Option<wgpu::RenderPipeline>,
    reduced_pipes:Option<(wgpu::RenderPipeline,crate::vfx_reduced::HalfParticleDepth,crate::vfx_reduced::ReducedParticleComposite)>,
    custom_pipelines: HashMap<String, SurfacePipelines>,
    programs: crate::program::ProgramRenderer,
    native_sun: Option<crate::program::native_sun::Targets>,
    program_errors: std::collections::HashSet<String>,
    gpu: Arc<Gpu>,
    frame_bgl: wgpu::BindGroupLayout,
    /// `Geometry::Lines`: depth-tested and overlay pipelines.
    line_pipelines: [wgpu::RenderPipeline; 2],
    material_bgl: wgpu::BindGroupLayout,
    object_bgl: wgpu::BindGroupLayout,
    shadow_bgl: wgpu::BindGroupLayout,
    post_bgl: wgpu::BindGroupLayout,
    step_bgl: wgpu::BindGroupLayout,
    copy_hdr: wgpu::RenderPipeline,
    overrides: HashMap<String, CachedMaterial>,
    /// Decoded static override textures shared by materials that differ only
    /// in factors, so animating a factor never re-decodes an image.
    override_textures: HashMap<String, (wgpu::Texture, wgpu::TextureView)>,
    palette_buf: wgpu::Buffer,
    palette_capacity: u64,
    prev_palettes: HashMap<u64, Vec<[[f32; 4]; 4]>>,
    /// Animation clips bound to a model's nodes: (model key, source key, clip).
    bound_clips: HashMap<(String, String, String), Arc<cpu::Clip>>,
    /// Spring-bone particles per animated instance.
    spring_states: HashMap<u64, crysirror_asset::spring::SpringState>,
    /// Per-draw morphed vertex buffers keyed by draw key: (weights hash, buffer, vertex count).
    morph_buffers: HashMap<u64, (u64, wgpu::Buffer, usize)>,
    ssao_bgl: wgpu::BindGroupLayout,
    fog_pattern_bgl:wgpu::BindGroupLayout,
    fog_pattern_pipe:wgpu::RenderPipeline,
    fog_pattern_image:Option<(u32,String,wgpu::TextureView)> ,
    color_lut: Option<(u32, String, wgpu::TextureView)>,
    blur_bgl: wgpu::BindGroupLayout,
    taa_bgl: wgpu::BindGroupLayout,
    dof_bgl: wgpu::BindGroupLayout,
    dof_pipes: [wgpu::RenderPipeline; 2],
    ssao_pipe: wgpu::RenderPipeline,
    ssr_bgl: wgpu::BindGroupLayout,
    ssr_pipe: wgpu::RenderPipeline,
    blur_pipe: wgpu::RenderPipeline,
    taa_pipe: wgpu::RenderPipeline,
    cascade_bufs: Vec<wgpu::Buffer>,
    cascade_layers: Vec<wgpu::TextureView>,
    prev_models: HashMap<u64, [[f32; 4]; 4]>,
    prev_view_proj: Option<Mat4>,
    particles: crate::particles::Particles,
    gpu_particles: HashMap<u64, VfxResident>,
    vfx_epoch: u64,
    frame_index: u32,
    sky: wgpu::RenderPipeline,
    prefilter: wgpu::RenderPipeline,
    probes: crate::probes::ProbeResources,
    bloom_down: wgpu::RenderPipeline,
    nd_title_glow: Option<crate::nd_title_glow::Passes>,
    nd_title_sdr_lut: Option<wgpu::TextureView>,
    bloom_up: wgpu::RenderPipeline,
    /// Upsampling that mixes levels by the blend constant.
    bloom_mix: wgpu::RenderPipeline,
    tonemap: wgpu::RenderPipeline,
    output_format: wgpu::TextureFormat,
    smaa: Option<smaa::Smaa>,
    linear: wgpu::Sampler,
    env_sampler: wgpu::Sampler,
    material_sampler: wgpu::Sampler,
    shadow_sampler: wgpu::Sampler,
    projected_normal_words: Vec<u32>,
    projected_normal_revision: u64,
    projected_normal_field: Option<Arc<crysirror_scene::surface_print::ProjectedNormals>>,
    drawable_uv_mask:Option<Arc<Vec<u32>>>,
    frame_buf: wgpu::Buffer,
    post_buf: wgpu::Buffer,
    object_buf: wgpu::Buffer,
    object_capacity: u64,
    object_bind: wgpu::BindGroup,
    shadow_map: wgpu::TextureView,
    brdf_lut: wgpu::TextureView,
    defaults: [wgpu::TextureView; 4],
    _owned: Vec<wgpu::Texture>,
    models: HashMap<String, GpuModel>,
    model_textures: model_images::Images,
    env: Option<GpuEnv>,
    targets: Option<Targets>,
    scene: Option<PbrScene>,
}

fn tex_entry(binding: u32, sample: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: sample,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}
fn float_tex(binding: u32) -> wgpu::BindGroupLayoutEntry {
    tex_entry(binding, wgpu::TextureSampleType::Float { filterable: true })
}
fn uniform_entry(
    binding: u32,
    vis: wgpu::ShaderStages,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}
/// Read-only fragment storage buffer (clustered lights).
fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
fn sampler_entry(binding: u32, ty: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(ty),
        count: None,
    }
}
fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PbrVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}
/// `_AUX` stream of `vs_aux` (location 6).
fn aux_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![6 => Float32x4, 7 => Float32];
    wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS }
}
fn skin_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![4 => Uint16x4, 5 => Float32x4];
    wgpu::VertexBufferLayout {
        array_stride: 24,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}
/// A `Geometry::Lines` vertex (world position, linear RGBA).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

/// Line pipelines into the HDR composite (depth-tested, overlay).
fn line_pipelines(d: &wgpu::Device, frame_bgl: &wgpu::BindGroupLayout) -> [wgpu::RenderPipeline; 2] {
    let module = shader(d, "world lines", include_str!("../../crysirror-shaders/wgsl/lines.wgsl").into());
    let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("world lines"), bind_group_layouts: &[Some(frame_bgl)], immediate_size: 0 });
    let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
    let make = |overlay: bool| {
        d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if overlay { "world overlay lines" } else { "world lines" }),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_line"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })] },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_line"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: HDR, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::LineList, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState { format: DEPTH, depth_write_enabled: Some(false), depth_compare: Some(if overlay { wgpu::CompareFunction::Always } else { wgpu::CompareFunction::LessEqual }), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    [make(false), make(true)]
}

fn shader(d: &wgpu::Device, label: &str, src: String) -> wgpu::ShaderModule {
    d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    })
}

type Levels = Vec<(u32, u32, Vec<[f32; 3]>)>;
/// Float box-filtered mip chain of an equirect image (filtered importance sampling).
fn equirect_levels(img: &cpu::HdrImage) -> Levels {
    let mut levels: Vec<(u32, u32, Vec<[f32; 3]>)> = vec![(img.width, img.height, img.rgb.clone())];
    while levels.last().unwrap().0 > 1 {
        let (w, h, src) = levels.last().unwrap();
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut dst = vec![[0f32; 3]; (nw * nh) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut acc = [0f32; 3];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = src[(((y * 2 + dy).min(h - 1)) * w + (x * 2 + dx).min(w - 1)) as usize];
                    for k in 0..3 {
                        acc[k] += p[k].min(65000.) * 0.25;
                    }
                }
                dst[(y * nw + x) as usize] = acc;
            }
        }
        levels.push((nw, nh, dst));
    }
    levels
}
/// Upload an equirect mip chain as an HDR texture (f16, clamped finite).
fn upload_levels(gpu: &Gpu, label: &str, levels: &Levels) -> wgpu::Texture {
    let d = &gpu.device;
    let (width, height) = (levels[0].0, levels[0].1);
    let src_tex = d.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width,
            height: height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (i, (w, h, px)) in levels.iter().enumerate() {
        // f16 tops out at 65504: clamp (e.g. the sun disc) so no texel is Inf.
        let data: Vec<half::f16> = px
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 1.0])
            .map(|v| {
                half::f16::from_f32(if v.is_finite() {
                    v.clamp(0., 60000.)
                } else {
                    0.
                })
            })
            .collect();
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &src_tex,
                mip_level: i as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 8),
                rows_per_image: Some(*h),
            },
            wgpu::Extent3d {
                width: *w,
                height: *h,
                depth_or_array_layers: 1,
            },
        );
    }
    src_tex
}
/// Mix an instance key with a sub-index into a stable draw identity.
/// Native ray queries read renderer streams directly: BLAS input plus storage
/// for GPU skinning and UV gathers (ADR 0055). Empty without the RT feature.
fn rt_buffer_usage(d: &wgpu::Device) -> wgpu::BufferUsages {
    if d.features()
        .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
    {
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::BLAS_INPUT
    } else {
        wgpu::BufferUsages::empty()
    }
}
fn draw_key(a: u64, b: u64) -> u64 {
    a.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17) ^ b.wrapping_add(1)
}
fn view_mips(t: &wgpu::Texture, base: u32, count: u32) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: base,
        mip_level_count: Some(count),
        ..Default::default()
    })
}
fn bytes_of_vertices(v: &[PbrVertex]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 48);
    for x in v {
        for f in x
            .position
            .iter()
            .chain(&x.normal)
            .chain(&x.uv)
            .chain(&x.tangent)
        {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    out
}

struct SurfacePipelines {
    samples: u32,
    validation: crate::pipeline::Validation,
    opaque: wgpu::RenderPipeline,
    opaque_double: wgpu::RenderPipeline,
    opaque_skin: wgpu::RenderPipeline,
    opaque_skin_double: wgpu::RenderPipeline,
    opaque_skin_aux: wgpu::RenderPipeline,
    opaque_skin_aux_double: wgpu::RenderPipeline,
    /// Static primitives with an `_AUX` stream (`vs_aux`).
    opaque_aux: wgpu::RenderPipeline,
    opaque_aux_double: wgpu::RenderPipeline,
    prepass: wgpu::RenderPipeline,
    prepass_double: wgpu::RenderPipeline,
    prepass_skin: wgpu::RenderPipeline,
    prepass_skin_double: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    shadow_skin: wgpu::RenderPipeline,
    shadow_module: wgpu::ShaderModule,
    shadow_layout: wgpu::PipelineLayout,
    native_sun: Option<([wgpu::RenderPipeline; 2], crate::pipeline::Validation)>,
    /// Toon outline (front faces culled, extruded hull): static, skinned.
    outline: wgpu::RenderPipeline,
    outline_skin: wgpu::RenderPipeline,
    transparent: Vec<wgpu::RenderPipeline>,
    forward_module: wgpu::ShaderModule,
    forward_layout: wgpu::PipelineLayout,
    depth_blend: Vec<wgpu::RenderPipeline>,
    geometry_blend: Vec<wgpu::RenderPipeline>,
    geometry_no_write: Vec<wgpu::RenderPipeline>,
    late_depth_blend: Vec<wgpu::RenderPipeline>,
    /// `late_depth_blend` of static primitives with an `_AUX` stream
    /// (back-face culled, double-sided).
    late_depth_blend_aux: Vec<wgpu::RenderPipeline>,
}
impl SurfacePipelines {
    fn forward_pipeline(d: &wgpu::Device, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule,
        cull: Option<wgpu::Face>, skinned: bool, alpha: AlphaMode, depth_write: bool, geometry: bool, authored: bool, samples: u32) -> wgpu::RenderPipeline {
        Self::forward_pipeline_streams(d, layout, module, cull, skinned, false, alpha, depth_write, geometry, authored, samples)
    }
    /// The optional auxiliary stream follows packed vertex and optional skin streams.
    fn forward_pipeline_streams(d: &wgpu::Device, layout: &wgpu::PipelineLayout, module: &wgpu::ShaderModule,
        cull: Option<wgpu::Face>, skinned: bool, aux: bool, alpha: AlphaMode, depth_write: bool, geometry: bool, authored: bool, samples: u32) -> wgpu::RenderPipeline {
        let buffers = [Some(vertex_layout()), Some(if skinned { skin_layout() } else { aux_layout() }), Some(aux_layout())];
        d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some("pbr forward"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(if skinned && aux { "vs_skinned_aux" } else if skinned { "vs_skinned" } else if aux { "vs_aux" } else { "vs_main" }),
                buffers: &buffers[..1 + usize::from(skinned) + usize::from(aux)],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR,
                    blend: if authored && alpha == AlphaMode::Blend {
                        let straight = wgpu::BlendState::ALPHA_BLENDING.color;
                        Some(wgpu::BlendState { color: straight, alpha: straight })
                    } else { blend_state(alpha) },
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: cull,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH, depth_write_enabled: Some(depth_write), depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(), bias: Default::default(),
            }),
            multisample: if !geometry {
                Default::default()
            } else {
                wgpu::MultisampleState { count: samples, ..Default::default() }
            },
            multiview_mask: None,
        })
    }
    fn prepare_raster_queues(&mut self, d: &wgpu::Device) -> Result<()> {
        if self.depth_blend.is_empty() {
            let error_scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut depth_blend = Vec::new();
            let mut geometry_blend = Vec::new();
            let mut geometry_no_write = Vec::new();
            let mut late_depth_blend = Vec::new();
            for skin in [false, true] {
                for cull in [Some(wgpu::Face::Back), None] {
                    depth_blend.push(Self::forward_pipeline(d, &self.forward_layout, &self.forward_module, cull, skin, AlphaMode::Blend, true, true, true, self.samples));
                    geometry_blend.push(Self::forward_pipeline(d, &self.forward_layout, &self.forward_module, cull, skin, AlphaMode::Blend, false, true, true, self.samples));
                    geometry_no_write.push(Self::forward_pipeline(d, &self.forward_layout, &self.forward_module, cull, skin, AlphaMode::Opaque, false, true, true, self.samples));
                    late_depth_blend.push(Self::forward_pipeline(d, &self.forward_layout, &self.forward_module, cull, skin, AlphaMode::Blend, true, false, true, self.samples));
                }
            }
            self.depth_blend = depth_blend;
            self.geometry_blend = geometry_blend;
            self.geometry_no_write = geometry_no_write;
            self.late_depth_blend = late_depth_blend;
            self.late_depth_blend_aux = [Some(wgpu::Face::Back), None]
                .into_iter()
                .map(|cull| Self::forward_pipeline_streams(d, &self.forward_layout, &self.forward_module, cull, false, true, AlphaMode::Blend, true, false, true, self.samples))
                .collect();
            self.validation = crate::pipeline::Validation::new(error_scope.pop())?;
        }
        if !self.validation.ready()? { return Err(crate::pipeline::PreparationPending.into()); }
        Ok(())
    }

    fn shadow_pipeline(
        d: &wgpu::Device,
        module: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
        skinned: bool,
        format: wgpu::TextureFormat,
        bias: wgpu::DepthBiasState,
        label: &'static str,
    ) -> wgpu::RenderPipeline {
        let buffers = [Some(vertex_layout()), Some(skin_layout())];
        d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(if skinned { "vs_skinned" } else { "vs_main" }),
                buffers: &buffers[..if skinned { 2 } else { 1 }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("fs_main"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias,
            }),
            multisample: Default::default(),
            multiview_mask: None,
        })
    }

    fn prepare_native_sun(&mut self, device: &wgpu::Device) -> Result<()> {
        if self.native_sun.is_none() {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let pipelines = [false, true].map(|skin| Self::shadow_pipeline(
                device, &self.shadow_module, &self.shadow_layout, skin,
                crate::program::native_sun::DEPTH_FORMAT,
                // Comparison bias is in the native receiver's parameter rows.
                // Never apply the generic PBR 32-bit bias to this 16-bit atlas.
                Default::default(), "native sun caster",
            ));
            self.native_sun = Some((pipelines, crate::pipeline::Validation::new(scope.pop())?));
        }
        if !self.native_sun.as_mut().unwrap().1.ready()? {
            return Err(crate::pipeline::PreparationPending.into());
        }
        Ok(())
    }

    fn build(
        gpu: &Gpu,
        frame_bgl: &wgpu::BindGroupLayout,
        material_bgl: &wgpu::BindGroupLayout,
        object_bgl: &wgpu::BindGroupLayout,
        shadow_bgl: &wgpu::BindGroupLayout,
        custom: Option<&str>,
        samples: u32,
    ) -> Result<Self> {
        let [color, pre, shadow] = crate::effect::modules(custom)?;
        let d = &gpu.device;
        let error_scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
        let pbr_sh = shader(d, "surface color", color);
        let pre_pass_sh = shader(d, "surface prepass", pre);
        let shadow_sh = shader(d, "surface shadow", shadow);
        let main_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pbr"),
            bind_group_layouts: &[Some(frame_bgl), Some(material_bgl), Some(&object_bgl)],
            immediate_size: 0,
        });
        let depth_state = |write: bool, cmp: wgpu::CompareFunction| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(cmp),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let msaa = wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        };
        let opaque_pipeline = |cull, skinned, alpha, depth_write, geometry, authored|
            Self::forward_pipeline(d, &main_layout, &pbr_sh, cull, skinned, alpha, depth_write, geometry, authored, samples);
        let outline_pipeline = |skinned: bool| {
            let buffers = [Some(vertex_layout()), Some(skin_layout())];
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("toon outline"),
                layout: Some(&main_layout),
                vertex: wgpu::VertexState {
                    module: &pbr_sh,
                    entry_point: Some(if skinned { "vs_outline_skinned" } else { "vs_outline" }),
                    buffers: &buffers[..if skinned { 2 } else { 1 }],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &pbr_sh,
                    entry_point: Some("fs_outline"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR,
                        blend: blend_state(AlphaMode::Opaque),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Front),
                    ..Default::default()
                },
                depth_stencil: Some(depth_state(true, wgpu::CompareFunction::LessEqual)),
                multisample: msaa,
                multiview_mask: None,
            })
        };
        let outline = outline_pipeline(false);
        let outline_skin = outline_pipeline(true);
        let opaque = opaque_pipeline(Some(wgpu::Face::Back), false, AlphaMode::Opaque, true, true, false);
        let opaque_double = opaque_pipeline(None, false, AlphaMode::Opaque, true, true, false);
        let opaque_skin = opaque_pipeline(Some(wgpu::Face::Back), true, AlphaMode::Opaque, true, true, false);
        let opaque_skin_double = opaque_pipeline(None, true, AlphaMode::Opaque, true, true, false);
        let opaque_skin_aux = Self::forward_pipeline_streams(d, &main_layout, &pbr_sh, Some(wgpu::Face::Back), true, true, AlphaMode::Opaque, true, true, false, samples);
        let opaque_skin_aux_double = Self::forward_pipeline_streams(d, &main_layout, &pbr_sh, None, true, true, AlphaMode::Opaque, true, true, false, samples);
        let opaque_aux = Self::forward_pipeline_streams(d, &main_layout, &pbr_sh, Some(wgpu::Face::Back), false, true, AlphaMode::Opaque, true, true, false, samples);
        let opaque_aux_double = Self::forward_pipeline_streams(d, &main_layout, &pbr_sh, None, false, true, AlphaMode::Opaque, true, true, false, samples);
        let mut transparent = Vec::new();
        for alpha in [
            AlphaMode::Blend,
            AlphaMode::Additive,
            AlphaMode::Premultiplied,
            AlphaMode::SoftAdditive,
        ] {
            for skin in [false, true] {
                for double in [false, true] {
                    transparent.push(opaque_pipeline(
                        if double { None } else { Some(wgpu::Face::Back) },
                        skin,
                        alpha,
                        false, false, false,
                    ));
                }
            }
        }
        let prepass_pipeline = |cull: Option<wgpu::Face>, skinned: bool| {
            let buffers = [Some(vertex_layout()), Some(skin_layout())];
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("prepass"),
                layout: Some(&main_layout),
                vertex: wgpu::VertexState {
                    module: &pre_pass_sh,
                    entry_point: Some(if skinned { "vs_skinned" } else { "vs_main" }),
                    buffers: &buffers[..if skinned { 2 } else { 1 }],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &pre_pass_sh,
                    entry_point: Some("fs_main"),
                    targets: &[
                        Some(HDR.into()),
                        Some(wgpu::TextureFormat::Rg16Float.into()),
                    ],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: cull,
                    ..Default::default()
                },
                depth_stencil: Some(depth_state(true, wgpu::CompareFunction::Less)),
                multisample: Default::default(),
                multiview_mask: None,
            })
        };
        let prepass = prepass_pipeline(Some(wgpu::Face::Back), false);
        let prepass_double = prepass_pipeline(None, false);
        let prepass_skin = prepass_pipeline(Some(wgpu::Face::Back), true);
        let prepass_skin_double = prepass_pipeline(None, true);
        let shadow_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow"),
            bind_group_layouts: &[Some(shadow_bgl), Some(object_bgl), Some(&material_bgl)],
            immediate_size: 0,
        });
        let [shadow, shadow_skin] = [false, true].map(|skin| Self::shadow_pipeline(
            d, &shadow_sh, &shadow_layout, skin, DEPTH,
            wgpu::DepthBiasState { constant: 2, slope_scale: 2.0, clamp: 0.0 },
            "shadow",
        ));
        let validation = crate::pipeline::Validation::new(error_scope.pop())?;
        Ok(Self {
            samples,
            validation,
            opaque,
            opaque_double,
            opaque_skin,
            opaque_skin_double,
            opaque_skin_aux,
            opaque_skin_aux_double,
            opaque_aux,
            opaque_aux_double,
            prepass,
            prepass_double,
            prepass_skin,
            prepass_skin_double,
            shadow,
            shadow_skin,
            shadow_module: shadow_sh,
            shadow_layout,
            native_sun: None,
            outline,
            outline_skin,
            transparent,
            forward_module: pbr_sh,
            forward_layout: main_layout,
            depth_blend: Vec::new(),
            geometry_blend: Vec::new(),
            geometry_no_write: Vec::new(),
            late_depth_blend: Vec::new(),
            late_depth_blend_aux: Vec::new(),
        })
    }
}

/// Eye adaptation: ping-pong 1×1 adapted log2 luminance.
struct AutoExposureState {
    bgl: wgpu::BindGroupLayout,
    pipe: wgpu::RenderPipeline,
    state: Vec<(wgpu::Texture, wgpu::TextureView)>,
    buf: wgpu::Buffer,
    current: usize,
    valid: bool,
    last_time: Option<f32>,
}

/// Local-light shadow atlas, per-tile light uniforms and the tile matrices
/// the PBR shader samples (ADR 0018).
struct LocalShadows {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    lazy_atlas: bool,
    tile_bufs: Vec<wgpu::Buffer>,
    tile_binds: Vec<wgpu::BindGroup>,
    matrices: wgpu::Buffer,
    tiles: Vec<crate::lights::ShadowTile>,
    requested: usize,
    granted: usize,
}
impl LocalShadows {
    fn atlas(d: &wgpu::Device, resident: bool) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = d.create_texture(&wgpu::TextureDescriptor {
            label: Some(if resident { "local shadow atlas" } else { "idle local shadow binding" }),
            size: wgpu::Extent3d {
                width: if resident { crate::lights::SHADOW_ATLAS_WIDTH } else { 1 },
                height: if resident { crate::lights::SHADOW_ATLAS } else { 1 },
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
    }

    fn require_atlas(&mut self, d: &wgpu::Device, needed: bool) {
        if needed && self.texture.width() == 1 {
            // All bindings for this frame are constructed after this switch.
            // Keep the allocated texture once used; cached virtual shadow
            // page contents cannot be recreated by computing the page table.
            (self.texture, self.view) = Self::atlas(d, true);
        }
    }

    fn new(d: &wgpu::Device, shadow_bgl: &wgpu::BindGroupLayout, lazy_atlas: bool) -> Self {
        use crate::lights::MAX_SHADOW_TILES;
        let (texture, view) = Self::atlas(d, !lazy_atlas);
        let tile_bufs: Vec<_> = (0..MAX_SHADOW_TILES)
            .map(|_| {
                d.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("local shadow tile"),
                    size: std::mem::size_of::<ShadowUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let tile_binds = tile_bufs
            .iter()
            .map(|b| {
                d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("local shadow tile"),
                    layout: shadow_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: b.as_entire_binding(),
                    }],
                })
            })
            .collect();
        let matrices = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("local shadow matrices"),
            // Local tile matrices, then the virtual shadow page table (ADR 0027).
            size: UV_MASK_OFFSET+4096,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self {
            texture,
            view,
            lazy_atlas,
            tile_bufs,
            tile_binds,
            matrices,
            tiles: Vec::new(),
            requested: 0,
            granted: 0,
        }
    }
}

impl PbrRenderer {
    pub fn new(
        gpu: Arc<Gpu>, output: wgpu::TextureFormat, quality: crysirror_scene::view::RasterQuality,
    ) -> Result<Self> {
        let lazy_atlas = std::env::var_os("CRYSIRROR_WGPU_LAZY_SHADOW_ATLAS").is_some_and(|v| v == "1");
        Self::new_with_shadow_policy(gpu, output, quality, lazy_atlas)
    }

    fn new_with_shadow_policy(
        gpu: Arc<Gpu>, output: wgpu::TextureFormat, quality: crysirror_scene::view::RasterQuality,
        lazy_atlas: bool,
    ) -> Result<Self> {
        let samples = quality.samples;
        let d = &gpu.device;
        let frag = wgpu::ShaderStages::FRAGMENT;
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let frame_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pbr frame"),
            entries: &[
                uniform_entry(0, both, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                sampler_entry(2, wgpu::SamplerBindingType::Comparison),
                float_tex(3),
                sampler_entry(4, wgpu::SamplerBindingType::Filtering),
                float_tex(5),
                float_tex(6),
                float_tex(7),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: frag,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage_entry(9),
                storage_entry(10),
                storage_entry(11),
                storage_entry(12),
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: frag,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: frag,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: frag,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        // The toon outline vertex stage reads the material uniform.
        let mut mat_entries = vec![uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, false)];
        for b in 1..=5 {
            mat_entries.push(float_tex(b));
        }
        mat_entries.push(sampler_entry(6, wgpu::SamplerBindingType::Filtering));
        // The masked normal shell fetches base alpha at LOD zero in its vertex pass.
        mat_entries[1].visibility = wgpu::ShaderStages::VERTEX_FRAGMENT;
        mat_entries[6].visibility = wgpu::ShaderStages::VERTEX_FRAGMENT;
        mat_entries.push(float_tex(7));
        mat_entries.push(float_tex(8));
        let material_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pbr material"),
            entries: &mat_entries,
        });
        let object_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pbr object"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let shadow_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow light"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, false)],
        });
        let unfiltered = |binding: u32| {
            tex_entry(
                binding,
                wgpu::TextureSampleType::Float { filterable: false },
            )
        };
        let post_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tonemap"),
            entries: &[
                uniform_entry(0, frag, false),
                float_tex(1),
                sampler_entry(2, wgpu::SamplerBindingType::Filtering),
                float_tex(3),
                unfiltered(4),
                float_tex(5),
            ],
        });
        let exposure_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("auto exposure"),
            entries: &[uniform_entry(0, frag, false), float_tex(1), unfiltered(2)],
        });
        // prefilter + bloom share: uniform, source texture, sampler.
        let step_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fullscreen step"),
            entries: &[
                uniform_entry(0, frag, false),
                float_tex(1),
                sampler_entry(2, wgpu::SamplerBindingType::Filtering),
            ],
        });

        let common = crate::effect::common(crate::effect::PRESETS);
        let fs = crysirror_shaders::wgsl::FULLSCREEN;

        let ssao_sh = shader(
            d,
            "ssao",
            format!("{fs}\n{}", crysirror_shaders::wgsl::SSAO),
        );
        let taa_sh = shader(
            d,
            "taa",
            format!("{fs}\n{}", crysirror_shaders::wgsl::TAA),
        );
        let ssr_sh = shader(
            d,
            "ssr",
            format!("{fs}\n{}", crysirror_shaders::wgsl::SSR),
        );
        let sky_sh = shader(
            d,
            "sky",
            format!("{common}\n{}", crysirror_shaders::wgsl::SKY),
        );

        let brdf_sh = shader(
            d,
            "brdf",
            format!("{fs}\n{}", crysirror_shaders::wgsl::BRDF),
        );
        let pre_sh = shader(
            d,
            "prefilter",
            format!("{fs}\n{}", crysirror_shaders::wgsl::PREFILTER),
        );
        let tone_sh = shader(
            d,
            "tonemap",
            format!("{fs}\n{}", crysirror_shaders::wgsl::TONEMAP),
        );
        let bloom_sh = shader(
            d,
            "bloom",
            format!("{fs}\n{}", crysirror_shaders::wgsl::BLOOM),
        );

        let depth_state = |write: bool, cmp: wgpu::CompareFunction| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(write),
            depth_compare: Some(cmp),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let msaa = wgpu::MultisampleState {
            count: samples,
            ..Default::default()
        };
        let sky_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sky"),
            bind_group_layouts: &[Some(&frame_bgl)],
            immediate_size: 0,
        });
        let sky = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some("sky"),
            layout: Some(&sky_layout),
            vertex: wgpu::VertexState {
                module: &sky_sh,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &sky_sh,
                entry_point: Some("fs_main"),
                targets: &[Some(HDR.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: Some(depth_state(false, wgpu::CompareFunction::LessEqual)),
            multisample: msaa,
            multiview_mask: None,
        });

        let fullscreen = |label: &str,
                          module: &wgpu::ShaderModule,
                          entry: &str,
                          bgl: &wgpu::BindGroupLayout,
                          format: wgpu::TextureFormat,
                          blend: Option<wgpu::BlendState>| {
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            });
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
            })
        };
        let prefilter = fullscreen("prefilter", &pre_sh, "fs_prefilter", &step_bgl, HDR, None);
        let bloom_down = fullscreen(
            "bloom down",
            &bloom_sh,
            "fs_bloom_down",
            &step_bgl,
            HDR,
            None,
        );
        let copy_shader = shader(
            d,
            "copy HDR",
            format!("{fs}\n{}", crysirror_shaders::wgsl::COPY_HDR),
        );
        let copy_hdr = fullscreen("copy HDR", &copy_shader, "fs_copy", &step_bgl, HDR, None);
        let additive = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        };
        let bloom_up = fullscreen(
            "bloom up",
            &bloom_sh,
            "fs_bloom_up",
            &step_bgl,
            HDR,
            Some(additive),
        );
        let bloom_mix = fullscreen(
            "bloom mix",
            &bloom_sh,
            "fs_bloom_up",
            &step_bgl,
            HDR,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Constant,
                    dst_factor: wgpu::BlendFactor::OneMinusConstant,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::REPLACE,
            }),
        );
        let tonemap = fullscreen("tonemap", &tone_sh, "fs_tonemap", &post_bgl, output, None);
        let exposure_sh = shader(
            d,
            "auto exposure",
            format!(
                "{}\n{}",
                crysirror_shaders::wgsl::FULLSCREEN,
                crysirror_shaders::wgsl::EXPOSURE
            ),
        );
        let exposure_pipe = fullscreen(
            "auto exposure",
            &exposure_sh,
            "fs_exposure",
            &exposure_bgl,
            wgpu::TextureFormat::R32Float,
            None,
        );
        let exposure_state: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..2)
            .map(|_| {
                let t = d.create_texture(&wgpu::TextureDescriptor {
                    label: Some("adapted luminance"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING | hdr_probe::copy_usage(),
                    view_formats: &[],
                });
                let v = t.create_view(&Default::default());
                (t, v)
            })
            .collect();
        let exposure_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("auto exposure"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let depth_tex = |b: u32| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: frag,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let unfiltered =
            |b: u32| tex_entry(b, wgpu::TextureSampleType::Float { filterable: false });
        let ssao_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao"),
            entries: &[uniform_entry(0, frag, false), depth_tex(1), unfiltered(2)],
        });
        let blur_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssao blur"),
            entries: &[
                uniform_entry(0, frag, false),
                depth_tex(1),
                unfiltered(2),
                unfiltered(3),
            ],
        });
        let taa_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("taa"),
            entries: &[
                uniform_entry(0, frag, false),
                unfiltered(1),
                sampler_entry(2, wgpu::SamplerBindingType::Filtering),
                float_tex(3),
                unfiltered(4),
            ],
        });
        let dof_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{
            label:Some("camera depth of field"),
            entries:&[uniform_entry(0,frag,false),unfiltered(1),depth_tex(2),unfiltered(3)],
        });
        let dof_sh=shader(d,"depth of field",format!("{fs}\n{}",crysirror_shaders::wgsl::DOF));
        let dof_pipes=["fs_horizontal","fs_vertical"].map(|name|fullscreen("depth of field",&dof_sh,name,&dof_bgl,HDR,None));
        let fog_pattern_bgl=d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor{
            label:Some("fog pattern"),entries:&[uniform_entry(0,frag,false),depth_tex(1),float_tex(2),sampler_entry(3,wgpu::SamplerBindingType::Filtering)]
        });
        let fog_sh=shader(d,"fog pattern",format!("{fs}\n{}",include_str!("../../crysirror-shaders/wgsl/fog_pattern.wgsl")));
        let fog_pattern_pipe=fullscreen("fog pattern",&fog_sh,"fs_fog",&fog_pattern_bgl,HDR,None);
        let ao_format = wgpu::TextureFormat::Rgba8Unorm;
        let ssao_pipe = fullscreen("ssao", &ssao_sh, "fs_ssao", &ssao_bgl, ao_format, None);
        let blur_pipe = fullscreen("ssao blur", &ssao_sh, "fs_blur", &blur_bgl, ao_format, None);
        let taa_pipe = fullscreen("taa", &taa_sh, "fs_taa", &taa_bgl, HDR, None);
        let ssr_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ssr"),
            entries: &[
                uniform_entry(0, frag, false),
                depth_tex(1),
                unfiltered(2),
                float_tex(3),
                sampler_entry(4, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let ssr_pipe = fullscreen("ssr", &ssr_sh, "fs_ssr", &ssr_bgl, HDR, None);

        let sampler = |filter: wgpu::FilterMode,
                       u: wgpu::AddressMode,
                       v: wgpu::AddressMode,
                       aniso: u16,
                       cmp: Option<wgpu::CompareFunction>| {
            d.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: u,
                address_mode_v: v,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: match filter {
                    wgpu::FilterMode::Nearest => wgpu::MipmapFilterMode::Nearest,
                    wgpu::FilterMode::Linear => wgpu::MipmapFilterMode::Linear,
                },
                anisotropy_clamp: aniso,
                compare: cmp,
                ..Default::default()
            })
        };
        use wgpu::{AddressMode as A, FilterMode as F};
        let linear = sampler(F::Linear, A::ClampToEdge, A::ClampToEdge, 1, None);
        let env_sampler = sampler(F::Linear, A::Repeat, A::ClampToEdge, 1, None);
        let material_sampler = sampler(F::Linear, A::Repeat, A::Repeat, quality.anisotropy, None);
        let shadow_sampler = sampler(
            F::Linear,
            A::ClampToEdge,
            A::ClampToEdge,
            1,
            Some(wgpu::CompareFunction::LessEqual),
        );

        let uniform = |label: &str, size: u64| {
            d.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let frame_buf = uniform("pbr frame", std::mem::size_of::<FrameUniform>() as u64);
        let cascade_bufs: Vec<wgpu::Buffer> = (0..CASCADES)
            .map(|_| uniform("cascade light", std::mem::size_of::<ShadowUniform>() as u64))
            .collect();
        let post_buf = uniform("post", 176);
        let object_capacity = 256;
        let object_buf = uniform("pbr objects", OBJECT_STRIDE * object_capacity);
        let particles = crate::particles::Particles::new(d, HDR, samples)?;
        let palette_capacity = 1024u64;
        let palette_buf = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("joint palettes"),
            size: 64 * palette_capacity,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let object_bind = Self::object_bind(d, &object_bgl, &object_buf, &palette_buf);

        let mut owned = Vec::new();
        let shadow_tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("sun shadow map"),
            size: wgpu::Extent3d {
                width: quality.shadow_map_size,
                height: quality.shadow_map_size,
                depth_or_array_layers: CASCADES as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_map = shadow_tex.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let cascade_layers = (0..CASCADES as u32)
            .map(|l| {
                shadow_tex.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: l,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        owned.push(shadow_tex);

        // Split-sum BRDF LUT, computed once on the GPU.
        let lut_tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("brdf lut"),
            size: wgpu::Extent3d {
                width: 256,
                height: 256,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let brdf_lut = lut_tex.create_view(&Default::default());
        {
            let empty = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[],
            });
            let p = fullscreen("brdf lut", &brdf_sh, "fs_brdf", &empty, HDR, None);
            let empty_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &empty,
                entries: &[],
            });
            let mut enc = d.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("brdf lut"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &brdf_lut,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_pipeline(&p);
                pass.set_bind_group(0, &empty_bind, &[]);
                pass.draw(0..3, 0..1);
            }
            gpu.queue.submit(Some(enc.finish()));
        }
        owned.push(lut_tex);

        let mut defaults = Vec::new();
        for (rgba, srgb) in [
            ([255u8, 255, 255, 255], true),
            ([255, 255, 255, 255], false),
            ([128, 128, 255, 255], false),
            ([0, 0, 0, 255], true),
        ] {
            let (t, v) = Self::upload_rgba(&gpu, 1, 1, &[rgba.to_vec()], srgb);
            owned.push(t);
            defaults.push(v);
        }
        let defaults: [wgpu::TextureView; 4] = defaults
            .try_into()
            .map_err(|_| anyhow::anyhow!("defaults"))?;

        let pipelines = SurfacePipelines::build(
            &gpu,
            &frame_bgl,
            &material_bgl,
            &object_bgl,
            &shadow_bgl,
            None,
            samples,
        )?;
        let screen_layout=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:Some("shared surface lighting"),
            bind_group_layouts:&[Some(&frame_bgl)],immediate_size:0});
        let screen_surface_pipe=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
            label:Some("shared surface lighting"),layout:Some(&screen_layout),cache:None,
            vertex:wgpu::VertexState{module:&pipelines.forward_module,entry_point:Some("vs_screen_light"),buffers:&[],compilation_options:Default::default()},
            fragment:Some(wgpu::FragmentState{module:&pipelines.forward_module,entry_point:Some("fs_screen_light"),targets:&[Some(HDR.into())],compilation_options:Default::default()}),
            primitive:Default::default(),depth_stencil:None,multisample:Default::default(),multiview_mask:None,
        });
        let lines_pipe = line_pipelines(d, &frame_bgl);
        Ok(Self {
            quality,
            profiler: Default::default(),
            profile_frame: 0,
            hardware_rt: None,
            hardware_encoded: false,
            exposure: AutoExposureState {
                bgl: exposure_bgl,
                pipe: exposure_pipe,
                state: exposure_state,
                buf: exposure_buf,
                current: 0,
                valid: false,
                last_time: None,
            },
            light_bufs: crate::lights::LightBuffers::new(d),
            lod_stats: LodStats::default(),
            lod_gpu: LodGpu::new(d),
            vsm: VsmGpu::new(d),
            gi: GiGpu::new(d),
            probes: crate::probes::ProbeResources::new(
                d,
                &gpu.queue,
                HDR,
                DEPTH,
                samples,
                PREFILTER_MIPS,
                &shader(
                    d,
                    "probe",
                    format!("{fs}\n{}", crysirror_shaders::wgsl::PROBE),
                ),
            ),
            local_shadows: LocalShadows::new(d, &shadow_bgl, lazy_atlas),
            pipelines,
            custom_pipelines: HashMap::new(),
            programs: Default::default(),
            native_sun: None,
            program_errors: Default::default(),
            gpu,
            line_pipelines: lines_pipe,
            frame_bgl,
            material_bgl,
            object_bgl,
            shadow_bgl,
            post_bgl,
            step_bgl,
            copy_hdr,
            overrides: HashMap::new(),
            override_textures: HashMap::new(),
            palette_buf,
            palette_capacity,
            prev_palettes: HashMap::new(),
            bound_clips: HashMap::new(),
            spring_states: HashMap::new(),
            morph_buffers: HashMap::new(),
            ssao_bgl, fog_pattern_bgl, fog_pattern_pipe, fog_pattern_image:None, color_lut:None,
            blur_bgl,
            taa_bgl, dof_bgl, dof_pipes,
            ssao_pipe, screen_surface_pipe, native_scene_fog_pipe:None, reduced_pipes:None,
            ssr_bgl,
            ssr_pipe,
            blur_pipe,
            taa_pipe,
            cascade_bufs,
            cascade_layers,
            prev_models: HashMap::new(),
            prev_view_proj: None,
            particles,
            gpu_particles: HashMap::new(),
            vfx_epoch: 0,
            frame_index: 0,
            sky,
            prefilter,
            bloom_down,
            nd_title_glow: None,
            nd_title_sdr_lut: None,
            bloom_up,
            bloom_mix,
            tonemap,
            output_format: output,
            smaa: None,
            linear,
            env_sampler,
            material_sampler,
            shadow_sampler,
            projected_normal_words: Vec::new(),
            projected_normal_revision: 0,
            projected_normal_field: None,
            drawable_uv_mask:None,
            frame_buf,
            photo_alpha: false,
            post_buf,
            object_buf,
            object_capacity,
            object_bind,
            shadow_map,
            brdf_lut,
            defaults,
            _owned: owned,
            models: HashMap::new(),
            model_textures: model_images::Images::default(),
            env: None,
            targets: None,
            scene: None,
        })
    }
    fn object_bind(
        d: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        buf: &wgpu::Buffer,
        palettes: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pbr objects"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: buf,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<ObjectUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: palettes.as_entire_binding(),
                },
            ],
        })
    }
    pub(crate) fn upload_rgba(
        gpu: &Gpu,
        w: u32,
        h: u32,
        levels: &[Vec<u8>],
        srgb: bool,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pbr texture"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let (mut lw, mut lh) = (w, h);
        for (i, data) in levels.iter().enumerate() {
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &t,
                    mip_level: i as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(lw * 4),
                    rows_per_image: Some(lh),
                },
                wgpu::Extent3d {
                    width: lw,
                    height: lh,
                    depth_or_array_layers: 1,
                },
            );
            lw = (lw / 2).max(1);
            lh = (lh / 2).max(1);
        }
        let v = t.create_view(&Default::default());
        (t, v)
    }

    pub(crate) fn set_hardware_rt(&mut self, enabled: bool) -> Result<()> {
        if enabled == self.hardware_rt.is_some() {
            return Ok(());
        }
        self.hardware_rt = if enabled {
            Some(crate::rt_pbr::PbrRt::new(&self.gpu)?)
        } else {
            None
        };
        self.hardware_encoded = false;
        self.targets = None;
        Ok(())
    }
    pub(crate) fn hardware_rt_stats(&self) -> Option<serde_json::Value> {
        self.hardware_rt.as_ref().map(|rt| rt.stats_json())
    }
    pub(crate) fn set_profiler(&mut self, p: crysirror_tasks::profile::Profiler, frame: u64) {
        self.profiler = p;
        self.profile_frame = frame;
    }
    pub fn set_scene(&mut self, scene: Option<PbrScene>) {
        if scene.is_none() {
            self.gpu_particles.clear();
            self.fog_pattern_image=None;
            self.color_lut=None;
            self.models.clear();
            self.model_textures.clear();
            self.overrides.clear();
            if let Some(rt) = &mut self.hardware_rt {
                rt.clear();
            }
        }
        self.scene = scene;
    }
    /// Frames a single still capture should accumulate for TAA to converge.
    pub fn warmup_frames(&self) -> u32 {
        let Some(s) = &self.scene else { return 1 };
        let env = &s.environment;
        let mut frames = 1;
        if let Some(vfx) = &s.vfx {
            for g in &vfx.gpu_emitters {
                let committed = self
                    .gpu_particles
                    .get(&g.key)
                    .filter(|r| r.generation == g.generation && r.progress == g.progress)
                    .and_then(|r| r.sim.stats().committed_tick)
                    .unwrap_or(0);
                let (mut batches, mut count, mut births) = (0u32, 0usize, 0u64);
                for step in g.steps.iter().filter(|step| step.tick > committed) {
                    if count == crate::vfx_gpu::MAX_BATCH_STEPS
                        || births + u64::from(step.count)
                            > u64::from(crate::vfx_gpu::MAX_BATCH_SPAWNS)
                    {
                        batches += 1;
                        count = 0;
                        births = 0;
                    }
                    count += 1;
                    births += u64::from(step.count);
                }
                frames = frames.max(batches + u32::from(count > 0));
            }
        }
        if env.temporal_aa {
            frames = frames.max(16);
        }
        // SSR reflects the previous frame.
        if env.reflections.is_some() {
            frames = frames.max(2);
        }
        // Every probe gets three refreshes (bounces accumulate per refresh);
        // ray-traced updates blend with hysteresis and need about twelve.
        if let Some(v) = s.volumes.iter().min_by_key(|v| v.key) {
            let v = &v.spec;
            let refreshes = if v.ray_traced && self.hardware_rt.is_some() {
                12
            } else {
                3
            };
            frames = frames.max(
                (refreshes
                    * v.counts
                        .iter()
                        .product::<u32>()
                        .div_ceil(v.probes_per_frame))
                .clamp(3, 64),
            );
        }
        // Pages are marked in one frame and rendered in the next.
        if env.virtual_shadows.is_some() {
            frames = frames.max(3);
        }
        // Ray-traced soft shadows converge over their visibility history.
        if self.hardware_rt.is_some()
            && (env
                .sun
                .as_ref()
                .is_some_and(|s| s.angular_diameter_degrees > 0.)
                || s.lights.iter().any(|l| l.shadows && l.source_radius > 0.))
        {
            frames = frames.max(crate::rt_pbr::MAX_HISTORY / 2);
        }
        frames
    }
    /// Virtual shadow map page statistics of the last encoded frame.
    pub fn vsm_stats(&self) -> crate::vsm::VsmStats {
        self.vsm.cache.stats
    }
    /// Map this frame's page marks for reading; call after the frame's submit.
    pub fn after_submit(&mut self) -> Result<()> {
        for r in self.gpu_particles.values_mut() {
            if let Some((token, tick)) = r.pending.take() {
                r.sim.mark_submitted(token)?;
                r.progress.mark_submitted(tick);
            }
        }
        if self.hardware_encoded {
            if let Some(rt) = &mut self.hardware_rt {
                rt.mark_submitted();
            }
            self.hardware_encoded = false;
        }
        if let Some(centers) = self.vsm.copied.take() {
            let (tx, rx) = std::sync::mpsc::channel();
            self.vsm
                .staging
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
            self.vsm.pending = Some((rx, centers));
        }
        Ok(())
    }
    /// Discard VFX work only after its unsubmitted encoder has been abandoned.
    /// Direct encode callers must submit + after_submit before encoding again,
    /// or drop the encoder and explicitly cancel through this method.
    pub fn cancel_unsubmitted_vfx(&mut self) -> Result<()> {
        for r in self.gpu_particles.values_mut() {
            if let Some((token, _)) = r.pending.take() {
                r.sim.cancel_pending(token)?;
            }
        }
        Ok(())
    }
    /// Debug readback of the GPU cut: (main, shadow) index counts per clustered
    /// draw of the last frame. Blocks on the GPU; tests and tools only.
    pub fn debug_gpu_lod_counts(&self, draws: usize) -> Result<Vec<(u32, u32)>> {
        let d = &self.gpu.device;
        let size = (draws as u64 * 40).max(40);
        let staging = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lod args readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.lod_gpu.args, 0, &staging, 0, size);
        self.gpu.queue.submit(Some(enc.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        d.poll(wgpu::PollType::wait_indefinitely())?;
        rx.recv().context("readback")??;
        let words: Vec<u32> = bytemuck::cast_slice(&staging.slice(..).get_mapped_range()?).to_vec();
        Ok((0..draws)
            .map(|i| (words[i * 10], words[i * 10 + 5]))
            .collect())
    }
    /// Cluster-LOD statistics of the last encoded frame.
    pub fn lod_stats(&self) -> LodStats {
        self.lod_stats
    }
    /// Irradiance volume refresh statistics of the last encoded frame.
    pub fn gi_stats(&self) -> GiStats {
        self.gi.stats
    }
    /// Debug readback of irradiance probe states: (usable, back-face
    /// fraction, refreshed, 0) per probe of the current volume.
    pub fn debug_gi_probe_states(&self) -> Result<Vec<[f32; 4]>> {
        let d = &self.gpu.device;
        let probes = self.gi.stats.probes as u64;
        let size = (probes * GI_PROBE_BYTES).max(16);
        let staging = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gi readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.local_shadows.matrices, GI_OFFSET, &staging, 0, size);
        self.gpu.queue.submit(Some(enc.finish()));
        let (tx, rx) = std::sync::mpsc::channel();
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        d.poll(wgpu::PollType::wait_indefinitely())?;
        rx.recv().context("readback")??;
        let v: Vec<[f32; 4]> = bytemuck::cast_slice(&staging.slice(..).get_mapped_range()?).to_vec();
        Ok((0..probes as usize).map(|i| v[i * 4 + 3]).collect())
    }
    /// Reflection probe statistics of the last encoded frame.
    pub fn probe_stats(&self) -> crate::probes::ProbeStats {
        self.probes.stats
    }
    /// Clustered light statistics of the last encoded frame.
    pub fn light_stats(&self) -> crate::lights::ClusterStats {
        self.light_bufs.stats
    }
    /// Local shadows (requested lights, granted lights, atlas tiles) last frame.
    pub fn local_shadow_stats(&self) -> (usize, usize, usize) {
        (
            self.local_shadows.requested,
            self.local_shadows.granted,
            self.local_shadows.tiles.len(),
        )
    }
    pub fn live_particles(&self) -> usize {
        self.particles.live()
    }
    /// Program draws of the last prepared frame and the distinct errors of
    /// programs that could not be drawn.
    pub fn program_stats(&self) -> serde_json::Value {
        serde_json::json!({"draws": self.programs.draw_count(), "errors": self.program_errors.iter().collect::<Vec<_>>()})
    }
    pub fn vfx_stats(&self) -> serde_json::Value {
        serde_json::json!({"render":self.particles.stats(),"gpu_simulations":self.gpu_particles.values().map(|r|r.sim.stats()).collect::<Vec<_>>(),"resident_gpu_simulation_bytes":self.gpu_particles.values().map(|r|r.sim.draw_particles().size()+r.sim.draw_indices().size()+r.sim.draw_indirect().size()).sum::<u64>(),"live_gpu_particles":null})
    }
    pub fn active(&self) -> bool {
        self.scene.is_some()
    }

    fn material_bind(
        &self,
        m: &MaterialUniform,
        views: [&wgpu::TextureView; 7],
    ) -> wgpu::BindGroup {
        let d = &self.gpu.device;
        let buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pbr material"),
            contents: bytemuck::bytes_of(m),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }];
        for (i, v) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: match i {
                    5 => 7,
                    6 => 8,
                    _ => i as u32 + 1,
                },
                resource: wgpu::BindingResource::TextureView(v),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: 6,
            resource: wgpu::BindingResource::Sampler(&self.material_sampler),
        });
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pbr material"),
            layout: &self.material_bgl,
            entries: &entries,
        })
    }
    fn rt_coverage<T>(m: &crysirror_scene::material::Material<T>) -> RtCoverage {
        RtCoverage {
            effect: m.effect.is_some(),
            cutoff: m.alpha_cutoff,
            uv_transform: [m.uv_scale[0], m.uv_scale[1], m.uv_offset[0], m.uv_offset[1]],
            emissive: m.emissive_factor.map(|e| e * m.emissive_strength),
        }
    }
    fn material_uniform<T>(m: &crysirror_scene::material::Material<T>) -> MaterialUniform {
        MaterialUniform {
            base_color: m.base_color_factor,
            // Toon materials emit nothing; the slot carries the outline colour.
            emissive: match &m.toon {
                Some(t) => t.outline_color,
                None => [
                    m.emissive_factor[0],
                    m.emissive_factor[1],
                    m.emissive_factor[2],
                    m.emissive_strength,
                ],
            },
            params: [
                // Toon materials take no metallic term; the slot carries the
                // shade-from-base switch.
                m.toon.as_ref().map_or(m.metallic_factor, |t| if t.shade_from_base { 1. } else { 0. }),
                // Toon materials take no roughness; the slot carries the
                // key light limit.
                m.toon.as_ref().map_or(m.roughness_factor, |t| t.light_limit),
                m.normal_scale,
                // Toon materials take no occlusion; the slot flags a blend
                // texture (bound in the emissive slot).
                m.toon.as_ref().map_or(m.occlusion_strength, |t| if t.blend_texture.is_some() { 1. } else { 0. }),
            ],
            alpha: [
                m.alpha_mode.code(),
                m.alpha_cutoff,
                // 0 lit, 1 unlit, 2 toon.
                if m.toon.is_some() { 2. } else if m.unlit { 1. } else { 0. },
                if m.opacity_from_alpha || m.toon.as_ref().is_some_and(|t| t.liquid_blobs.is_some() && t.liquid_regions.is_some()) { 1. } else { 0. },
            ],
            uv_transform: [m.uv_scale[0], m.uv_scale[1], m.uv_offset[0], m.uv_offset[1]],
            surface: [
                m.depth_fade,
                m.effect.as_ref().map_or(0., |e| e.uniforms().0),
                // The default flat-normal texture is RGB encoded.
                if m.normal_texture.is_some() {
                    m.normal_encoding.code()
                } else {
                    0.
                },
                m.specular_factor,
            ],
            effect_params: match &m.toon {
                // Toon materials take no effect; their parameters use the slots.
                Some(t) => [
                    [t.rim_color[0], t.rim_color[1], t.rim_color[2], t.rim_power],
                    [t.shadow_color[0], t.shadow_color[1], t.shadow_color[2], t.rim_shift],
                    [
                        t.shininess,
                        t.highlight_rate,
                        t.highlight_power,
                        if t.color_table { 1. } else { 0. },
                    ],
                    [
                        if t.highlight_texture.is_some() { 1. } else { 0. },
                        t.outline_width,
                        if t.cast_shadow_ramp { 1. } else { 0. },
                        t.ambient_scale,
                    ],
                ],
                None => m.effect.as_ref().map_or([[0.; 4]; 4], |e| e.uniforms().1),
            },
            toon: m.toon.as_ref().map_or([0.; 4], |t| t.shadow_rim),
            toon_light: m.toon.as_ref().map_or([0.; 4], |t| t.shadow_light),
            indirect: [m.indirect_light_scale,if m.uv_mask_diffuse.is_some(){1.}else{0.},m.uv_mask_diffuse.unwrap_or(1.),m.temple_stone_normal.map_or(0.,|v|v[0])],
            liquid_tiling: m.toon.as_ref().map_or([1., 1., m.temple_stone_normal.map_or(0.,|v|v[1]), 0.], |t| t.liquid_tiling),
            liquid_color: m.toon.as_ref().map_or([0.; 4], |t| [t.liquid_color[0], t.liquid_color[1], t.liquid_color[2], if t.liquid_blobs.is_some() && t.liquid_regions.is_some() { 1. } else { 0. }]),
            raster: [m.raster_queue.map_or(0., |q| if q.cull_front { 1. } else if !m.double_sided { 2. } else { 0. }), if m.toon.as_ref().is_some_and(|t| t.outline_texture.is_some()) { 1. } else { 0. }, if m.alpha_mode.transparent() { m.blend_alpha_test } else { 0. }, if m.tone_mapped { 0. } else { 1. }],
            line_params: m.toon.as_ref().map_or([[0.; 4]; 2], |t| t.line_model.uniforms()),
            line_color: m.toon.as_ref().filter(|t| t.surface_line_texture.is_some()).map_or([0., 0., 0., -1.], |t| t.line_color),
            shadow_tone_override: m.toon.as_ref().map_or([0.; 4], |t| t.shadow_tone_override),
            toon_shade: m.toon.as_ref().map_or([0.; 4], |t| {
                let kind = match t.shade_kind {
                    crysirror_scene::material::ToonShadeKind::BaseHsv => 0.,
                    crysirror_scene::material::ToonShadeKind::Cloth => 1.,
                    crysirror_scene::material::ToonShadeKind::Fixed => 2.,
                };
                [t.shade_color[0], t.shade_color[1], t.shade_color[2], kind]
            }),
        }
    }
    fn prim(&self, p: &cpu::PbrPrimitive) -> GpuPrim {
        self.prim_lod(p, false)
    }
    fn prim_lod(&self, p: &cpu::PbrPrimitive, lod: bool) -> GpuPrim {
        let d = &self.gpu.device;
        let rt_usage = rt_buffer_usage(d);
        let lod = (lod
            && p.skin_attrs.is_none()
            && p.indices.len() / 3 > 2 * crysirror_asset::cluster::MAX_TRIS)
            .then(|| {
                let positions: Vec<Vec3> = p
                    .vertices
                    .iter()
                    .map(|v| Vec3::from_array(v.position))
                    .collect();
                let dag = crysirror_asset::cluster::build(&positions, &p.indices);
                let mut all = Vec::new();
                let clusters = dag
                    .clusters
                    .iter()
                    .map(|c| {
                        let start = all.len() as u32;
                        all.extend_from_slice(&c.indices);
                        LodCluster {
                            start,
                            count: c.indices.len() as u32,
                            bounds: c.bounds,
                            lod_error: c.lod_error,
                            lod_bounds: c.lod_bounds,
                            parent_error: c.parent_error,
                            parent_bounds: c.parent_bounds,
                        }
                    })
                    .collect();
                let clusters: Vec<LodCluster> = clusters;
                let sphere = |s: crysirror_asset::cluster::Sphere| {
                    [s.center.x, s.center.y, s.center.z, s.radius]
                };
                let table: Vec<GpuCluster> = clusters
                    .iter()
                    .map(|c| GpuCluster {
                        start: c.start,
                        count: c.count,
                        lod_error: c.lod_error,
                        parent_error: if c.parent_error.is_finite() {
                            c.parent_error
                        } else {
                            f32::MAX
                        },
                        lod_bounds: sphere(c.lod_bounds),
                        parent_bounds: sphere(c.parent_bounds),
                        bounds: sphere(c.bounds),
                    })
                    .collect();
                let indices = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cluster LOD indices"),
                    contents: bytemuck::cast_slice(&all),
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::STORAGE,
                });
                let table = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cluster LOD table"),
                    contents: bytemuck::cast_slice(&table),
                    usage: wgpu::BufferUsages::STORAGE,
                });
                let gpu_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("cluster LOD"),
                    layout: &self.lod_gpu.bgl1,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: table.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: indices.as_entire_binding(),
                        },
                    ],
                });
                LodPrim {
                    leaf_indices: clusters
                        .iter()
                        .filter(|c| c.lod_error == 0.)
                        .map(|c| c.count)
                        .sum(),
                    indices,
                    clusters,
                    gpu_bind,
                }
            });
        GpuPrim {
            lod,
            aux: p.aux.as_ref().filter(|a| a.len() == p.vertices.len()).map(|a| {
                // A negative visibility marks legacy assets without the separate attribute.
                let stream: Vec<[f32;5]> = a.iter().enumerate().map(|(i, v)|
                    [v[0],v[1],v[2],v[3],p.baked_sun.as_ref().map_or(-1.,|s| s[i].clamp(0.,1.))]).collect();
                d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("pbr aux"),
                    contents: bytemuck::cast_slice(stream.as_slice()),
                    usage: wgpu::BufferUsages::VERTEX,
                })
            }),
            skin: p.skin_attrs.as_ref().map(|a| {
                let mut bytes = Vec::with_capacity(a.len() * 24);
                for (j, w) in a {
                    for x in j {
                        bytes.extend_from_slice(&x.to_le_bytes());
                    }
                    for x in w {
                        bytes.extend_from_slice(&x.to_le_bytes());
                    }
                }
                d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("pbr skin"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX | rt_usage,
                })
            }),
            vertices: d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("pbr vertices"),
                contents: &bytes_of_vertices(&p.vertices),
                usage: wgpu::BufferUsages::VERTEX | rt_usage,
            }),
            indices: d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("pbr indices"),
                contents: bytemuck::cast_slice(&p.indices),
                usage: wgpu::BufferUsages::INDEX | rt_usage,
            }),
            count: p.indices.len() as u32,
            vertex_count: p.vertices.len(),
            material: p.material,
            bounds: (Vec3::from_array(p.bounds.0), Vec3::from_array(p.bounds.1)),
        }
    }

    fn override_key(client: u32, m: &crysirror_scene::material::MaterialSpec) -> Result<String> {
        Ok(format!("{client}:{}", serde_json::to_string(m)?))
    }
    /// Override key of a model material at an instance opacity (1/1000
    /// steps) and tone mapping.
    fn fade_key(model: &str, material: usize, opacity: Option<f32>, tone_mapped: Option<bool>) -> String {
        let o = opacity.map_or(-1, |o| (o.clamp(0., 1.) * 1000.).round() as i32);
        format!("fade:{o}:{tone_mapped:?}:{material}:{model}")
    }
    /// A model material drawn at an instance opacity: alpha scaled, in the
    /// sorted blended stage with depth writes, a mask cutoff kept as an
    /// alpha test.
    fn faded_material(&self, model: &str, index: usize, opacity: Option<f32>, tone_mapped: Option<bool>) -> GpuMaterial {
        let gpu = &self.models[model];
        let mut m = match opacity {
            Some(o) => gpu.cpu.materials[index].faded(o),
            None => gpu.cpu.materials[index].clone(),
        };
        if let Some(t) = tone_mapped {
            m.tone_mapped = t;
        }
        self.model_material(&m, gpu.materials[index].shader.clone(), &gpu.views)
    }
    fn load_effect(
        &mut self,
        assets: &mut Assets,
        client: u32,
        effect: Option<&crysirror_scene::effect::ShaderEffect>,
    ) -> Result<Option<String>> {
        let Some(asset) = effect.and_then(|e| e.custom_asset()) else {
            return Ok(None);
        };
        let key = assets.key(ClientId(client), asset)?;
        if !self.custom_pipelines.contains_key(&key) {
            ensure!(
                self.custom_pipelines.len() < 32,
                "renderer custom shader limit (32 modules)"
            );
            let bytes = assets.read_for(ClientId(client), asset)?;
            let source = std::str::from_utf8(&bytes).context("custom shader UTF-8")?;
            let pipelines = SurfacePipelines::build(
                &self.gpu,
                &self.frame_bgl,
                &self.material_bgl,
                &self.object_bgl,
                &self.shadow_bgl,
                Some(source),
                self.quality.samples,
            )
            .with_context(|| format!("custom shader client {client} asset {asset}"))?;
            self.custom_pipelines.insert(key.clone(), pipelines);
        }
        Ok(Some(key))
    }
    fn load_override(
        &mut self,
        assets: &mut Assets,
        client: u32,
        m: &crysirror_scene::material::MaterialSpec,
    ) -> Result<()> {
        m.validate_paths()?;
        let key = Self::override_key(client, m)?;
        let live_revisions = |assets: &Assets| -> Result<Vec<(String, u64)>> {
            m.all_textures()
                .into_iter()
                .filter(|p| Self::is_live_texture(p))
                .map(|p| {
                    let surface = assets
                        .surface(ClientId(client), p)
                        .with_context(|| format!("material surface texture {p} is not published"))?;
                    Ok((p.to_string(), surface.revision))
                })
                .collect()
        };
        let live = live_revisions(assets)?;
        if self.overrides.get(&key).is_some_and(|cached| cached.live == live) {
            return Ok(());
        }
        let shader = self.load_effect(assets, client, m.effect.as_ref())?;
        let mut textures = Vec::new();
        let mut views = Vec::new();
        let mut texture_keys = Vec::new();
        // Toon materials bind lookup/shadow/highlight in slots 1, 3 and 6, raw.
        let mut slots = m.textures();
        if let Some(t) = &m.toon {
            let [lookup, shadow, highlight, blend, _, _, line] = t.textures();
            if let Some(texture) = line.or(t.outline_texture.as_ref()) {
                slots[2] = Some(texture);
            }
            [slots[1], slots[3], slots[6]] = [lookup, shadow, highlight];
            if blend.is_some() {
                slots[4] = blend;
            }
        }
        // Toon liquid layer: blobs in the opacity slot (read through its
        // alpha, which the blob texture keeps at 1) and regions in the
        // highlight slot (raw).
        if let Some(t) = m.toon.as_ref().filter(|t| t.liquid_blobs.is_some() && t.liquid_regions.is_some()) {
            slots[5] = t.liquid_blobs.as_ref();
            slots[6] = t.liquid_regions.as_ref();
        }
        let srgb_slot = |i: usize| (i == 0 && !m.base_color_linear) || i == 4 || (i == 6 && m.toon.is_none());
        for (i, path) in slots.into_iter().enumerate() {
            if let Some(path) = path {
                let srgb = srgb_slot(i);
                if !Self::is_live_texture(path) {
                    let shared = format!("{client}@{}:{srgb}:{path}", assets.revision(ClientId(client)));
                    if let Some((t, v)) = self.override_textures.get(&shared) {
                        textures.push(t.clone());
                        views.push(Some(v.clone()));
                        texture_keys.push(shared);
                        continue;
                    }
                    let surface =
                        crysirror_image::decode_standard(&assets.read_for(ClientId(client), path)?)?;
                    let levels = cpu::mip_chain(surface.width, surface.height, surface.rgba, srgb);
                    let (t, v) =
                        Self::upload_rgba(&self.gpu, surface.width, surface.height, &levels, srgb);
                    self.override_textures.insert(shared.clone(), (t.clone(), v.clone()));
                    textures.push(t);
                    views.push(Some(v));
                    texture_keys.push(shared);
                    continue;
                }
                let surface = if Self::is_live_texture(path) {
                    let live = assets
                        .surface(ClientId(client), path)
                        .with_context(|| format!("material surface texture {path} is not published"))?;
                    crysirror_image::ImageSurface {
                        width: live.width,
                        height: live.height,
                        rgba: live.rgba.to_vec(),
                    }
                } else {
                    crysirror_image::decode_standard(&assets.read_for(ClientId(client), path)?)?
                };
                let srgb = srgb_slot(i);
                let levels = cpu::mip_chain(surface.width, surface.height, surface.rgba, srgb);
                let (t, v) =
                    Self::upload_rgba(&self.gpu, surface.width, surface.height, &levels, srgb);
                textures.push(t);
                views.push(Some(v));
            } else {
                views.push(None)
            }
        }
        let fallback = [0, 1, 2, 1, 0, 1, 0];
        let v: Vec<_> = views
            .iter()
            .enumerate()
            .map(|(i, v)| v.as_ref().unwrap_or(&self.defaults[fallback[i]]))
            .collect();
        let bind = self.material_bind(
            &Self::material_uniform(m),
            v.try_into()
                .map_err(|_| anyhow::anyhow!("material slots"))?,
        );
        self.overrides.insert(
            key,
            CachedMaterial {
                material: GpuMaterial {
                    shader,
                    bind,
                    outline: m.toon.as_ref().is_some_and(|t| t.outline_width > 0.),
                    double_sided: m.double_sided || m.raster_queue.is_some_and(|q| q.cull_front),
                    alpha: m.alpha_mode,
                    raster: RasterPolicy::from_material(m),
                    rt: Self::rt_coverage(m),
                },
                _textures: textures,
                live,
                texture_keys,
            },
        );
        Ok(())
    }
    /// Dynamic engine images: canvas surfaces and published image resources.
    fn is_live_texture(path: &str) -> bool {
        path.starts_with(crysirror_runtime::assets::SURFACE_PREFIX)
            || path.starts_with("__image_resource/")
    }
    fn load_model(&mut self, assets: &mut Assets, client: u32, asset: &str) -> Result<bool> {
        let _span = self.profiler.span(self.profile_frame, "pbr.model_upload");
        let key = format!("{client}@{}:{asset}", assets.revision(ClientId(client)));
        let want_lod = self
            .scene
            .as_ref()
            .is_some_and(|s| s.environment.geometry_lod.is_some());
        if self
            .models
            .get(&key)
            .is_some_and(|m| m.lod_built || !want_lod)
        {
            return Ok(true);
        }
        let Some(mut model) = assets.model_for(ClientId(client), asset)? else {
            return Ok(false);
        };
        // Optional provenance for draw picking. Keep the small glTF descriptor
        // only: never copy buffers or embedded texture data into the trace.
        if let Some(dir)=hdr_probe::model_descriptor_dir() {
            if let Some(file)=std::path::Path::new(asset).file_name() {
                let out=dir.join(file).with_extension("json");
                if !out.exists() {
                    if let Ok(b)=assets.read_for(ClientId(client),asset) {
                        if b.get(..4)==Some(b"glTF") && b.get(16..20)==Some(b"JSON") {
                            if let Some(n)=b.get(12..16).and_then(|v|v.try_into().ok()).map(u32::from_le_bytes) {
                                if let Some(j)=20usize.checked_add(n as usize).and_then(|e|b.get(20..e)) {
                                    if let Ok(v)=serde_json::from_slice::<serde_json::Value>(j) {
                                        let slim=serde_json::json!({"meshes":v["meshes"],"nodes":v["nodes"],"materials":v["materials"]});
                                        if let Ok(data)=serde_json::to_vec(&slim) {let _=std::fs::write(out,data);}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let shader_keys = model
            .materials
            .iter()
            .map(|m| self.load_effect(assets, client, m.effect.as_ref()))
            .collect::<Result<Vec<_>>>()?;
        let mut textures = Vec::new();
        let mut views = Vec::new();
        let sources = assets.take_generated_upload(ClientId(client), asset, &model);
        for (index, img) in model.images.iter().enumerate() {
            let source = sources.as_ref().map(|list| &list[index]);
            let (texture, view) = self.model_textures.upload(&self.gpu, img, source);
            textures.push(texture);
            views.push(view);
        }
        if sources.is_some() && let Some(owned) = Arc::get_mut(&mut model) {
            // Posing uses nodes and geometry. Materials index the GPU views.
            owned.images.clear();
        }
        let materials = model
            .materials
            .iter()
            .enumerate()
            .map(|(index, m)| self.model_material(m, shader_keys[index].clone(), &views))
            .collect();
        let lod_built = self
            .scene
            .as_ref()
            .is_some_and(|s| s.environment.geometry_lod.is_some());
        let meshes = model
            .meshes
            .iter()
            .map(|m| m.iter().map(|p| self.prim_lod(p, lod_built)).collect())
            .collect();
        self.models.insert(
            key,
            GpuModel {
                lod_built,
                cpu: model,
                meshes,
                materials,
                _textures: textures,
                views,
            },
        );
        Ok(true)
    }

    /// A model material's GPU form over the model's texture views.
    fn model_material(&self, m: &crysirror_scene::material::Material<usize>, shader: Option<String>, views: &[wgpu::TextureView]) -> GpuMaterial {
        let pick = |i: Option<usize>, fallback: usize| {
            i.and_then(|i| views.get(i))
                .unwrap_or(&self.defaults[fallback])
        };
        GpuMaterial {
            raster: RasterPolicy::from_material(m),
            rt: Self::rt_coverage(m),
            shader,
            bind: self.material_bind(
                &Self::material_uniform(m),
                [
                    pick(m.base_color_texture, 0),
                    // Toon: lookup, shadow and highlight textures.
                    pick(m.toon.as_ref().map_or(m.metallic_roughness_texture, |t| t.lookup_texture), 1),
                    pick(m.toon.as_ref().and_then(|t| t.surface_line_texture.or(t.outline_texture)).or(m.normal_texture), 2),
                    pick(m.toon.as_ref().map_or(m.occlusion_texture, |t| t.shadow_texture), 1),
                    // Toon: the blend texture when present.
                    pick(m.toon.as_ref().and_then(|t| t.blend_texture).or(m.emissive_texture), 0),
                    // Toon liquid layer: blobs in the opacity slot,
                    // regions in the highlight slot.
                    pick(m.toon.as_ref().and_then(|t| t.liquid_blobs.filter(|_| t.liquid_regions.is_some())).or(m.opacity_texture), 1),
                    pick(m.toon.as_ref().map_or(m.specular_texture, |t| if t.liquid_blobs.is_some() && t.liquid_regions.is_some() { t.liquid_regions } else { t.highlight_texture }), 0),
                ],
            ),
            double_sided: m.double_sided || m.raster_queue.is_some_and(|q| q.cull_front),
            outline: m.toon.as_ref().is_some_and(|t| t.outline_width > 0.),
            alpha: m.alpha_mode,
        }
    }
    fn terrain_key(client: u32, spec: &crysirror_scene::terrain::TerrainSpec) -> String {
        format!(
            "terrain:{client}:{}",
            serde_json::to_string(spec).unwrap_or_default()
        )
    }
    fn load_terrain(
        &mut self,
        assets: &mut Assets,
        client: u32,
        spec: &crysirror_scene::terrain::TerrainSpec,
    ) -> Result<()> {
        let key = Self::terrain_key(client, spec);
        if self.models.contains_key(&key) {
            return Ok(());
        }
        let bytes = match &spec.heightmap {
            Some(p) => Some(assets.read_for(ClientId(client), p)?.to_vec()),
            None => None,
        };
        let grid = crysirror_asset::terrain::heights(spec, bytes.as_deref())?;
        let (prim, image, material) = crysirror_asset::terrain::mesh(spec, &grid);
        let (tex, view) =
            Self::upload_rgba(&self.gpu, image.width, image.height, &image.levels, true);
        let mat = GpuMaterial {
            raster: RasterPolicy::from_material(&material),
            rt: Self::rt_coverage(&material),
            outline: false,
            shader: None,
            bind: self.material_bind(
                &Self::material_uniform(&material),
                [
                    &view,
                    &self.defaults[1],
                    &self.defaults[2],
                    &self.defaults[1],
                    &self.defaults[3],
                    &self.defaults[1],
                    &self.defaults[0],
                ],
            ),
            double_sided: false,
            alpha: AlphaMode::Opaque,
        };
        let gp = self.prim(&prim);
        self.models.insert(
            key,
            GpuModel {
                // Terrain keeps its own grid LOD path; never rebuilt for clusters.
                lod_built: true,
                cpu: Arc::new(cpu::PbrModel {
                    meshes: vec![vec![prim]],
                    materials: vec![material],
                    ..Default::default()
                }),
                meshes: vec![vec![gp]],
                materials: vec![mat],
                _textures: vec![Arc::new(tex)],
                views: vec![view],
            },
        );
        Ok(())
    }
    fn load_env(
        &mut self,
        assets: &mut Assets,
        client: u32,
        hdr: Option<&str>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<()> {
        let key = format!("{client}:{}", hdr.unwrap_or("<procedural>"));
        if self.env.as_ref().is_some_and(|e| e.key == key) {
            return Ok(());
        }
        let img = match hdr {
            Some(path) => cpu::load_hdr(&assets.read_for(ClientId(client), path)?)
                .with_context(|| format!("environment {path}"))?,
            None => procedural_sky(512, 256),
        };
        ensure!(
            img.width <= self.gpu.device.limits().max_texture_dimension_2d,
            "environment exceeds device texture size"
        );
        // Source with a float box-filtered mip chain (used for filtered importance sampling).
        let levels = equirect_levels(&img);
        let sh = project_sh9(
            &levels
                .iter()
                .find(|l| l.0 <= 128)
                .unwrap_or(levels.last().unwrap()),
        );
        let d = &self.gpu.device;
        let src_tex = upload_levels(&self.gpu, "environment source", &levels);
        let source = src_tex.create_view(&Default::default());
        let pre_tex = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("environment prefiltered"),
            size: wgpu::Extent3d {
                width: PREFILTER_W,
                height: PREFILTER_W / 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: PREFILTER_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        for mip in 0..PREFILTER_MIPS {
            let roughness = mip as f32 / (PREFILTER_MIPS - 1) as f32;
            let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("prefilter params"),
                contents: bytemuck::cast_slice(&[
                    roughness,
                    img.width as f32,
                    levels.len() as f32,
                    0.,
                ]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("prefilter"),
                layout: &self.step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.env_sampler),
                    },
                ],
            });
            let target = view_mips(&pre_tex, mip, 1);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("prefilter"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.prefilter);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let prefiltered = pre_tex.create_view(&Default::default());
        self.env = Some(GpuEnv {
            key,
            source,
            prefiltered,
            sh,
            _textures: [src_tex, pre_tex],
        });
        Ok(())
    }

    fn ensure_targets(&mut self, size: [u32; 2], planar:bool, fog_pattern:bool,shared:bool) {
        if self.targets.as_ref().is_some_and(|t| t.size == size && t.planar_color.is_some()==planar && t.fog_pattern.is_some()==fog_pattern && t.screen_surface.is_some()==shared) {
            return;
        }
        let d = &self.gpu.device;
        let mk = |label: &str, size: [u32; 2], format, samples, usage| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
            .create_view(&Default::default())
        };
        let ra = wgpu::TextureUsages::RENDER_ATTACHMENT;
        // Only these opaque-pass attachments are cleared, never sampled or loaded by a
        // later pass. Their distinct resolve targets retain all scene data.
        let transient = std::env::var_os("CRYSIRROR_WGPU_TRANSIENT_RASTER_TARGETS").as_deref()
            == Some(std::ffi::OsStr::new("1"))
            && self.gpu.adapter.get_info().transient_saves_memory == Some(true);
        let temporary = if transient { ra | wgpu::TextureUsages::TRANSIENT_ATTACHMENT } else { ra };
        let rs = ra | wgpu::TextureUsages::TEXTURE_BINDING | hdr_probe::copy_usage();
        let mut bloom = Vec::new();
        let mut s = size;
        for _ in 0..BLOOM_LEVELS {
            s = [(s[0] / 2).max(1), (s[1] / 2).max(1)];
            bloom.push((mk("bloom", s, HDR, 1, rs), s));
        }
        let ao_format = wgpu::TextureFormat::Rgba8Unorm;
        // Reflections and diffuse GI share one sampled texture binding (the
        // forward material stage already uses its 16-texture budget).
        let lighting = d.create_texture(&wgpu::TextureDescriptor {
            label: Some("screen ray lighting array"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 3 + u32::from(planar) + u32::from(fog_pattern) + u32::from(shared),
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR,
            usage: if self.hardware_rt.is_some() {
                rs | wgpu::TextureUsages::STORAGE_BINDING
            } else {
                rs
            },
            view_formats: &[],
        });
        let lighting_array = lighting.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let lighting_layer = |layer| {
            lighting.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        self.targets = Some(Targets {
            size,
            msaa_color: (self.quality.samples > 1).then(|| mk("hdr msaa", size, HDR, self.quality.samples, temporary)),
            msaa_depth: mk("depth msaa", size, DEPTH, self.quality.samples, temporary),
            resolved: mk("hdr resolved", size, HDR, 1, rs),
            composite: mk("HDR transparency composite", size, HDR, 1, rs),
            dof_targets: None, reduced_particles:None,
            pre_depth: mk("prepass depth", size, DEPTH, 1, rs | wgpu::TextureUsages::COPY_SRC),
            transparency_depth: None,
            // Reuse the allocation of the pre-existing normal attachment as the
            // last sampled layer. No extra surface, binding, or copy at 720p.
            normal: lighting_layer(2+u32::from(planar)+u32::from(fog_pattern)),
            rt_ao: self.hardware_rt.as_ref().map(|_| {
                mk(
                    "hardware RT AO/visibility",
                    size,
                    HDR,
                    1,
                    wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                )
            }),
            velocity: mk(
                "motion vectors",
                size,
                wgpu::TextureFormat::Rg16Float,
                1,
                rs,
            ),
            ao_raw: mk("ssao raw", size, ao_format, 1, rs),
            ao: mk("ssao", size, ao_format, 1, rs),
            history: [
                mk("taa history a", size, HDR, 1, rs),
                mk("taa history b", size, HDR, 1, rs),
            ],
            history_valid: false,
            bloom,
            ssr: lighting_layer(0),
            pixel_gi: lighting_layer(1),
            lighting_no_planar:lighting.create_view(&wgpu::TextureViewDescriptor {
                dimension:Some(wgpu::TextureViewDimension::D2Array),array_layer_count:Some(2),..Default::default()
            }),
            planar_color:planar.then(||lighting_layer(2)),
            fog_pattern:fog_pattern.then(||lighting_layer(2+u32::from(planar))),
            screen_surface:shared.then(||lighting_layer(3+u32::from(planar)+u32::from(fog_pattern))),
            normal_read:lighting.create_view(&wgpu::TextureViewDescriptor{
                dimension:Some(wgpu::TextureViewDimension::D2Array),base_array_layer:2+u32::from(planar)+u32::from(fog_pattern),
                array_layer_count:Some(1),..Default::default()
            }),
            lighting_array,
            prev_hdr: mk("previous HDR frame", size, HDR, 1, rs),
            prev_valid: false,
        });
    }

    /// Record the whole PBR frame and tonemap it into `target` at viewport `vp`.
    pub fn encode(
        &mut self,
        assets: &mut Assets,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        canvas: [u32; 2],
        vp: [f32; 4],
    ) -> Result<()> {
        let _span = self.profiler.span(self.profile_frame, "pbr.encode");
        ensure!(self.gpu_particles.values().all(|r|r.pending.is_none()),
            "previous PBR VFX encoding is pending; submit + after_submit, or abandon its encoder and cancel_unsubmitted_vfx before encoding again");
        if !self.pipelines.validation.ready()? { return Err(crate::pipeline::PreparationPending.into()); }
        for pipelines in self.custom_pipelines.values_mut() {
            if !pipelines.validation.ready()? { return Err(crate::pipeline::PreparationPending.into()); }
        }
        self.hardware_encoded = false;
        let use_rt = self.hardware_rt.is_some();
        assets.poll_tasks();
        let mut scene = self.scene.clone().context("no PBR scene")?;
        if self.vfx_epoch != scene.vfx_epoch {
            self.gpu_particles.clear();
            self.vfx_epoch = scene.vfx_epoch;
        }
        let env = scene.environment.clone();
        if match (&self.drawable_uv_mask,&env.drawable_uv_mask){(Some(a),Some(b))=>!Arc::ptr_eq(a,b),(None,None)=>false,_=>true}{
            let blank=[0u32;1024];
            let pix=env.drawable_uv_mask.as_ref().map_or(blank.as_slice(),|m|m.as_slice());
            self.gpu.queue.write_buffer(&self.local_shadows.matrices,UV_MASK_OFFSET,bytemuck::cast_slice(pix));
            self.drawable_uv_mask=env.drawable_uv_mask.clone();
        }
        let field_changed = match (&self.projected_normal_field, &env.projected_normals) {
            (Some(a),Some(b)) => !Arc::ptr_eq(a,b),
            (None,None) => false,
            _ => true,
        };
        if field_changed {
            self.projected_normal_words=env.projected_normals.as_deref().map_or_else(Vec::new, |f| f.gpu_words());
            self.projected_normal_revision=self.projected_normal_revision.wrapping_add(1);
            self.projected_normal_field = env.projected_normals.clone();
        }

        self.load_env(
            assets,
            scene.environment_client,
            env.hdr.as_deref(),
            encoder,
        )?;
        // Queue the next generated GLBs before model_for joins the first
        // import. Keep the order of draws, uploads and errors unchanged.
        let mut active_models = std::collections::HashSet::new();
        let mut pending = Vec::new();
        let blocking = !assets.is_nonblocking();
        for i in &scene.instances {
            match &i.drawable {
                PbrDrawable::Model { client, asset, .. }
                | PbrDrawable::Scene { client, asset, .. } => {
                    let key = format!("{client}@{}:{asset}", assets.revision(ClientId(*client)));
                    let cold = blocking && asset.starts_with("__crysirror/")
                        && asset.ends_with(".glb") && !self.models.contains_key(&key);
                    if active_models.insert(key) && cold {
                        pending.push((*client, asset.as_str()));
                    }
                }
                PbrDrawable::Terrain { client, spec } => {
                    active_models.insert(Self::terrain_key(*client, spec));
                }
                _ => {}
            }
        }
        const IMPORT_WINDOW: usize = 3;
        let mut scheduled = 0;
        let mut consumed = 0;
        self.models.retain(|key, _| active_models.contains(key));
        self.model_textures.prune();
        let mut ready_models = std::collections::HashSet::new();
        for inst in &scene.instances {
            match &inst.drawable {
                PbrDrawable::Model { client, asset, .. }
                | PbrDrawable::Scene { client, asset, .. } => {
                    if pending.get(consumed) == Some(&(*client, asset.as_str())) {
                        // Never enqueue past a failed request. The first-use
                        // path reports any real error for that same instance.
                        while scheduled < (consumed + IMPORT_WINDOW).min(pending.len()) {
                            let (owner, path) = pending[scheduled];
                            if !assets.prefetch_generated_model(ClientId(owner), path) {
                                break;
                            }
                            scheduled += 1;
                        }
                        consumed += 1;
                        scheduled = scheduled.max(consumed);
                    }
                    if self.load_model(assets, *client, asset)? {
                        ready_models.insert((*client, asset.clone()));
                    }
                }
                PbrDrawable::Terrain { client, spec } => {
                    self.load_terrain(assets, *client, spec)?
                }
                PbrDrawable::Triangles { .. } | PbrDrawable::Lines { .. } | PbrDrawable::Program { .. } => {}
            }
        }
        if self.programs.surface_frame.is_none(){self.programs.surface_frame=Some(self.frame_bgl.clone());}
        for error in self.programs.prepare(&self.gpu, assets, &scene, self.quality.samples)? {
            if self.program_errors.len() < 256 {
                self.program_errors.insert(error);
            }
        }
        let models_complete = scene
            .instances
            .iter()
            .all(|instance| match &instance.drawable {
                PbrDrawable::Model { client, asset, .. }
                | PbrDrawable::Scene { client, asset, .. } => {
                    ready_models.contains(&(*client, asset.clone()))
                }
                _ => true,
            });
        // Do not bake an empty reflection capture while model imports are pending.
        if !models_complete {
            scene.probes.retain(|probe| probe.source.is_some());
        }
        let resource_stamp = {
            use std::hash::{Hash, Hasher};
            let mut keys: Vec<_> = ready_models.iter().collect();
            keys.sort();
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            for (client, path) in keys {
                client.hash(&mut hash);
                path.hash(&mut hash);
                assets.revision(ClientId(*client)).hash(&mut hash);
            }
            hash.finish()
        };
        scene.instances.retain(|instance| match &instance.drawable {
            PbrDrawable::Model { client, asset, .. } | PbrDrawable::Scene { client, asset, .. } => {
                ready_models.contains(&(*client, asset.clone()))
            }
            _ => true,
        });
        let mut pose_keys = Vec::new();
        let mut pose_requests: Vec<crysirror_asset::anim::LocalPoseRequest> = Vec::new();
        let mut joint_deltas = Vec::new();
        let mut joint_delta_mixes = Vec::new();
        let mut ordered_crossfades = Vec::new();
        let mut pose_links: Vec<(Option<u64>, Option<&str>, &[(String, crysirror_scene::components::NodePose)])> =
            Vec::new();
        let mut live_clips = std::collections::HashSet::new();
        let mut pose_matrices: Vec<Mat4> = Vec::new();
        for instance in &scene.instances {
            if let PbrDrawable::Scene {
                client,
                asset,
                animation,
                follow,
                attach,
                nodes,
                ..
            } = &instance.drawable
            {
                let key = format!("{client}@{}:{asset}", assets.revision(ClientId(*client)));
                let model = self.models[&key].cpu.clone();
                let mut layers = Vec::with_capacity(animation.len());
                let mut offsets = Vec::new();
                let mut mixes = Vec::new();
                let mut fades = Vec::new();
                for l in animation {
                    let (source_key, source) = match &l.source {
                        None => (key.clone(), model.clone()),
                        Some(path) => {
                            // A library still importing contributes no layer yet.
                            let Some(source) = assets.model_for(ClientId(*client), path)? else {
                                continue;
                            };
                            (format!("{client}@{}:{path}", assets.revision(ClientId(*client))), source)
                        }
                    };
                    let id = (key.clone(), source_key, l.clip.clone());
                    let clip = match self.bound_clips.get(&id) {
                        Some(c) => c.clone(),
                        None => {
                            let index = crysirror_asset::anim::clip_index(&source, &l.clip).with_context(|| {
                                format!("{}: no animation clip '{}'", l.source.as_deref().unwrap_or(asset), l.clip)
                            })?;
                            let clip = Arc::new(if l.source.is_some() {
                                crysirror_asset::anim::retarget(&source, &source.animations[index], &model)
                            } else {
                                source.animations[index].clone()
                            });
                            self.bound_clips.insert(id.clone(), clip.clone());
                            clip
                        }
                    };
                    live_clips.insert(id);
                    // A validated pair always shares its source. If the
                    // library is still importing both entries are skipped.
                    if l.joint_delta {
                        offsets.push(layers.len());
                        if let Some(mix) = l.joint_delta_mix { mixes.push((layers.len(), mix)); }
                    }
                    // Validated fold inputs share a source; while not ready
                    // none of its poses, offsets or fold entries are emitted.
                    if let Some(fraction) = l.crossfade_to { fades.push((layers.len(), fraction)); }
                    layers.push(crysirror_asset::anim::PoseLayer {
                        clip,
                        time: l.time,
                        weight: l.weight,
                        looping: l.looping,
                        layer: l.blend_layer,
                        additive: l.additive,
                    });
                }
                pose_keys.push(instance.key);
                pose_matrices.push(Mat4::from_cols_array_2d(&instance.matrix));
                pose_requests.push((model, layers));
                joint_deltas.push(offsets);
                joint_delta_mixes.push(mixes);
                ordered_crossfades.push(fades);
                pose_links.push((*follow, attach.as_deref(), nodes.as_slice()));
            }
        }
        self.bound_clips.retain(|id, _| live_clips.contains(id));
        let mut locals =
            crysirror_asset::anim::local_poses_parallel_with_ordered_crossfades(
                &assets.cpu_tasks(), &pose_requests, &joint_deltas, &joint_delta_mixes, &ordered_crossfades)?;
        // Followers take their leader's final local pose, then their own
        // procedural nodes; chains resolve leader-first, cycles are cut.
        let slot: HashMap<u64, usize> = pose_keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        let mut done = vec![false; locals.len()];
        for start in 0..locals.len() {
            let mut chain = vec![start];
            while let Some(next) = pose_links[*chain.last().unwrap()]
                .0
                .and_then(|k| slot.get(&k).copied())
                .filter(|n| !done[*n] && !chain.contains(n) && chain.len() < 16)
            {
                chain.push(next);
            }
            for &i in chain.iter().rev() {
                if done[i] {
                    continue;
                }
                if let Some(j) = pose_links[i].0.and_then(|k| slot.get(&k).copied()).filter(|j| done[*j]) {
                    let leader = locals[j].clone();
                    crysirror_asset::anim::follow(&pose_requests[i].0, &mut locals[i], &pose_requests[j].0, &leader);
                    if let Some(node) = pose_links[i].1 {
                        crysirror_asset::anim::attach(&pose_requests[i].0, &mut locals[i], &pose_requests[j].0, &leader, node);
                    }
                }
                crysirror_asset::anim::override_nodes(
                    &pose_requests[i].0,
                    &mut locals[i],
                    pose_links[i].2.iter().map(|(n, p)| (n.as_str(), p)),
                );
                done[i] = true;
            }
        }
        // Spring bones after the animated and procedural pose.
        for (i, (model, _)) in pose_requests.iter().enumerate() {
            if model.springs.is_empty() {
                continue;
            }
            let state = self.spring_states.entry(pose_keys[i]).or_default();
            crysirror_asset::spring::simulate(model, &model.springs, &mut locals[i], pose_matrices[i], state, scene.time);
        }
        let live: std::collections::HashSet<u64> = pose_keys.iter().copied().collect();
        self.spring_states.retain(|k, _| live.contains(k));
        let poses: Vec<Vec<Mat4>> = pose_requests
            .iter()
            .zip(&locals)
            .map(|((model, _), local)| crysirror_asset::anim::global_pose(model, local))
            .collect();
        let mut poses: HashMap<_, _> = pose_keys.into_iter().zip(poses).collect();
        let mut used: std::collections::HashSet<String> = scene
            .instances
            .iter()
            .filter_map(|i| i.material.as_ref())
            .map(|(c, m)| Self::override_key(*c, m))
            .collect::<Result<_>>()?;
        // Instance opacity draws model materials through derived overrides.
        let mut faded = Vec::new();
        for inst in &scene.instances {
            if let PbrDrawable::Scene { client, asset, opacity, tone_mapped, .. } = &inst.drawable
                && (opacity.is_some() || tone_mapped.is_some())
            {
                let model = format!("{client}@{}:{asset}", assets.revision(ClientId(*client)));
                let Some(count) = self.models.get(&model).map(|m| m.materials.len()) else { continue };
                for index in 0..count {
                    let key = Self::fade_key(&model, index, *opacity, *tone_mapped);
                    if used.insert(key.clone()) {
                        faded.push((key, model.clone(), index, *opacity, *tone_mapped));
                    }
                }
            }
        }
        ensure!(
            used.len() <= 256,
            "more than 256 distinct material overrides in one frame"
        );
        self.overrides.retain(|k, _| used.contains(k));
        for inst in &scene.instances {
            if let Some((client, material)) = &inst.material {
                self.load_override(assets, *client, material)?;
            }
        }
        for (key, model, index, opacity, tone_mapped) in faded {
            if !self.overrides.contains_key(&key) {
                let material = self.faded_material(&model, index, opacity, tone_mapped);
                self.overrides.insert(key, CachedMaterial { material, _textures: Vec::new(), live: Vec::new(), texture_keys: Vec::new() });
            }
        }
        let held: std::collections::HashSet<&String> = self
            .overrides
            .values()
            .flat_map(|m| m.texture_keys.iter())
            .collect();
        self.override_textures.retain(|k, _| held.contains(k));
        for pipelines in self.custom_pipelines.values_mut() {
            if !pipelines.validation.ready()? { return Err(crate::pipeline::PreparationPending.into()); }
        }
        if let Some(lut) = env.color_lut.as_ref().filter(|x| x.contribution > 0.) {
            if !self.color_lut.as_ref().is_some_and(|(client,path,_)|
                *client == scene.environment_client && path == &lut.texture) {
                let bytes = assets.read_for(ClientId(scene.environment_client), &lut.texture)?;
                let image = crysirror_image::decode_standard(&bytes)?;
                anyhow::ensure!((2..=64).contains(&image.height) && image.width == image.height * image.height,
                    "color LUT requires an N² × N strip (2..64)");
                let (_,view) = Self::upload_rgba(&self.gpu,image.width,image.height,&[image.rgba],false);
                self.color_lut = Some((scene.environment_client,lut.texture.clone(),view));
            }
        } else {
            self.color_lut = None;
        }
        let pattern=env.fog.as_ref().and_then(|f|f.texture_modulation.as_ref()).filter(|n|n.strength>0.);
        if let Some(n)=pattern {
            if !self.fog_pattern_image.as_ref().is_some_and(|(c,p,_)|*c==scene.environment_client && p==&n.texture) {
                let image=crysirror_image::decode_standard(&assets.read_for(ClientId(scene.environment_client), &n.texture)?)?;
                // The post texture is a scalar data texture, not a colour map.
                let mips=cpu::mip_chain(image.width,image.height,image.rgba,false);
                let (_,v)=Self::upload_rgba(&self.gpu,image.width,image.height,&mips,false);
                self.fog_pattern_image=Some((scene.environment_client,n.texture.clone(),v));
            }
        } else {self.fog_pattern_image=None;}
        let fog_size=canvas.map(|n|n.div_ceil(8));
        self.ensure_targets(canvas,env.planar_reflection.is_some(),pattern.is_some(),env.screen_surface_lighting);

        // Flat drawables get transient buffers/materials for this frame.
        let mut flat: Vec<(GpuPrim, GpuMaterial)> = Vec::new();
        let mut flat_cpu: Vec<Arc<cpu::PbrPrimitive>> = Vec::new();
        struct DrawRef {
            raster: RasterPolicy,
            /// Camera and shadow-map participation of the instance.
            casting: crysirror_scene::components::ShadowCasting,
            owner: u32,
            /// Stable identity across frames (instance and primitive).
            key: u64,
            override_key: Option<String>,
            object: u32,
            kind: usize, // 0 model, 1 flat
            model: Option<String>,
            mesh: u32,
            prim: usize,
            flat: usize,
            skinned: bool,
            /// Cluster-LOD index ranges for this frame (empty = whole primitive).
            ranges: Vec<std::ops::Range<u32>>,
            /// GPU-selected cut: indirect args slot pair (main = 2n, shadow = 2n+1).
            gpu: Option<u64>,
            /// Draws from this instance's morphed vertex buffer (`morph_buffers[key]`).
            morph: bool,
        }
        let mut palettes: Vec<[[f32; 4]; 4]> = Vec::new();
        let mut diffuse_probe_words = Vec::<u32>::new();
        let mut next_prev_palettes: HashMap<u64, Vec<[[f32; 4]; 4]>> = HashMap::new();
        // Morph targets: (draw key, weights hash, blended vertices to upload).
        let mut morph_uploads: Vec<(u64, u64, Vec<cpu::PbrVertex>)> = Vec::new();
        let mut morph_live: std::collections::HashSet<u64> = std::collections::HashSet::new();
        let mut next_prev_models: HashMap<u64, [[f32; 4]; 4]> = HashMap::new();
        let mut draws = Vec::new();
        let mut objects: Vec<ObjectUniform> = Vec::new();
        let mut lines: Vec<LineVertex> = Vec::new();
        let mut overlay_lines: Vec<LineVertex> = Vec::new();
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for inst in &scene.instances {
            let override_key = inst
                .material
                .as_ref()
                .map(|(c, m)| Self::override_key(*c, m))
                .transpose()?;
            let m = Mat4::from_cols_array_2d(&inst.matrix);
            let obj = objects.len() as u32;
            let prev_model = *self.prev_models.get(&inst.key).unwrap_or(&inst.matrix);
            next_prev_models.insert(inst.key, inst.matrix);
            // Fragment-visible clustered-light storage already exists on downlevel
            // renderers. Only instances with an authored local probe append words.
            let probe_slot = if let Some(sh) = &inst.diffuse_probe {
                let slot = diffuse_probe_words.len() as u32 + 1;
                diffuse_probe_words.extend(sh.iter().flatten().map(|v| v.to_bits()));
                slot
            } else { 0 };
            objects.push(ObjectUniform {
                model: inst.matrix,
                normal: m.inverse().transpose().to_cols_array_2d(),
                prev_model,
                skin: [0,0,0,probe_slot],
                uv: [0.; 4],
                liquid: [0.; 4],
                diagnostic: [0;4],
            });
            let grow = |b: (Vec3, Vec3), lo: &mut Vec3, hi: &mut Vec3| {
                for i in 0..8 {
                    let c = Vec3::new(
                        if i & 1 == 0 { b.0.x } else { b.1.x },
                        if i & 2 == 0 { b.0.y } else { b.1.y },
                        if i & 4 == 0 { b.0.z } else { b.1.z },
                    );
                    let w = m.transform_point3(c);
                    *lo = lo.min(w);
                    *hi = hi.max(w);
                }
            };
            match &inst.drawable {
                // Drawn by the program renderer.
                PbrDrawable::Program { .. } => {}
                PbrDrawable::Lines { positions, colors, overlay } => {
                    let list = if *overlay { &mut overlay_lines } else { &mut lines };
                    for (p, c) in positions.iter().zip(colors) {
                        let w = m.transform_point3(Vec3::from_array(*p));
                        list.push(LineVertex { position: w.to_array(), color: *c });
                    }
                }
                PbrDrawable::Model {
                    client,
                    asset,
                    mesh,
                } => {
                    let key = format!("{client}@{}:{asset}", assets.revision(ClientId(*client)));
                    let model = &self.models[&key];
                    let prims = model
                        .meshes
                        .get(*mesh as usize)
                        .with_context(|| format!("{asset}: mesh {mesh} missing"))?;
                    for (pi, p) in prims.iter().enumerate() {
                        grow(p.bounds, &mut lo, &mut hi);
                        draws.push(DrawRef {
                            owner: (inst.key >> 32) as u32,
                            raster: RasterPolicy::default(),
                            casting: inst.shadow_casting,
                            key: draw_key(inst.key, pi as u64),
                            override_key: override_key.clone(),
                            object: obj,
                            kind: 0,
                            model: Some(key.clone()),
                            mesh: *mesh,
                            prim: pi,
                            flat: 0,
                            skinned: false,
                            ranges: Vec::new(),
                            gpu: None,
                            morph: false,
                        });
                    }
                }
                PbrDrawable::Terrain { client, spec } => {
                    let key = Self::terrain_key(*client, spec);
                    let p = &self.models[&key].meshes[0][0];
                    grow(p.bounds, &mut lo, &mut hi);
                    draws.push(DrawRef {
                        owner: (inst.key >> 32) as u32,
                        raster: RasterPolicy::default(),
                        casting: inst.shadow_casting,
                        key: inst.key,
                        override_key: override_key.clone(),
                        object: obj,
                        kind: 0,
                        model: Some(key),
                        mesh: 0,
                        prim: 0,
                        flat: 0,
                        skinned: false,
                        ranges: Vec::new(),
                        gpu: None,
                        morph: false,
                    });
                }
                PbrDrawable::Scene {
                    client,
                    asset,
                    morphs,
                    hidden,
                    uv_offsets,
                    base_blend,
                    liquid_levels,
                    dither,
                    opacity,
                    tone_mapped,
                    ..
                } => {
                    let key = format!("{client}@{}:{asset}", assets.revision(ClientId(*client)));
                    let model = self.models[&key].cpu.clone();
                    let (opacity, tone_mapped) = (*opacity, *tone_mapped);
                    let global = poses
                        .remove(&inst.key)
                        .context("prepared animation pose missing")?;
                    // Optional actual evaluated bones, not bind locations or character proxies.
                    static POSE_PROBE_DIR:std::sync::OnceLock<Option<std::path::PathBuf>>=std::sync::OnceLock::new();
                    if let Some(dir)=POSE_PROBE_DIR.get_or_init(||std::env::var_os("ND_POSE_PROBE_DIR").map(Into::into)){
                        let bones:Vec<_>=model.nodes.iter().zip(&global).filter(|(n,_)|
                            ["pelvis","spine","neck","head","hand","forearm","elbow","knee","calf","foot","ankle",
                             "hip","thigh","clavicle","chest","wrist","upperarm"].iter().any(|part|n.name.to_lowercase().contains(part)))
                            .map(|(n,t)|(&n.name,(m* *t).transform_point3(Vec3::ZERO).to_array())).collect();
                        if !bones.is_empty() && let Ok(b)=serde_json::to_vec(&bones){
                            let _=std::fs::write(std::path::PathBuf::from(dir).join(format!("bones-{}.json",inst.key as u32)),b);
                        }
                    }
                    // Subtrees of hidden nodes are not drawn.
                    let mut skip = vec![false; model.nodes.len()];
                    if !hidden.is_empty() {
                        let mut stack: Vec<usize> = model
                            .nodes
                            .iter()
                            .enumerate()
                            .filter(|(_, n)| hidden.iter().any(|h| *h == n.name))
                            .map(|(i, _)| i)
                            .collect();
                        while let Some(i) = stack.pop() {
                            if !skip[i] {
                                skip[i] = true;
                                stack.extend(&model.nodes[i].children);
                            }
                        }
                    }
                    let lod_distance=if model.mesh_distance_lods.is_empty(){0.}else{
                        m.transform_point3(Vec3::ZERO).distance(Vec3::from_array(scene.camera.eye))
                    };
                    for (ni, node) in model.nodes.iter().enumerate() {
                        let Some(mesh) = node.mesh else { continue };
                        if skip[ni] || !model.mesh_visible_at(mesh,lod_distance) {
                            continue;
                        }
                        let world = m * global[ni];
                        let sub = inst.key.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (ni as u64 + 1);
                        let wm = world.to_cols_array_2d();
                        let prev = *self.prev_models.get(&sub).unwrap_or(&wm);
                        next_prev_models.insert(sub, wm);
                        let mut skin = [0u32; 4];
                        if let Some(si) = node.skin {
                            let pal: Vec<[[f32; 4]; 4]> =
                                crysirror_asset::anim::palette(&model, si, ni, &global)
                                    .iter()
                                    .map(|x| x.to_cols_array_2d())
                                    .collect();
                            // Developer-only: evaluate the actually selected mesh's foot
                            // vertices with its final four-weight GPU palette. A pelvis
                            // or ankle joint alone cannot establish a floating shoe.
                            static FOOT_IDS:std::sync::OnceLock<Vec<u32>>=std::sync::OnceLock::new();
                            let foot_ids=FOOT_IDS.get_or_init(||std::env::var("ND_PROBE_FOOT_ENTITIES").unwrap_or_default()
                                .split(',').filter_map(|s|s.trim().parse().ok()).collect());
                            if foot_ids.contains(&(inst.key as u32)) && inst.shadow_casting.visible()
                                && let Some(dir)=POSE_PROBE_DIR.get().and_then(Option::as_ref) {
                                let skin_joints=&model.skins[si].joints;
                                let side:Vec<_>=skin_joints.iter().map(|&j|{
                                    let n=model.nodes[j].name.to_ascii_lowercase();
                                    if !["ankle","foot","toe"].iter().any(|x|n.contains(x)){return None}
                                    if n.starts_with("l_"){Some(0usize)}else if n.starts_with("r_"){Some(1usize)}else{None}
                                }).collect();
                                let matrices:Vec<_>=pal.iter().map(Mat4::from_cols_array_2d).collect();
                                let mut evidence=Vec::new();
                                for (pi,cp) in model.meshes[mesh].iter().enumerate(){
                                    if model.materials[cp.material].shadow_only {continue}
                                    let Some(attrs)=&cp.skin_attrs else {continue};
                                    let morphed=cp.morphed(|n|morphs.iter().find(|(k,_)|k==n).map_or(0.,|(_,w)|*w));
                                    let verts=morphed.as_deref().unwrap_or(&cp.vertices);
                                    let used:std::collections::BTreeSet<_>=cp.indices.iter().map(|&j| j as usize).collect();
                                    for j in used{
                                        let (Some(&(joints,weights)),Some(v))=(attrs.get(j),verts.get(j)) else {continue};
                                        let mut sw=[0f32;2];
                                        for (&n,&w) in joints.iter().zip(&weights){if let Some(Some(i))=side.get(usize::from(n)){sw[*i]+=w;}}
                                        if sw[0].max(sw[1])<0.5 {continue}
                                        if let Some(sm)=crysirror_asset::anim::skin_matrix(&matrices,joints,weights){
                                            evidence.push((pi,j,usize::from(sw[1]>sw[0]),(world*sm).transform_point3(Vec3::from_array(v.position)).to_array()));
                                        }
                                    }
                                }
                                if !evidence.is_empty() && let Ok(data)=serde_json::to_vec(&evidence){
                                    let _=std::fs::write(dir.join(format!("feet-{}-{ni}.json",inst.key as u32)),data);
                                }
                            }
                            let prev_pal = self
                                .prev_palettes
                                .get(&sub)
                                .cloned()
                                .unwrap_or_else(|| pal.clone());
                            skin = [
                                palettes.len() as u32,
                                (palettes.len() + pal.len()) as u32,
                                1,
                                0,
                            ];
                            palettes.extend_from_slice(&pal);
                            palettes.extend_from_slice(&prev_pal);
                            next_prev_palettes.insert(sub, pal);
                        }
                        skin[3] = probe_slot;
                        let obj = objects.len() as u32;
                        let blend = base_blend.iter().find(|(n, _)| *n == node.name).map_or(0., |(_, w)| *w);
                        let [u, v] = uv_offsets.iter().find(|(n, _)| *n == node.name).map_or([0.; 2], |(_, uv)| *uv);
                        let uv = [u, v, blend, 1. - *dither];
                        objects.push(ObjectUniform {
                            model: wm,
                            normal: world.inverse().transpose().to_cols_array_2d(),
                            prev_model: prev,
                            skin,
                            uv,
                            liquid: liquid_levels.iter().find(|(n, _)| *n == node.name).map_or([0.; 4], |(_, l)| *l),
                            diagnostic:[0;4],
                        });
                        for (pi, p) in self.models[&key].meshes[mesh].iter().enumerate() {
                            // Per-subset authored shadow proxies still cast but must not write
                            // the colour/prepass, probes or reflections. Entity-level Off wins.
                            let casting = if self.models[&key].cpu.materials[p.material].shadow_only {
                                if !inst.shadow_casting.casts() { continue; }
                                crysirror_scene::components::ShadowCasting::Only
                            } else { inst.shadow_casting };
                            let dk = draw_key(sub, pi as u64);
                            let mut morph = false;
                            if let Some(cp) = model.meshes.get(mesh).and_then(|m| m.get(pi)) {
                                if !morphs.is_empty() && !cp.morphs.is_empty() {
                                    let weight = |name: &str| {
                                        morphs
                                            .iter()
                                            .find(|(n, _)| n == name)
                                            .map_or(0., |(_, w)| *w)
                                    };
                                    let mut h = std::collections::hash_map::DefaultHasher::new();
                                    for t in &cp.morphs {
                                        std::hash::Hash::hash(&weight(&t.name).to_bits(), &mut h);
                                    }
                                    let hash = std::hash::Hasher::finish(&h);
                                    if self.morph_buffers.get(&dk).is_some_and(|b| b.0 == hash) {
                                        morph = true;
                                    } else if let Some(v) = cp.morphed(weight) {
                                        morph_uploads.push((dk, hash, v));
                                        morph = true;
                                    }
                                    if morph {
                                        morph_live.insert(dk);
                                    }
                                }
                            }
                            let b = p.bounds;
                            for i in 0..8 {
                                let c = Vec3::new(
                                    if i & 1 == 0 { b.0.x } else { b.1.x },
                                    if i & 2 == 0 { b.0.y } else { b.1.y },
                                    if i & 4 == 0 { b.0.z } else { b.1.z },
                                );
                                let w = world.transform_point3(c);
                                lo = lo.min(w);
                                hi = hi.max(w);
                            }
                            draws.push(DrawRef {
                                owner: (inst.key >> 32) as u32,
                                raster: RasterPolicy::default(),
                                casting,
                                key: dk,
                                override_key: if opacity.is_some() || tone_mapped.is_some() {
                                    Some(Self::fade_key(&key, p.material, opacity, tone_mapped))
                                } else {
                                    override_key.clone()
                                },
                                object: obj,
                                kind: 0,
                                model: Some(key.clone()),
                                mesh: mesh as u32,
                                prim: pi,
                                flat: 0,
                                skinned: skin[2] == 1 && p.skin.is_some(),
                                ranges: Vec::new(),
                                gpu: None,
                                morph,
                            });
                        }
                    }
                }
                PbrDrawable::Triangles {
                    vertices,
                    indices,
                    color,
                } => {
                    if indices.is_empty() {
                        continue;
                    }
                    let p = cpu::flat_primitive(vertices, indices);
                    let lin = |c: u8| crate::geometry::linear(c);
                    let mat = PbrMaterial {
                        base_color_factor: [lin(color[0]), lin(color[1]), lin(color[2]), 1.],
                        roughness_factor: 0.7,
                        ..Default::default()
                    };
                    let g = self.prim(&p);
                    if use_rt {
                        flat_cpu.push(Arc::new(p));
                    }
                    grow(g.bounds, &mut lo, &mut hi);
                    let bind = self.material_bind(
                        &Self::material_uniform(&mat),
                        [
                            &self.defaults[0],
                            &self.defaults[1],
                            &self.defaults[2],
                            &self.defaults[1],
                            &self.defaults[3],
                            &self.defaults[1],
                            &self.defaults[0],
                        ],
                    );
                    flat.push((
                        g,
                        GpuMaterial {
                            shader: None,
                            bind,
                            double_sided: false,
                            outline: false,
                            alpha: AlphaMode::Opaque,
                            raster: RasterPolicy::default(),
                            rt: RtCoverage::default(),
                        },
                    ));
                    draws.push(DrawRef {
                        owner: (inst.key >> 32) as u32,
                        raster: RasterPolicy::default(),
                        casting: inst.shadow_casting,
                        key: inst.key,
                        override_key: override_key.clone(),
                        object: obj,
                        kind: 1,
                        model: None,
                        mesh: 0,
                        prim: 0,
                        flat: flat.len() - 1,
                        skinned: false,
                        ranges: Vec::new(),
                        gpu: None,
                        morph: false,
                    });
                }
            }
        }
        let mut queued_shaders = std::collections::HashSet::new();
        for draw in &mut draws {
            let material = match &draw.override_key {
                Some(k) => &self.overrides[k].material,
                None if draw.kind == 0 => {
                    let model = &self.models[draw.model.as_ref().unwrap()];
                    &model.materials[model.meshes[draw.mesh as usize][draw.prim].material]
                }
                None => &flat[draw.flat].1,
            };
            draw.raster = material.raster;
            if draw.raster.queue.is_some_and(|q| !q.depth_write || material.alpha.transparent()) {
                queued_shaders.insert(material.shader.clone());
            }
        }
        for shader in queued_shaders {
            let pipelines = match shader {
                Some(key) => self.custom_pipelines.get_mut(&key).context("missing queued material shader")?,
                None => &mut self.pipelines,
            };
            pipelines.prepare_raster_queues(&self.gpu.device)?;
        }
        // Native RT draws reference the renderer's own GPU streams (ADR 0055).
        let rt_draws = if use_rt {
            let _span = self
                .profiler
                .span(self.profile_frame, "rt.geometry.prepare");
            fn hash<T: std::hash::Hash>(value: T) -> u64 {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                value.hash(&mut h);
                std::hash::Hasher::finish(&h)
            }
            let mut out = Vec::with_capacity(draws.len());
            for draw in &draws {
                let (prim, material, material_id, source) = if draw.kind == 0 {
                    let key = draw.model.as_ref().context("RT model key")?;
                    let model = &self.models[key];
                    let prim = model
                        .meshes
                        .get(draw.mesh as usize)
                        .and_then(|m| m.get(draw.prim))
                        .context("RT model primitive missing")?;
                    (
                        prim,
                        &model.materials[prim.material],
                        format!("{key}#{}", prim.material),
                        hash((key, draw.mesh, draw.prim)),
                    )
                } else {
                    // Flat primitives are rebuilt every frame; their identity is their content.
                    let cpu_prim = &flat_cpu[draw.flat];
                    let bits: Vec<u32> = cpu_prim
                        .vertices
                        .iter()
                        .flat_map(|v| v.position.map(f32::to_bits))
                        .chain(cpu_prim.indices.iter().copied())
                        .collect();
                    let (prim, material) = &flat[draw.flat];
                    (prim, material, String::from("flat"), hash(("flat", &bits)))
                };
                let (material, material_id) = match &draw.override_key {
                    Some(k) => (&self.overrides[k].material, format!("override:{k}")),
                    None => (material, material_id),
                };
                // Blended coverage is not materialized for the RT path.
                if material.alpha.transparent() {
                    continue;
                }
                ensure!(
                    material.shader.is_none(),
                    "hardware RT cannot evaluate custom fragment-discard shaders"
                );
                let mask = material.alpha == AlphaMode::Mask;
                ensure!(
                    !(mask && material.rt.effect),
                    "hardware RT alpha testing cannot bake position/time-dependent effect coverage"
                );
                // Effect presets bake at the origin and time 0: their hit colour
                // in reflections/GI is approximate; opaque coverage is exact.
                let rt_material = Some(crate::rt_pbr::MaterialSource {
                    material: material_id,
                    bind: material.bind.clone(),
                    mask,
                    cutoff: material.rt.cutoff,
                    uv_transform: material.rt.uv_transform,
                    emissive: material.rt.emissive,
                });
                let object = &objects[draw.object as usize];
                let morph = if draw.morph {
                    self.morph_buffers.get(&draw.key)
                } else {
                    None
                };
                let dynamic = draw.skinned || morph.is_some();
                let revision = if dynamic {
                    let pose: &[[[f32; 4]; 4]] = if draw.skinned {
                        &palettes[object.skin[0] as usize..object.skin[1] as usize]
                    } else {
                        &[]
                    };
                    let bits: Vec<u32> = pose
                        .iter()
                        .flatten()
                        .flatten()
                        .map(|v| v.to_bits())
                        .collect();
                    hash((&bits, morph.map(|m| m.0)))
                } else {
                    0
                };
                out.push(crate::rt_pbr::PbrRtDraw {
                    ray_mask: u8::from(draw.casting.casts()) | (u8::from(draw.casting.visible()) << 1),
                    geometry: if dynamic {
                        hash(("dynamic", draw.key))
                    } else {
                        source
                    },
                    uv_key: source,
                    vertices: morph.map_or_else(|| prim.vertices.clone(), |m| m.1.clone()),
                    vertex_count: u32::try_from(prim.vertex_count)?,
                    indices: prim.indices.clone(),
                    index_count: prim.count,
                    transform: object.model,
                    dynamic,
                    skin: draw
                        .skinned
                        .then(|| {
                            prim.skin.clone().map(|stream| crate::rt_pbr::SkinSource {
                                stream,
                                palette_offset: object.skin[0],
                            })
                        })
                        .flatten(),
                    revision,
                    material: rt_material,
                });
            }
            Some(out)
        } else {
            None
        };
        if let Some(dir)=hdr_probe::draw_table_dir(scene.time) {
            use std::fmt::Write;
            let mut table=String::from("id\tmodel\tmesh\tprimitive\tmaterial\tflat\tobject\n");
            for (i,d) in draws.iter_mut().enumerate() {
                let id=i as u32+1;
                let mut u=objects[d.object as usize];
                u.diagnostic=[id,0,0,0];
                let mat=d.model.as_ref().and_then(|k|self.models.get(k)).and_then(|m|m.meshes.get(d.mesh as usize)).and_then(|m|m.get(d.prim)).map(|p|p.material);
                let _=writeln!(table,"{id}\t{}\t{}\t{}\t{mat:?}\t{}\t{}",d.model.as_deref().unwrap_or("flat"),d.mesh,d.prim,d.flat,d.object);
                d.object=objects.len() as u32;objects.push(u);
            }
            let tsv=if hdr_probe::surface_channel(scene.time)==14.{dir.join(format!("frame-{:010}-draws.tsv",(scene.time*1000.).round()as i64))}else{dir.join("draws.tsv")};
            let _=std::fs::write(tsv,table);
        }
        // Object uniforms with dynamic offsets.
        if objects.len() as u64 > self.object_capacity {
            self.object_capacity = (objects.len() as u64).next_power_of_two();
            self.object_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pbr objects"),
                size: OBJECT_STRIDE * self.object_capacity,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.object_bind = Self::object_bind(
                &self.gpu.device,
                &self.object_bgl,
                &self.object_buf,
                &self.palette_buf,
            );
        }
        if palettes.len() as u64 > self.palette_capacity {
            self.palette_capacity = (palettes.len() as u64).next_power_of_two();
            self.palette_buf = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("joint palettes"),
                size: 64 * self.palette_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.object_bind = Self::object_bind(
                &self.gpu.device,
                &self.object_bgl,
                &self.object_buf,
                &self.palette_buf,
            );
        }
        if !palettes.is_empty() {
            self.gpu
                .queue
                .write_buffer(&self.palette_buf, 0, bytemuck::cast_slice(&palettes));
        }
        let mut obytes = vec![0u8; (objects.len() as u64 * OBJECT_STRIDE) as usize];
        for (i, o) in objects.iter().enumerate() {
            let at = i * OBJECT_STRIDE as usize;
            obytes[at..at + std::mem::size_of::<ObjectUniform>()]
                .copy_from_slice(bytemuck::bytes_of(o));
        }
        if !obytes.is_empty() {
            self.gpu.queue.write_buffer(&self.object_buf, 0, &obytes);
        }

        // Camera, TAA jitter and cascaded sun.
        let cam = &scene.camera;
        let aspect = canvas[0] as f32 / canvas[1] as f32;
        let view = Mat4::look_at_rh(
            Vec3::from_array(cam.eye),
            Vec3::from_array(cam.target),
            Vec3::from_array(cam.up),
        );
        let proj = cam.projection(aspect);
        let mirrored=env.planar_reflection.and_then(|p|{
            let n=Vec3::new(p[0],p[1],p[2]);let nn=n.length_squared();
            if nn<1e-10 || !nn.is_finite(){return None;}
            let reflect=|x:Vec3,w:f32|x-n*(2.*(n.dot(x)+w)/nn);
            let eye=Vec3::from_array(cam.eye);let pos=reflect(eye,p[3]);
            let target=reflect(Vec3::from_array(cam.target),p[3]);let up=reflect(Vec3::from_array(cam.up),0.);
            let side=if n.dot(eye)+p[3]>=0.{1.}else{-1.};
            Some((pos,Mat4::look_at_rh(pos,target,up),p.map(|v|v*side)))
        });
        let view_proj_nojitter = proj * view;
        self.frame_index = self.frame_index.wrapping_add(1);
        let mut jproj = proj;
        if env.temporal_aa {
            let k = self.frame_index % 16 + 1;
            let jx = (halton(k, 2) - 0.5) * 2.0 / canvas[0] as f32;
            let jy = (halton(k, 3) - 0.5) * 2.0 / canvas[1] as f32;
            jproj.z_axis.x += jx;
            jproj.z_axis.y += jy;
        }
        let view_proj = jproj * view;
        // Cluster LOD cut per draw (ADR 0026). The projected error bound is
        // pixel_error · 2·tan(fov/2) / height; the ratio error/distance is
        // evaluated in object space (invariant under uniform scale).
        let mut lod_stats = LodStats::default();
        let mut lod_jobs: Vec<(usize, LodParams)> = Vec::new();
        if let Some(g) = env.geometry_lod.as_ref().filter(|g| g.gpu) {
            // GPU path: per-draw parameters; selection runs in a compute pass.
            let threshold = g.pixel_error * 2. * (cam.fov_y_degrees.to_radians() * 0.5).tan()
                / canvas[1] as f32;
            let eye = Vec3::from_array(cam.eye);
            let vp = view_proj_nojitter;
            let rows = [vp.row(0), vp.row(1), vp.row(2), vp.row(3)];
            let world_planes: Vec<glam::Vec4> = [
                rows[3] + rows[0],
                rows[3] - rows[0],
                rows[3] + rows[1],
                rows[3] - rows[1],
                rows[2],
                rows[3] - rows[2],
            ]
            .iter()
            .map(|p| *p / p.truncate().length())
            .collect();
            let mut first = 0u32;
            for (di, r) in draws.iter_mut().enumerate() {
                let Some(model) = r.model.as_ref().filter(|_| r.kind == 0) else {
                    continue;
                };
                let Some(lod) = &self.models[model].meshes[r.mesh as usize][r.prim].lod else {
                    continue;
                };
                let m = Mat4::from_cols_array_2d(&objects[r.object as usize].model);
                let local_eye = m.inverse().transform_point3(eye);
                let scale = m
                    .x_axis
                    .truncate()
                    .length()
                    .max(m.y_axis.truncate().length())
                    .max(m.z_axis.truncate().length());
                let slot = lod_jobs.len() as u32;
                let mut planes = [[0f32; 4]; 6];
                for (k, p) in world_planes.iter().enumerate() {
                    planes[k] = (m.transpose() * *p).to_array();
                }
                lod_jobs.push((
                    di,
                    LodParams {
                        eye: [local_eye.x, local_eye.y, local_eye.z, threshold],
                        planes,
                        misc: [scale, 1., 0., 0.],
                        slots: [2 * slot, 2 * slot + 1, lod.clusters.len() as u32, 0],
                        firsts: [first, first + lod.leaf_indices, 0, 0],
                    },
                ));
                first += 2 * lod.leaf_indices;
                r.gpu = Some(slot as u64);
                lod_stats.lod_primitives += 1;
                lod_stats.source_triangles += lod.leaf_indices as usize / 3;
            }
            let draws_n = lod_jobs.len() as u64 * 2;
            if self.lod_gpu.out.size() < first as u64 * 4 || self.lod_gpu.args.size() < draws_n * 20
            {
                let (o, a) = LodGpu::buffers(
                    &self.gpu.device,
                    (first as u64).next_power_of_two(),
                    draws_n.next_power_of_two(),
                );
                self.lod_gpu.out = o;
                self.lod_gpu.args = a;
            }
            let mut init = Vec::with_capacity(lod_jobs.len() * 10);
            for (_, p) in &lod_jobs {
                init.extend_from_slice(&[0u32, 1, p.firsts[0], 0, 0, 0, 1, p.firsts[1], 0, 0]);
            }
            if !init.is_empty() {
                self.gpu
                    .queue
                    .write_buffer(&self.lod_gpu.args, 0, bytemuck::cast_slice(&init));
            }
        }
        if let Some(g) = env.geometry_lod.as_ref().filter(|g| !g.gpu) {
            let threshold = g.pixel_error * 2. * (cam.fov_y_degrees.to_radians() * 0.5).tan()
                / canvas[1] as f32;
            let eye = Vec3::from_array(cam.eye);
            for r in &mut draws {
                let Some(model) = r.model.as_ref().filter(|_| r.kind == 0) else {
                    continue;
                };
                let Some(lod) = &self.models[model].meshes[r.mesh as usize][r.prim].lod else {
                    continue;
                };
                let local_eye = Mat4::from_cols_array_2d(&objects[r.object as usize].model)
                    .inverse()
                    .transform_point3(eye);
                lod_stats.lod_primitives += 1;
                for c in &lod.clusters {
                    if c.lod_error == 0. {
                        lod_stats.source_triangles += c.count as usize / 3;
                    }
                    let own =
                        crysirror_asset::cluster::projected(c.lod_error, c.lod_bounds, local_eye);
                    let parent = crysirror_asset::cluster::projected(
                        c.parent_error,
                        c.parent_bounds,
                        local_eye,
                    );
                    if own <= threshold && parent > threshold {
                        lod_stats.clusters_drawn += 1;
                        lod_stats.drawn_triangles += c.count as usize / 3;
                        match r.ranges.last_mut() {
                            Some(last) if last.end == c.start => last.end = c.start + c.count,
                            _ => r.ranges.push(c.start..c.start + c.count),
                        }
                    }
                }
            }
        }
        self.lod_stats = lod_stats;
        // Optional native geometry continuity trace. It observes the existing
        // submitted transforms/draw list and camera; it does not replace a
        // shader, camera, input, culling choice or pose. Repeated capture
        // renders of the same simulation instant retain their own frame number.
        static PROP_TRACE:std::sync::OnceLock<Option<(std::path::PathBuf,Vec<u32>)>>=std::sync::OnceLock::new();
        if let Some((dir,ids))=PROP_TRACE.get_or_init(||{
            let dir=std::path::PathBuf::from(std::env::var_os("CRYSIRROR_PROP_TRACE_DIR")?);
            let ids=std::env::var("CRYSIRROR_PROP_TRACE_IDS").ok()?.split(',').map(|s|s.trim().parse().ok()).collect::<Option<Vec<u32>>>()?;
            (dir.is_dir()&&!ids.is_empty()).then_some((dir,ids))
        }) {
            let refs: HashMap<_,_>=draws.iter().map(|d|(d.key,d)).collect();
            let mut entities=Vec::new();
            for inst in scene.instances.iter().filter(|i|ids.contains(&(i.key as u32))) {
                let PbrDrawable::Scene{client,asset,..}=&inst.drawable else{continue};
                let key=format!("{client}@{}:{asset}",assets.revision(ClientId(*client)));
                let Some(model)=self.models.get(&key)else{continue};
                let mut nodes=Vec::new();
                for (ni,node) in model.cpu.nodes.iter().enumerate(){
                    let Some(mesh)=node.mesh else{continue};
                    let sub=inst.key.wrapping_mul(0x9E37_79B9_7F4A_7C15)^(ni as u64+1);
                    let mut selected=Vec::new();let mut model_matrix=None;
                    for (pi,p) in model.meshes[mesh].iter().enumerate(){
                        let Some(d)=refs.get(&draw_key(sub,pi as u64))else{continue};
                        let o=&objects[d.object as usize];model_matrix=Some(o.model);
                        let c=Mat4::from_cols_array_2d(&o.model).transform_point3((p.bounds.0+p.bounds.1)*0.5);
                        let ndc=view_proj_nojitter.project_point3(c);
                        let mut landmarks=Vec::new();
                        if let Some(cp)=model.cpu.meshes.get(mesh).and_then(|v|v.get(pi)) && !cp.vertices.is_empty() {
                            for k in [0,cp.vertices.len()/3,2*cp.vertices.len()/3,cp.vertices.len()-1] {
                                let v=Vec3::from_array(cp.vertices[k].position);let mut deformed=v;
                                if d.skinned && let Some((j,w))=cp.skin_attrs.as_ref().and_then(|s|s.get(k)) {
                                    let skinned=j.iter().zip(w).filter(|(_,weight)|**weight!=0.).filter_map(|(joint,weight)|
                                        palettes.get(o.skin[0]as usize+*joint as usize).map(|p|Mat4::from_cols_array_2d(p).transform_point3(v)* *weight));
                                    deformed=skinned.fold(Vec3::ZERO,|acc,p|acc+p);
                                }
                                let actual=Mat4::from_cols_array_2d(&o.model).transform_point3(deformed);
                                landmarks.push([actual.to_array(),view_proj_nojitter.project_point3(actual).to_array()]);
                            }
                        }
                        selected.push(serde_json::json!([pi,p.material,d.skinned,c.to_array(),ndc.to_array(),d.ranges.len(),d.gpu.is_some(),landmarks]));
                    }
                    let joint_palette=node.skin.and_then(|si| {
                        let n=model.cpu.skins.get(si)?.joints.len();
                        let d=refs.get(&draw_key(sub,0))?; let begin=objects[d.object as usize].skin[0]as usize;
                        palettes.get(begin..begin.checked_add(n)?)
                    });
                    nodes.push(serde_json::json!({"node":ni,"mesh":mesh,"name":node.name,"skin":node.skin,"joint_palette":joint_palette,"native_lod":model.cpu.mesh_distance_lods.get(&mesh),"matrix":model_matrix,"selected":selected}));
                }
                entities.push(serde_json::json!({"id":inst.key as u32,"asset":asset,"matrix":inst.matrix,"nodes":nodes}));
            }
            let state=serde_json::json!({"seconds":scene.time,"render_index":self.frame_index,"view_projection":view_proj_nojitter.to_cols_array(),"eye":cam.eye,"target":cam.target,"fov":cam.fov_y_degrees,"near":cam.near,"far":cam.far,"entities":entities});
            if let Ok(bytes)=serde_json::to_vec(&state){let _=std::fs::write(dir.join(format!("{:010}-{:06}.json",(scene.time*1000.).round()as u64,self.frame_index)),bytes);}
        }
        let prev_view_proj = self.prev_view_proj.unwrap_or(view_proj_nojitter);
        if lo.x > hi.x {
            (lo, hi) = (Vec3::splat(-1.), Vec3::splat(1.));
        }
        let scene_radius = ((hi - lo).length() * 0.5).max(0.01);
        let scene_center = (lo + hi) * 0.5;
        let sun = env.sun.clone().unwrap_or(crysirror_scene::view::Sun {
            intensity: 0.,
            shadows: false,
            ..Default::default()
        });
        let l = Vec3::from_array(sun.direction).normalize();
        let up = if l.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        // Practical split scheme (lambda 0.75) over [near, shadow distance].
        let far = env.shadow_distance.min(cam.far);
        let near = cam.near;
        let mut splits = [0f32; CASCADES];
        for (i, s) in splits.iter_mut().enumerate() {
            let p = (i + 1) as f32 / CASCADES as f32;
            let log = near * (far / near).powf(p);
            let lin = near + (far - near) * p;
            *s = 0.75 * log + 0.25 * lin;
        }
        let inv_vp = view_proj_nojitter.inverse();
        let mut cascades = [[[0f32; 4]; 4]; CASCADES];
        let mut prev_split = near;
        let ndc_z = |d: f32| {
            let c = proj * glam::Vec4::new(0., 0., -d, 1.);
            c.z / c.w
        };
        for (i, split) in splits.iter().enumerate() {
            let (z0, z1) = (ndc_z(prev_split), ndc_z(*split));
            let mut corners = Vec::with_capacity(8);
            for z in [z0, z1] {
                for (x, y) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                    let w = inv_vp * glam::Vec4::new(x, y, z, 1.);
                    corners.push(w.truncate() / w.w);
                }
            }
            let center = corners.iter().fold(Vec3::ZERO, |a, c| a + *c) / 8.;
            let radius = corners
                .iter()
                .map(|c| (*c - center).length())
                .fold(0f32, f32::max)
                .max(0.01);
            // Stable cascades: snap the center to shadow texels.
            let light_view = Mat4::look_at_rh(Vec3::ZERO, l, up);
            let texel = 2. * radius / self.quality.shadow_map_size as f32;
            let mut lc = light_view.transform_point3(center);
            lc.x = (lc.x / texel).floor() * texel;
            lc.y = (lc.y / texel).floor() * texel;
            let center = light_view.inverse().transform_point3(lc);
            // Extend the near plane to the whole scene so off-screen casters count.
            let back = (center - scene_center).length() + scene_radius + radius;
            let lv = Mat4::look_at_rh(center - l * back, center, up);
            let lp = Mat4::orthographic_rh(-radius, radius, -radius, radius, 0.01, back + radius);
            cascades[i] = (lp * lv).to_cols_array_2d();
            self.gpu.queue.write_buffer(
                &self.cascade_bufs[i],
                0,
                bytemuck::bytes_of(&ShadowUniform {
                    view_proj: cascades[i],
                    camera_time: [
                        scene.camera.eye[0],
                        scene.camera.eye[1],
                        scene.camera.eye[2],
                        scene.time,
                    ],
                }),
            );
            prev_split = *split;
        }
        let e = self.env.as_ref().unwrap();
        // Keep ordinary MSAA for world geometry. Reduced particles and the post-
        // resolve foreground use independent single-sample raster pipelines.
        let reduced_edge=env.reduced_particle_edge.filter(|x|x.is_finite() && *x>=0. && !self.photo_alpha && hdr_probe::surface_channel(scene.time)==0. && !hdr_probe::geometry_only(scene.time));
        let native_scene_fog=env.native_scene_fog && env.post_fog_layers.is_some()
            && reduced_edge.is_none() && !self.photo_alpha
            && hdr_probe::surface_channel(scene.time)==0. && !hdr_probe::geometry_only(scene.time);
        let mut fu = FrameUniform {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: inv_vp.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            view_proj_nojitter: view_proj_nojitter.to_cols_array_2d(),
            prev_view_proj: prev_view_proj.to_cols_array_2d(),
            cascades,
            splits,
            camera_pos: [cam.eye[0], cam.eye[1], cam.eye[2], 1.],
            sun_dir: [l.x, l.y, l.z, sun.intensity],
            sun_color: [
                sun.color[0],
                sun.color[1],
                sun.color[2],
                // Cast-shadow strength; 0 disables sampling.
                if sun.shadows { sun.shadow_strength.clamp(0., 1.) } else { 0. },
            ],
            env: [
                env.intensity,
                env.rotation_degrees.to_radians(),
                (PREFILTER_MIPS - 1) as f32,
                1. / self.quality.shadow_map_size as f32,
            ],
            screen: [
                canvas[0] as f32,
                canvas[1] as f32,
                1. / canvas[0] as f32,
                1. / canvas[1] as f32,
            ],
            misc: [
                env.ambient_occlusion,
                self.frame_index as f32,
                scene.time,
                0.,
            ],
            sh: if let Some(sh) = env.diffuse_sh {
                sh.map(|[r,g,b]| [r,g,b,0.])
            } else { match env.ambient {
                // Irradiance of uniform radiance L is πL.
                Some(a) => {
                    let mut sh = [[0.; 4]; 9];
                    let pi = std::f32::consts::PI;
                    sh[0] = [a[0] * pi, a[1] * pi, a[2] * pi, 0.];
                    sh
                }
                None => e.sh,
            } },
            clusters: [cam.near, cam.far, 0., 1. / (cam.far / cam.near).ln()],
            fog_color: env
                .fog
                .as_ref()
                .map_or([0.; 4], |f| [f.color[0], f.color[1], f.color[2], f.density]),
            fog_params: env.fog.as_ref().map_or([0.; 4], |f| {
                [
                    f.height_falloff,
                    f.base_height,
                    f.start_distance,
                    f.max_opacity,
                ]
            }),
            fog_sun: env
                .fog
                .as_ref()
                .map_or([0.; 4], |f| [f.sun_scattering, f.sun_exponent, fog_model(f), f.end_distance]),
            ssr: env.reflections.as_ref().map_or([0.; 4], |r| {
                [
                    r.intensity,
                    r.max_roughness,
                    if use_rt && r.ray_traced { 1. } else { 0. },
                    0.,
                ]
            }),
            probes: [[0.; 4]; 24],
            vsm_view: [[0.; 4]; 4],
            vsm: [0.; 4],
            vsm2: [0.; 4],
            gi_center: [0.; 4],
            gi_extent: [0.; 4],
            gi_counts: [0.; 4],
            rt_shadow: [if use_rt { 1. } else { 0. }, 0., 0., 0.],
            toon_dir: match &env.toon_light {
                Some(t) => {
                    let mut d = Vec3::from_array(t.direction).normalize();
                    if env.toon_light_camera {
                        d = view.inverse().transform_vector3(d).normalize();
                    }
                    [d.x, d.y, d.z, t.intensity]
                }
                None => [l.x, l.y, l.z, sun.intensity],
            },
            toon_color: {
                let c = env.toon_light.as_ref().map_or(sun.color, |t| t.color);
                [c[0], c[1], c[2], 0.]
            },
            // y/z: the tone mapping and exposure materials exempt from it undo.
            planar_vp:mirrored.map_or(Mat4::IDENTITY, |(_,m,_)|proj*m).to_cols_array_2d(),
            planar_clip:[0.;4],planar_mode:[if mirrored.is_some(){1.}else{0.},0.,hdr_probe::surface_channel(scene.time),f32::from(env.screen_surface_lighting)],
            material_directional_radiance: env.material_directional_radiance.map_or([0.;4],|[r,g,b]|[r,g,b,1.]),
            snow_rim:env.snow_sheen.map_or([0.;4],|s|[s.rim[0],s.rim[1],s.rim[2],0.]),
            snow_scatter:env.snow_sheen.map_or([0.;4],|s|[s.scatter[0],s.scatter[1],s.scatter[2],0.]),
            raster_inverse:view_proj.inverse().to_cols_array_2d(),
            reduced_fog:[f32::from(reduced_edge.is_some()),f32::from(native_scene_fog || reduced_edge.is_some() && env.post_fog_layers.is_some()),0.,0.],
            post_fog_bank:env.post_fog_layers.map_or([[0.;4];6],|p|[
                p.range,p.density,[p.color[0],p.color[1],p.color[2],0.],
                [p.floor_height[0],p.floor_height[1],0.,0.],p.remote_range,
                [p.remote_color[0],p.remote_color[1],p.remote_color[2],p.remote_density]]),
            snow_angles:env.snow_sheen.map_or([0.;4],|s|{
                let [a,b,c,d]=s.cosines;
                let inv=|v:f32|if v.abs()>1e-6 {v.recip()}else{0.};
                [inv(b-a),-a*inv(b-a),inv(d-c),-c*inv(d-c)]
            }),
            fog_noise:pattern.map_or([0.;4],|n|[n.strength,fog_size[0] as f32,fog_size[1] as f32,2.+u32::from(env.planar_reflection.is_some()) as f32]),
            baked_lighting: [env.baked_vertex_scale, match env.tonemap {
                Tonemap::PbrNeutral => 0.,
                Tonemap::Aces => 1.,
                Tonemap::None => 2.,
                Tonemap::Filmic => 3.,
                Tonemap::Reinhard => 4.,
                Tonemap::Cineon => 5.,
                Tonemap::AcesFitted => 6.,
            }, 2f32.powf(env.exposure), 0.],
        };
        // Irradiance volume (ADR 0028): the first volume; a few probes refresh
        // per frame, nearest to the camera first. After three complete sweeps
        // with no light, static object, material override, sun or environment
        // change, the rate drops to `idle_probes_per_frame`.
        let mut gi_jobs: Vec<(u32, Vec3)> = Vec::new();
        let mut gi_max_distance = 0f32;
        // Ray-traced probe updates replace raster face captures (ADR 0059).
        let mut rt_gi_jobs: Vec<u32> = Vec::new();
        self.gi.stats.refreshed = 0;
        let e_key_for_gi = e.key.clone();
        if let Some(v) = scene.volumes.iter().min_by_key(|v| v.key) {
            let key = format!("{}:{:?}:{:?}", v.key, v.center, v.spec);
            let counts = v.spec.counts;
            let total = counts.iter().product::<u32>();
            let (c, e) = (Vec3::from_array(v.center), Vec3::from_array(v.spec.extent));
            let cells = (glam::UVec3::from_array(counts) - 1).as_vec3();
            let probe_pos = |i: u32| {
                let idx = glam::UVec3::new(
                    i % counts[0],
                    (i / counts[0]) % counts[1],
                    i / (counts[0] * counts[1]),
                );
                c - e + idx.as_vec3() / cells * 2. * e
            };
            if self.gi.key.as_ref() != Some(&key) {
                self.gpu.queue.write_buffer(
                    &self.local_shadows.matrices,
                    GI_OFFSET,
                    &vec![0u8; (GI_PROBE_BYTES * total as u64) as usize],
                );
                self.gi.key = Some(key);
                self.gi.order.clear();
                self.gi.cursor = 0;
                self.gi.stats.sweeps = 0;
                self.gi.scene_hash = 0;
            }
            let hash = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                format!("{:?}", scene.lights).hash(&mut h);
                for d in draws.iter().filter(|d| !d.skinned) {
                    d.key.hash(&mut h);
                    d.model.hash(&mut h);
                    d.override_key.hash(&mut h);
                    bytemuck::bytes_of(&objects[d.object as usize].model).hash(&mut h);
                    objects[d.object as usize].uv[3].to_bits().hash(&mut h);
                }
                bytemuck::bytes_of(&[fu.sun_dir, fu.sun_color]).hash(&mut h);
                (&e_key_for_gi, env.intensity.to_bits(), env.show_sky).hash(&mut h);
                h.finish()
            };
            if hash != self.gi.scene_hash {
                self.gi.scene_hash = hash;
                self.gi.stats.sweeps = 0;
                // The sweep in progress started before the change.
                self.gi.order.truncate(self.gi.cursor);
            }
            // Ray-traced updates blend with hysteresis: more sweeps to converge.
            let sweeps_to_converge = if use_rt && v.spec.ray_traced { 12 } else { 3 };
            let converged = self.gi.stats.sweeps >= sweeps_to_converge;
            let budget = if converged {
                v.spec.idle_probes_per_frame
            } else {
                v.spec.probes_per_frame
            }
            .min(total);
            let eye = Vec3::from_array(cam.eye);
            for _ in 0..budget {
                if self.gi.cursor >= self.gi.order.len() {
                    let complete = self.gi.order.len() == total as usize;
                    if complete {
                        self.gi.stats.sweeps += 1;
                    }
                    let mut order: Vec<u32> = (0..total).collect();
                    order.sort_by(|a, b| {
                        (probe_pos(*a) - eye)
                            .length_squared()
                            .total_cmp(&(probe_pos(*b) - eye).length_squared())
                    });
                    self.gi.order = order;
                    self.gi.cursor = 0;
                }
                let i = self.gi.order[self.gi.cursor];
                self.gi.cursor += 1;
                gi_jobs.push((i, probe_pos(i)));
            }
            if self.gi.cursor == self.gi.order.len() && self.gi.order.len() == total as usize {
                self.gi.stats.sweeps += 1;
                self.gi.order.clear();
                self.gi.cursor = 0;
            }
            if use_rt && v.spec.ray_traced {
                rt_gi_jobs = gi_jobs.drain(..).map(|(i, _)| i).collect();
            }
            self.gi.stats.probes = total;
            self.gi.stats.refreshed = (gi_jobs.len() + rt_gi_jobs.len()) as u32;
            self.gi.stats.total_refreshed += (gi_jobs.len() + rt_gi_jobs.len()) as u64;
            self.gi.stats.converged = self.gi.stats.sweeps >= sweeps_to_converge;
            gi_max_distance = 2. * (2. * e / cells).length();
            fu.gi_center = [c.x, c.y, c.z, v.spec.intensity];
            fu.gi_extent = [e.x, e.y, e.z, 1.];
            fu.gi_counts = [
                counts[0] as f32,
                counts[1] as f32,
                counts[2] as f32,
                if v.spec.visibility { 1. } else { 0. },
            ];
        } else {
            self.gi.key = None;
            self.gi.stats = GiStats {
                total_refreshed: self.gi.stats.total_refreshed,
                ..Default::default()
            };
        }
        // Virtual shadow maps (ADR 0027): marks of the previous frame decide
        // which pages are resident; only new or invalidated pages render.
        let vsm_cfg = env.virtual_shadows.clone().filter(|_| sun.shadows);
        let mut vsm_render: Vec<(crate::vsm::PageKey, u32)> = Vec::new();
        let mut vsm_setup: Option<(Mat4, [f32; 2], f32, Vec<[i32; 2]>)> = None;
        let mut vsm_marked: Option<Vec<[i32; 2]>> = None;
        if let Some(cfg) = &vsm_cfg {
            if let Some((rx, centers)) = self.vsm.pending.take() {
                self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
                rx.recv().context("VSM readback callback missing")??;
                let slice = self.vsm.staging.slice(..);
                let marks: Vec<u32> = bytemuck::cast_slice(&slice.get_mapped_range()?).to_vec();
                self.vsm.staging.unmap();
                self.vsm.requested = crate::vsm::decode_requests(&marks, &centers);
            }
            let light_view = Mat4::look_at_rh(Vec3::ZERO, l, up);
            let along = l.dot(scene_center);
            let need = [
                along - scene_radius * 1.05 - 1.,
                along + scene_radius * 1.05 + 1.,
            ];
            let depth = match self.vsm.depth {
                Some(d) if d[0] <= need[0] && d[1] >= need[1] => d,
                // Grow with margin so slowly moving casters rarely re-key the cache.
                Some(d) => {
                    let pad = (need[1] - need[0]) * 0.25;
                    [d[0].min(need[0] - pad), d[1].max(need[1] + pad)]
                }
                None => need,
            };
            self.vsm.depth = Some(depth);
            let footprint = 2. * (cam.fov_y_degrees.to_radians() * 0.5).tan() / canvas[1] as f32;
            let centers = crate::vsm::centers(
                &light_view,
                Vec3::from_array(cam.eye),
                cfg.texel_size,
                cfg.levels,
            );
            // Static/dynamic split: casters that appeared, vanished, moved or
            // are skinned (pose changes) dirty the pages under their old and
            // new light-space footprints; everything else stays cached.
            let mut now: HashMap<u64, ShadowCasterState> = HashMap::new();
            let mut dirty: Vec<(f32, f32, f32)> = Vec::new();
            let mut mark = |c: Vec3, r: f32| {
                let lc = light_view.transform_point3(c);
                dirty.push((lc.x, lc.y, r));
            };
            for d in draws.iter().filter(|d| d.casting.casts()) {
                let m = Mat4::from_cols_array_2d(&objects[d.object as usize].model);
                let b = if d.kind == 0 {
                    self.models[d.model.as_ref().unwrap()].meshes[d.mesh as usize][d.prim].bounds
                } else {
                    flat[d.flat].0.bounds
                };
                let scale = m
                    .x_axis
                    .truncate()
                    .length()
                    .max(m.y_axis.truncate().length())
                    .max(m.z_axis.truncate().length());
                use std::hash::{Hash, Hasher};
                let mut material = std::collections::hash_map::DefaultHasher::new();
                (&d.model, d.mesh, d.prim, &d.override_key).hash(&mut material);
                if let Some(override_material) = d.override_key.as_ref().and_then(|k| self.overrides.get(k)) {
                    override_material.live.hash(&mut material);
                }
                let sphere = ShadowCasterState {
                    center: m.transform_point3((b.0 + b.1) * 0.5),
                    radius: (b.1 - b.0).length() * 0.5 * scale,
                    dither_step: ((1. - objects[d.object as usize].uv[3]) * 1.00001 * 16.) as u8,
                    distance_factor: if d.raster.distance_coverage {
                        let distance = Vec3::from_array(cam.eye).distance(m.w_axis.truncate());
                        (1. - distance / 11.).max(0.)
                    } else { 0. },
                    material: material.finish(),
                };
                match self.vsm.bounds.get(&d.key) {
                    Some(old) if *old == sphere && !d.skinned => {}
                    Some(old) => {
                        mark(old.center, old.radius);
                        mark(sphere.center, sphere.radius);
                    }
                    None => mark(sphere.center, sphere.radius),
                }
                now.insert(d.key, sphere);
            }
            for (k, old) in &self.vsm.bounds {
                if !now.contains_key(k) {
                    mark(old.center, old.radius);
                }
            }
            self.vsm.bounds = now;
            let key = crate::vsm::CacheKey {
                light_view: light_view.to_cols_array(),
                depth,
                texel: cfg.texel_size,
                levels: cfg.levels,
            };
            if self.vsm.cache.key.as_ref() == Some(&key) {
                self.vsm.cache.invalidate(cfg.texel_size, &dirty);
            }
            let requested: Vec<_> = self
                .vsm
                .requested
                .iter()
                .copied()
                .filter(|k| k.0 < cfg.levels)
                .collect();
            vsm_render = self.vsm.cache.update(key, &requested);
            let table = self.vsm.cache.table(&centers);
            self.gpu.queue.write_buffer(
                &self.local_shadows.matrices,
                64 * crate::lights::MAX_SHADOW_TILES as u64,
                bytemuck::cast_slice(&table),
            );
            fu.vsm_view = light_view.to_cols_array_2d();
            fu.vsm = [cfg.texel_size, cfg.levels as f32, depth[0], depth[1]];
            fu.vsm2 = [1., footprint, 0., 0.];
            vsm_setup = Some((light_view, depth, footprint, centers));
        } else {
            self.vsm.pending = None;
            self.vsm.requested.clear();
            self.vsm.bounds.clear();
            self.vsm.depth = None;
        }
        // Reflection probe slots: nearest probes first, slots kept per key.
        let env_key = format!("{}:assets:{resource_stamp}", e.key);
        let mut wanted: Vec<&crysirror_scene::view::PbrProbe> = scene.probes.iter().collect();
        let eye = Vec3::from_array(cam.eye);
        wanted.sort_by(|a, b| {
            (Vec3::from_array(a.position) - eye)
                .length()
                .total_cmp(&(Vec3::from_array(b.position) - eye).length())
        });
        wanted.truncate(crate::probes::MAX_PROBES);
        let mut assign: Vec<Option<&crysirror_scene::view::PbrProbe>> =
            vec![None; crate::probes::MAX_PROBES];
        for p in &wanted {
            if let Some(s) = self
                .probes
                .slots
                .iter()
                .position(|c| c.as_ref().is_some_and(|c| c.key == p.key))
            {
                assign[s] = Some(*p);
            }
        }
        for p in &wanted {
            if !assign.iter().flatten().any(|q| q.key == p.key) {
                let s = assign
                    .iter()
                    .position(Option::is_none)
                    .expect("fewer probes than slots");
                assign[s] = Some(*p);
            }
        }
        let mut captures = Vec::new();
        for (s, a) in assign.iter().enumerate() {
            let Some(p) = a else {
                self.probes.slots[s] = None;
                continue;
            };
            let environment = match &p.source {
                Some((c, a)) => format!("source:{c}:{a}"),
                None => env_key.clone(),
            };
            let want = crate::probes::Captured {
                key: p.key,
                revision: p.revision,
                position: p.position,
                environment,
            };
            if self.probes.slots[s].as_ref() != Some(&want) {
                // Authored probes upload their equirect source instead of capturing.
                let authored = match &p.source {
                    Some((c, a)) => {
                        let img = cpu::load_hdr(&assets.read_for(ClientId(*c), a)?)
                            .with_context(|| format!("reflection probe source {a}"))?;
                        ensure!(
                            img.width <= self.gpu.device.limits().max_texture_dimension_2d,
                            "probe source exceeds device texture size"
                        );
                        let levels = equirect_levels(&img);
                        Some((
                            upload_levels(&self.gpu, "probe source", &levels),
                            img.width,
                            levels.len() as u32,
                        ))
                    }
                    None => None,
                };
                captures.push((s, want, authored));
            }
        }
        let mut fu = fu;
        for (s, a) in assign.iter().enumerate() {
            if let Some(p) = a {
                fu.probes[3 * s] = [p.position[0], p.position[1], p.position[2], p.intensity];
                fu.probes[3 * s + 1] = [p.extent[0], p.extent[1], p.extent[2], p.blend_distance];
                fu.probes[3 * s + 2] = [if p.parallax { 1. } else { 0. }, 0., 0., 0.];
            }
        }
        self.probes.stats = crate::probes::ProbeStats {
            submitted: scene.probes.len(),
            active: wanted.len(),
            captured_this_frame: captures.len(),
        };
        let alloc = crate::lights::allocate_shadows(&scene.lights, Vec3::from_array(cam.eye));
        {
            let ls = &mut self.local_shadows;
            // An inactive light has a negative local slot; inactive VSM
            // zeros the shader gate. Programmable custom materials may
            // reference the frame atlas directly, so keep their old policy.
            ls.require_atlas(
                &self.gpu.device,
                !alloc.tiles.is_empty() || vsm_cfg.is_some() || !self.custom_pipelines.is_empty(),
            );
            let mats: Vec<[[f32; 4]; 4]> = alloc
                .tiles
                .iter()
                .map(|t| t.view_proj.to_cols_array_2d())
                .collect();
            if !mats.is_empty() {
                self.gpu
                    .queue
                    .write_buffer(&ls.matrices, 0, bytemuck::cast_slice(&mats));
            }
            for (t, buf) in alloc.tiles.iter().zip(&ls.tile_bufs) {
                self.gpu.queue.write_buffer(
                    buf,
                    0,
                    bytemuck::bytes_of(&ShadowUniform {
                        view_proj: t.view_proj.to_cols_array_2d(),
                        camera_time: [cam.eye[0], cam.eye[1], cam.eye[2], scene.time],
                    }),
                );
            }
            ls.tiles = alloc.tiles.clone();
            ls.requested = alloc.requested;
            ls.granted = alloc.granted;
        }
        let mut clusters = crate::lights::build(
            &scene.lights,
            &crate::lights::ClusterView {
                view,
                fov_y_radians: cam.fov_y_degrees.to_radians(),
                orthographic: cam.orthographic,
                aspect,
                near: cam.near,
                far: cam.far,
            },
            |i| alloc.slots[i],
        );
        // Hardware RT traces the nearest two shadowed point/spot lights into
        // visibility channels B/A (ADR 0057); others keep atlas shadows. The
        // atlas tiles stay allocated for probe and transparent views.
        let rt_local: Vec<usize> = if use_rt {
            let eye = Vec3::from_array(cam.eye);
            let mut order: Vec<usize> = (0..scene.lights.len())
                .filter(|i| {
                    let l = &scene.lights[*i];
                    l.shadows
                        && matches!(
                            l.shape,
                            crysirror_scene::components::LightShape::Point
                                | crysirror_scene::components::LightShape::Spot { .. }
                        )
                })
                .collect();
            let dist = |i: usize| {
                ((Vec3::from_array(scene.lights[i].position) - eye).length()
                    - scene.lights[i].range)
                    .max(0.)
            };
            order.sort_by(|a, b| dist(*a).total_cmp(&dist(*b)));
            order.truncate(2);
            order
        } else {
            Vec::new()
        };
        for (gi, li) in clusters.order.iter().enumerate() {
            if let Some(channel) = rt_local.iter().position(|x| x == li) {
                clusters.lights[gi].cone[3] = channel as f32 + 1.;
            }
        }
        let mut fu = fu;
        fu.rt_shadow[1] = if rt_local.is_empty() { 0. } else { 1. };
        if let Some(g) = &env.ray_traced_gi {
            ensure!(
                use_rt,
                "per-pixel ray-traced GI requires the hardware ray-tracing rendering path"
            );
            fu.ssr[3] = g.intensity;
        }
        fu.clusters[2] = clusters.lights.len() as f32;
        self.light_bufs
            .upload_with_normals(&self.gpu.device, &self.gpu.queue, &clusters, &self.projected_normal_words,self.projected_normal_revision, &diffuse_probe_words);
        self.gpu
            .queue
            .write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fu));
        let ssao_u = SsaoUniform {
            proj: jproj.to_cols_array_2d(),
            inv_proj: jproj.inverse().to_cols_array_2d(),
            params: [
                0.5,
                0.025,
                env.ambient_occlusion.max(0.),
                (self.frame_index % 64) as f32,
            ],
            screen: fu.screen,
        };
        let nd_exposure = 2f32.powf(env.exposure);
        let nd_glow = crate::nd_title_glow::eligible(env.nd_title_glow, canvas, self.photo_alpha)
            .filter(|_| env.auto_exposure.is_none() && env.glow.is_none()
                && nd_exposure.is_finite() && nd_exposure > 0.);
        let nd_title_sdr = crate::nd_title_transfer::eligible(
            &env, &scene.camera, canvas, self.output_format, self.photo_alpha,
        );
        let grading = env.grading.clone().unwrap_or_default();
        let gain = env.glow.map_or([0.; 3], |g| g.gain);
        let v = env.vignette;
        let center = v.map_or([0.5; 2], |v| v.center);
        let edge = v.map_or([1.; 3], |v| v.color);
        let curve = env.filmic_curve.unwrap_or_default().uniforms();
        let tonemap = match env.tonemap {
            Tonemap::PbrNeutral => 0.,
            Tonemap::Aces => 1.,
            Tonemap::None => 2.,
            Tonemap::Filmic => 3.,
            Tonemap::Reinhard => 4.,
            Tonemap::Cineon => 5.,
            Tonemap::AcesFitted => 6.,
        };
        self.gpu.queue.write_buffer(
            &self.post_buf,
            0,
            bytemuck::cast_slice(&[
                2f32.powf(env.exposure),
                tonemap,
                if nd_glow.is_some() { 0. } else { env.bloom },
                if self.photo_alpha { 1. } else { 0. },
                if env.auto_exposure.is_some() { 1. } else { 0. },
                env.auto_exposure.as_ref().map_or(0., |a| a.compensation),
                if env.output_transfer == crysirror_scene::view::OutputTransfer::None { 1. } else { 0. },
                0.,
                grading.color_filter[0],
                grading.color_filter[1],
                grading.color_filter[2],
                0.,
                grading.contrast,
                grading.saturation,
                grading.pre_filter_desaturation,
                0.,
                curve[0][0],
                curve[0][1],
                curve[0][2],
                curve[0][3],
                curve[1][0],
                curve[1][1],
                curve[1][2],
                curve[1][3],
                grading.color_offset[0],
                grading.color_offset[1],
                grading.color_offset[2],
                0.,
                gain[0], gain[1], gain[2], if env.glow.is_some() { 1. } else { 0. },
                center[0], center[1], v.map_or(0., |v| v.scale), v.map_or(1., |v| v.exponent),
                edge[0], edge[1], edge[2], v.map_or(1., |v| v.power),
                if v.is_some_and(|v| v.circular) { 1. } else { 0. },
                env.color_lut.as_ref().map_or(0., |lut| lut.contribution),
                if nd_title_sdr { 1. } else { 0. }, 0.,
            ]),
        );

        let d = &self.gpu.device;
        let late_writer = draws.iter().any(|r| r.raster.queue.is_some_and(|q| q.order > 2500 && q.depth_write));
        if native_scene_fog && self.native_scene_fog_pipe.is_none() {
            let layout=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label:Some("native scene fog resolve"),bind_group_layouts:&[Some(&self.frame_bgl)],immediate_size:0,
            });
            self.native_scene_fog_pipe=Some(d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label:Some("premultiplied scene atmosphere"),layout:Some(&layout),cache:None,
                vertex:wgpu::VertexState{module:&self.pipelines.forward_module,entry_point:Some("vs_screen_light"),buffers:&[],compilation_options:Default::default()},
                fragment:Some(wgpu::FragmentState{module:&self.pipelines.forward_module,entry_point:Some("fs_reduced_scene_fog"),
                    targets:&[Some(wgpu::ColorTargetState{format:HDR,blend:Some(wgpu::BlendState{color:wgpu::BlendComponent::OVER,
                        alpha:wgpu::BlendComponent{src_factor:wgpu::BlendFactor::Zero,dst_factor:wgpu::BlendFactor::One,operation:wgpu::BlendOperation::Add}}),
                        write_mask:wgpu::ColorWrites::ALL})],compilation_options:Default::default()}),
                primitive:Default::default(),depth_stencil:None,multisample:Default::default(),multiview_mask:None,
            }));
        }
        if reduced_edge.is_some() && self.reduced_pipes.is_none(){
            let screen_layout=d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{label:Some("reduced particle fog"),bind_group_layouts:&[Some(&self.frame_bgl)],immediate_size:0});
        let reduced_fog_pipe=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
            label:Some("reduced target initial fog"),layout:Some(&screen_layout),cache:None,
            vertex:wgpu::VertexState{module:&self.pipelines.forward_module,entry_point:Some("vs_screen_light"),buffers:&[],compilation_options:Default::default()},
            fragment:Some(wgpu::FragmentState{module:&self.pipelines.forward_module,entry_point:Some("fs_reduced_scene_fog"),targets:&[Some(HDR.into())],compilation_options:Default::default()}),
            primitive:Default::default(),depth_stencil:None,multisample:Default::default(),multiview_mask:None,
        });
        let reduced_depth_pipe=crate::vfx_reduced::HalfParticleDepth::new(d);
        let reduced_resolve_pipe=crate::vfx_reduced::ReducedParticleComposite::new(d,HDR,1);
            self.reduced_pipes=Some((reduced_fog_pipe,reduced_depth_pipe,reduced_resolve_pipe));
        }
        let targets = self.targets.as_mut().unwrap();
        if reduced_edge.is_some() && targets.reduced_particles.is_none() {
            let size=wgpu::Extent3d{width:targets.size[0].div_ceil(2),height:targets.size[1].div_ceil(2),depth_or_array_layers:1};
            let mk=|label,format|d.create_texture(&wgpu::TextureDescriptor{label:Some(label),size,mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING|hdr_probe::copy_usage(),view_formats:&[]}).create_view(&Default::default());
            targets.reduced_particles=Some((mk("reduced scene fog and particles",HDR),mk("reduced scene depth",DEPTH)));
        } else if reduced_edge.is_none() {targets.reduced_particles=None;}
        self.particles.configure_reduced(d,targets.reduced_particles.as_ref().map(|(_,z)|z));
        let dof=env.depth_of_field.filter(|opt|opt.active());
        let focus_active=dof.is_some() || env.thin_lens.is_some();
        let passes = if env.thin_lens.is_some() { 1 } else { 2 };
        if focus_active && targets.dof_targets.as_ref().is_none_or(|v| v.len()!=passes) {
            targets.dof_targets=Some(["depth of field gather","depth of field resolved"].into_iter().take(passes).map(|name|d.create_texture(&wgpu::TextureDescriptor{
                label:Some(name),size:targets.pre_depth.texture().size(),mip_level_count:1,sample_count:1,
                dimension:wgpu::TextureDimension::D2,format:HDR,
                usage:wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::RENDER_ATTACHMENT,view_formats:&[],
            }).create_view(&Default::default())).collect());
        } else if !focus_active { targets.dof_targets=None; }
        if late_writer && targets.transparency_depth.is_none() {
            let texture = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("transparent forward depth"),
                size: targets.pre_depth.texture().size(),
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
                format: DEPTH, view_formats: &[],
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            });
            targets.transparency_depth = Some(texture.create_view(&Default::default()));
        } else if !late_writer {
            targets.transparency_depth = None;
        }
        let t = self.targets.as_ref().unwrap();
        let fog = env.fog.as_ref();
        prepare_vfx(
            &self.gpu,
            &mut self.particles,
            &mut self.gpu_particles,
            &scene,
            assets,
            encoder,
            &t.pre_depth,
            &crate::vfx_render::VfxView {
                view_projection: view_proj,
                view,
                camera: Vec3::from_array(cam.eye),
                viewport: canvas,
                time: scene.time,
                particle_tint: env.particle_tint.unwrap_or([1.;3]),
                particle_ambient_tint: env.particle_ambient_tint.unwrap_or([1.;3]),
                particle_field_lighting:env.particle_field_lighting,
                particle_layer_distances:env.particle_layer_distances,
                fog_color: fog.map_or([0.; 3], |f| f.color),
                fog: fog.map_or([0.; 4], |f| match f.model {
                    // Smoothstep: active flag, end distance, unused, start.
                    crysirror_scene::view::FogModel::Smoothstep | crysirror_scene::view::FogModel::LinearViewDepth => [1., f.end_distance, 0., f.start_distance],
                    _ => [f.density, f.height_falloff, f.base_height, f.start_distance],
                }),
                fog_max_opacity: fog.map_or(1., |f| f.max_opacity),
                fog_model: fog.map_or(0., fog_model),
            },
        )?;
        let frame_bind_with =
            |opaque_depth: &wgpu::TextureView,
             frame_buf: &wgpu::Buffer,
             light_bufs: &crate::lights::LightBuffers, light_array:&wgpu::TextureView| {
                d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pbr frame"),
                    layout: &self.frame_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: frame_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&self.shadow_map),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.shadow_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&e.prefiltered),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&self.env_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&self.brdf_lut),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::TextureView(&e.source),
                        },
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::TextureView(
                                t.rt_ao.as_ref().unwrap_or(&t.ao),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::TextureView(opaque_depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 9,
                            resource: light_bufs.lights.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 10,
                            resource: light_bufs.grid.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 11,
                            resource: light_bufs.indices.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 12,
                            resource: self.local_shadows.matrices.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 13,
                            resource: wgpu::BindingResource::TextureView(&self.local_shadows.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 14,
                            resource: wgpu::BindingResource::TextureView(light_array),
                        },
                        wgpu::BindGroupEntry {
                            binding: 15,
                            resource: wgpu::BindingResource::TextureView(&self.probes.maps_view),
                        },
                    ],
                })
            };
        let frame_bind_for = |opaque_depth: &wgpu::TextureView| {
            frame_bind_with(opaque_depth, &self.frame_buf, &self.light_bufs,&t.lighting_array)
        };
        let frame_bind = frame_bind_for(&t.pre_depth);
        // Morphed vertex buffers: upload changed blends, drop unused ones.
        for (dk, hash, vertices) in morph_uploads {
            let bytes = bytes_of_vertices(&vertices);
            match self.morph_buffers.get_mut(&dk) {
                Some(b) if b.2 == vertices.len() => {
                    self.gpu.queue.write_buffer(&b.1, 0, &bytes);
                    b.0 = hash;
                }
                _ => {
                    let buffer =
                        self.gpu
                            .device
                            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("pbr morphed vertices"),
                                contents: &bytes,
                                usage: wgpu::BufferUsages::VERTEX
                                    | wgpu::BufferUsages::COPY_DST
                                    | rt_buffer_usage(&self.gpu.device),
                            });
                    self.morph_buffers
                        .insert(dk, (hash, buffer, vertices.len()));
                }
            }
        }
        self.morph_buffers.retain(|k, _| morph_live.contains(k));
        // Do not bind the writable prepass attachment as a sampled texture.
        let pre_frame_bind = frame_bind_with(&self.cascade_layers[0],&self.frame_buf,&self.light_bufs,&t.lighting_no_planar);
        let native_sun_packet = env.native_sun_atlas.as_ref().filter(|packet| {
            packet.valid() && packet.camera == scene.camera && packet.canvas == canvas && models_complete
                && self.programs.needs_native_sun(scene.environment_client)
        });
        if native_sun_packet.is_some() {
            if self.native_sun.is_none() {
                self.native_sun = crate::program::native_sun::Targets::allocate(&self.gpu);
            }
            if self.native_sun.is_some() {
                self.pipelines.prepare_native_sun(d)?;
                for family in self.custom_pipelines.values_mut() {
                    family.prepare_native_sun(d)?;
                }
            }
        }
        let morph_buffers = &self.morph_buffers;
        let vertex_buffer = |r: &DrawRef, p: &'_ GpuPrim| -> wgpu::Buffer {
            if r.morph {
                if let Some(b) = morph_buffers.get(&r.key) {
                    return b.1.clone();
                }
            }
            p.vertices.clone()
        };
        let get = |r: &DrawRef| -> (
            &GpuPrim,
            &wgpu::BindGroup,
            bool,
            AlphaMode,
            &SurfacePipelines,
        ) {
            let (prim, mat) = if r.kind == 0 {
                let model = &self.models[r.model.as_ref().unwrap()];
                let p = &model.meshes[r.mesh as usize][r.prim];
                (p, &model.materials[p.material])
            } else {
                let (p, m) = &flat[r.flat];
                (p, m)
            };
            let mat = if let Some(k) = &r.override_key {
                &self.overrides[k].material
            } else {
                mat
            };
            (
                prim,
                &mat.bind,
                mat.double_sided,
                mat.alpha,
                mat.shader
                    .as_ref()
                    .map_or(&self.pipelines, |k| &self.custom_pipelines[k]),
            )
        };
        let outlined = |r: &DrawRef| -> bool {
            let mat = match &r.override_key {
                Some(k) => &self.overrides[k].material,
                None if r.kind == 0 => {
                    let model = &self.models[r.model.as_ref().unwrap()];
                    &model.materials[model.meshes[r.mesh as usize][r.prim].material]
                }
                None => &flat[r.flat].1,
            };
            mat.outline
        };
        let mut transparent_draws: Vec<_> =
            draws.iter().filter(|r| r.casting.visible() && !r.raster.geometry(get(r).3)).collect();
        // Back to front per mesh instance (the centre of all its primitives'
        // bounds), then primitive order inside one mesh: overlapping
        // transparent submeshes (decals, eye highlights) keep their authored
        // order instead of flipping with the camera.
        let depth = |r: &DrawRef| {
            let (lo, hi) = if r.kind == 0 {
                let model = &self.models[r.model.as_ref().unwrap()];
                model.meshes[r.mesh as usize].iter().fold(
                    (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                    |(lo, hi), p| (lo.min(p.bounds.0), hi.max(p.bounds.1)),
                )
            } else {
                get(r).0.bounds
            };
            let world = Mat4::from_cols_array_2d(&objects[r.object as usize].model)
                .transform_point3((lo + hi) * 0.5);
            -view.transform_point3(world).z
        };
        transparent_draws.sort_by(|a, b| {
            a.raster.queue.map_or(3000, |q| q.order).cmp(&b.raster.queue.map_or(3000, |q| q.order))
                .then_with(|| depth(b).total_cmp(&depth(a)))
                .then(a.object.cmp(&b.object))
                .then(a.prim.cmp(&b.prim))
        });
        let mut geometry_draws: Vec<_> = draws.iter().filter(|r| r.casting.visible() && r.raster.geometry(get(r).3)).collect();
        if geometry_draws.iter().any(|r| r.raster.queue.is_some()) {
            geometry_draws.sort_by_key(|r| r.raster.queue.map_or(2000, |q| q.order));
        }
        let simple_pass = |enc: &mut wgpu::CommandEncoder,
                           label: &str,
                           dst: &wgpu::TextureView,
                           pipe: &wgpu::RenderPipeline,
                           bind: &wgpu::BindGroup| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        };

        // 0. GPU cluster-LOD selection: one dispatch per clustered draw.
        let lod_out = &self.lod_gpu.out;
        let lod_args = &self.lod_gpu.args;
        if !lod_jobs.is_empty() {
            let mut bytes = vec![0u8; lod_jobs.len() * LOD_PARAMS_STRIDE as usize];
            for (i, (_, p)) in lod_jobs.iter().enumerate() {
                let at = i * LOD_PARAMS_STRIDE as usize;
                bytes[at..at + std::mem::size_of::<LodParams>()]
                    .copy_from_slice(bytemuck::bytes_of(p));
            }
            let pbuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lod select params"),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind0 = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("lod select"),
                layout: &self.lod_gpu.bgl0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &pbuf,
                            offset: 0,
                            size: wgpu::BufferSize::new(std::mem::size_of::<LodParams>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: lod_out.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: lod_args.as_entire_binding(),
                    },
                ],
            });
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("lod select"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.lod_gpu.pipe);
            for (i, (di, p)) in lod_jobs.iter().enumerate() {
                let r = &draws[*di];
                let lod = self.models[r.model.as_ref().unwrap()].meshes[r.mesh as usize][r.prim]
                    .lod
                    .as_ref()
                    .unwrap();
                cpass.set_bind_group(0, &bind0, &[(i as u64 * LOD_PARAMS_STRIDE) as u32]);
                cpass.set_bind_group(1, &lod.gpu_bind, &[]);
                let n = p.slots[2];
                let x = n.clamp(1, 65535);
                cpass.dispatch_workgroups(x, n.div_ceil(x), 1);
            }
        }
        // Draw a primitive: GPU-selected cut (indirect), CPU ranges, or whole.
        macro_rules! draw_prim {
            ($pass:expr, $r:expr, $p:expr, $shadow:expr) => {{
                match (&$p.lod, $r.gpu) {
                    (Some(_), Some(slot)) => {
                        $pass.set_index_buffer(lod_out.slice(..), wgpu::IndexFormat::Uint32);
                        $pass.draw_indexed_indirect(lod_args, (2 * slot + $shadow) * 20);
                    }
                    (Some(l), None) if !$r.ranges.is_empty() => {
                        $pass.set_index_buffer(l.indices.slice(..), wgpu::IndexFormat::Uint32);
                        for range in &$r.ranges {
                            $pass.draw_indexed(range.clone(), 0, 0..1);
                        }
                    }
                    _ => {
                        $pass.set_index_buffer($p.indices.slice(..), wgpu::IndexFormat::Uint32);
                        $pass.draw_indexed(0..$p.count, 0, 0..1);
                    }
                }
            }};
        }

        // Opt-out for paired real-window capture/profiling. Production
        // defaults to identical-image conservative caster rejection.
        static PROFILE_UNCULLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let cull_static_casters = !*PROFILE_UNCULLED.get_or_init(|| std::env::var_os("CRYSIRROR_PROFILE_UNCULLED_SUN").is_some());
        // 1. Shadow cascades.
        for c in 0..CASCADES {
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cascade light"),
                layout: &self.shadow_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.cascade_bufs[c].as_entire_binding(),
                }],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("sun cascade"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.cascade_layers[c],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if sun.shadows && vsm_cfg.is_none() {
                let light_clip = Mat4::from_cols_array_2d(&cascades[c]);
                pass.set_bind_group(0, &bind, &[]);
                for r in &draws {
                    let (p, mat, _, alpha, pipelines) = get(r);
                    if !r.casting.casts() || alpha.transparent() && r.raster.queue.is_none() {
                        continue;
                    }
                    if cull_static_casters && !r.skinned && !r.morph && std::ptr::eq(pipelines, &self.pipelines)
                        && !rigid_shadow_xy_visible(
                            light_clip * Mat4::from_cols_array_2d(&objects[r.object as usize].model),
                            p.bounds,
                        ) { continue; }
                    pass.set_bind_group(2, mat, &[]);
                    pass.set_pipeline(if r.skinned {
                        &pipelines.shadow_skin
                    } else {
                        &pipelines.shadow
                    });
                    pass.set_bind_group(
                        1,
                        &self.object_bind,
                        &[(r.object as u64 * OBJECT_STRIDE) as u32],
                    );
                    if r.skinned {
                        pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                    }
                    pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                    draw_prim!(pass, r, p, 1);
                }
            }
        }
        // This separately typed atlas is consumed only by the authored
        // receiver and is recorded in this submission, never from generic
        // PBR cascades, a screen mask, or a previous cached frame.
        if let Some(packet) = native_sun_packet
            && let Some(targets) = self.native_sun.as_mut()
            && draws.iter().any(|r| r.owner == scene.environment_client
                && r.casting.casts() && !get(r).3.transparent())
        {
            let banks = packet.view_proj_columns.map(|view_proj| {
                let buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("native sun caster constants"),
                    contents: bytemuck::bytes_of(&ShadowUniform {
                        view_proj,
                        camera_time: [cam.eye[0], cam.eye[1], cam.eye[2], scene.time],
                    }),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("native sun caster constants"),
                    layout: &self.shadow_bgl,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
                })
            });
            if let Some(frame) = targets.record(&self.gpu, encoder, packet.lookup, |c, pass| {
                let clip = Mat4::from_cols_array_2d(&packet.view_proj_columns[c]);
                pass.set_bind_group(0, &banks[c], &[]);
                for r in &draws {
                    let (p, mat, _, alpha, pipelines) = get(r);
                    if r.owner != scene.environment_client || !r.casting.casts() || alpha.transparent() && r.raster.queue.is_none() {
                        continue;
                    }
                    if !r.skinned && !r.morph && std::ptr::eq(pipelines, &self.pipelines)
                        && !rigid_shadow_xy_visible(
                            clip * Mat4::from_cols_array_2d(&objects[r.object as usize].model),
                            p.bounds,
                        )
                    {
                        continue;
                    }
                    pass.set_pipeline(&pipelines.native_sun.as_ref().unwrap().0[usize::from(r.skinned)]);
                    pass.set_bind_group(2, mat, &[]);
                    pass.set_bind_group(1, &self.object_bind, &[(r.object as u64 * OBJECT_STRIDE) as u32]);
                    if r.skinned {
                        pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                    }
                    pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                    // Loaded host mesh indices, not the PBR cascade's CPU
                    // selected cut or a compacted list built against its camera.
                    pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..p.count, 0, 0..1);
                }
            }) {
                self.programs.publish_native_sun(scene.environment_client, frame);
            }
        }
        // 1b. Local-light shadow atlas: casters within each light's range.
        let page_binds: HashMap<(crate::vsm::PageKey, u32), wgpu::BindGroup> =
            match (&vsm_cfg, &vsm_setup) {
                (Some(cfg), Some((light_view, depth, _, _))) => vsm_render
                    .iter()
                    .map(|(key, phys)| {
                        let proj = crate::vsm::page_projection(cfg.texel_size, *key, *depth);
                        let buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("vsm page"),
                            contents: bytemuck::bytes_of(&ShadowUniform {
                                view_proj: (proj * *light_view).to_cols_array_2d(),
                                camera_time: [cam.eye[0], cam.eye[1], cam.eye[2], scene.time],
                            }),
                            usage: wgpu::BufferUsages::UNIFORM,
                        });
                        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("vsm page"),
                            layout: &self.shadow_bgl,
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buf.as_entire_binding(),
                            }],
                        });
                        ((*key, *phys), bind)
                    })
                    .collect(),
                _ => HashMap::new(),
            };
        if !self.local_shadows.lazy_atlas || !self.local_shadows.tiles.is_empty() || !vsm_render.is_empty() {
            let ls = &self.local_shadows;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("local shadow atlas"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &ls.view,
                    // Cached virtual shadow pages survive; tiles are cleared one by one.
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let spheres: Vec<(Vec3, f32)> = draws
                .iter()
                .map(|r| {
                    let (p, ..) = get(r);
                    let m = Mat4::from_cols_array_2d(&objects[r.object as usize].model);
                    let scale = m
                        .x_axis
                        .truncate()
                        .length()
                        .max(m.y_axis.truncate().length())
                        .max(m.z_axis.truncate().length());
                    (
                        m.transform_point3((p.bounds.0 + p.bounds.1) * 0.5),
                        (p.bounds.1 - p.bounds.0).length() * 0.5 * scale,
                    )
                })
                .collect();
            macro_rules! draw_casters {
                ($pass:expr, $keep:expr) => {{
                    let pass = &mut $pass;
                    let keep = $keep;
                    for (r, (c, rad)) in draws.iter().zip(&spheres) {
                        if !keep(*c, *rad) {
                            continue;
                        }
                        let (p, mat, _, alpha, pipelines) = get(r);
                        if !r.casting.casts() || alpha.transparent() && r.raster.queue.is_none() {
                            continue;
                        }
                        pass.set_bind_group(2, mat, &[]);
                        pass.set_pipeline(if r.skinned {
                            &pipelines.shadow_skin
                        } else {
                            &pipelines.shadow
                        });
                        pass.set_bind_group(
                            1,
                            &self.object_bind,
                            &[(r.object as u64 * OBJECT_STRIDE) as u32],
                        );
                        if r.skinned {
                            pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                        }
                        pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                        draw_prim!(pass, r, p, 1);
                    }
                }};
            }
            // Virtual shadow pages: clear and draw casters overlapping the page.
            if let (Some(cfg), Some((light_view, _, _, _))) = (&vsm_cfg, &vsm_setup) {
                let page_px = crate::vsm::PAGE;
                for (key, phys) in &vsm_render {
                    let (x, y) = crate::vsm::phys_rect(*phys);
                    pass.set_viewport(x as f32, y as f32, page_px as f32, page_px as f32, 0., 1.);
                    pass.set_scissor_rect(x, y, page_px, page_px);
                    pass.set_pipeline(&self.vsm.clear_pipe);
                    pass.draw(0..3, 0..1);
                    pass.set_bind_group(0, &page_binds[&(*key, *phys)], &[]);
                    let pw = crate::vsm::page_world(cfg.texel_size, key.0);
                    let mid = glam::Vec2::new((key.1 as f32 + 0.5) * pw, (key.2 as f32 + 0.5) * pw);
                    draw_casters!(pass, |c: Vec3, rad: f32| {
                        let lc = light_view.transform_point3(c);
                        (lc.x - mid.x).abs() <= pw * 0.5 + rad
                            && (lc.y - mid.y).abs() <= pw * 0.5 + rad
                    });
                }
            }
            for (k, tile) in ls.tiles.iter().enumerate() {
                let (x, y, size) = crate::lights::tile_rect(k);
                pass.set_viewport(x as f32, y as f32, size as f32, size as f32, 0., 1.);
                pass.set_scissor_rect(x, y, size, size);
                pass.set_pipeline(&self.vsm.clear_pipe);
                pass.draw(0..3, 0..1);
                pass.set_bind_group(0, &ls.tile_binds[k], &[]);
                for (r, (c, rad)) in draws.iter().zip(&spheres) {
                    if (*c - tile.position).length() > tile.range + rad {
                        continue;
                    }
                    let (p, mat, _, alpha, pipelines) = get(r);
                    if !r.casting.casts() || alpha.transparent() && r.raster.queue.is_none() {
                        continue;
                    }
                    pass.set_bind_group(2, mat, &[]);
                    pass.set_pipeline(if r.skinned {
                        &pipelines.shadow_skin
                    } else {
                        &pipelines.shadow
                    });
                    pass.set_bind_group(
                        1,
                        &self.object_bind,
                        &[(r.object as u64 * OBJECT_STRIDE) as u32],
                    );
                    if r.skinned {
                        pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                    }
                    pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                    draw_prim!(pass, r, p, 1);
                }
            }
        }
        // Camera-projected planar reflection. Draw the opposite eye's view, not a
        // sky lookup or a reprojection of the primary framebuffer. A binding
        // restricted to layers 0/1 prevents reading back the layer we're writing.
        if let (Some((pos,mview,clip)),Some(dst))=(mirrored,t.planar_color.as_ref()) {
            let vp=proj*mview;let mut f=fu;
            f.view_proj=vp.to_cols_array_2d();f.view_proj_nojitter=f.view_proj;f.prev_view_proj=f.view_proj;
            f.view=mview.to_cols_array_2d();f.inv_view_proj=vp.inverse().to_cols_array_2d();
            f.camera_pos=pos.extend(1.).to_array();f.planar_mode=[0.,1.,0.,0.];f.planar_clip=clip;
            f.misc[0]=0.;f.misc[3]=0.;f.ssr=[0.;4];f.rt_shadow=[0.;4];
            let cl=crate::lights::build(&scene.lights,&crate::lights::ClusterView {
                view:mview, fov_y_radians:cam.fov_y_degrees.to_radians(),orthographic:cam.orthographic,
                aspect,near:cam.near,far:cam.far,
            },|i|alloc.slots[i]);
            f.clusters[2]=cl.lights.len() as f32;
            let mut lb=crate::lights::LightBuffers::new(d);lb.upload(d,&self.gpu.queue,&cl);
            let uniform=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{
                label:Some("planar reflected camera"),contents:bytemuck::bytes_of(&f),usage:wgpu::BufferUsages::UNIFORM,
            });
            let bind=frame_bind_with(&self.cascade_layers[0],&uniform,&lb,&t.lighting_no_planar);
            let transient = t.msaa_depth.texture().usage().contains(wgpu::TextureUsages::TRANSIENT_ATTACHMENT);
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label:Some("planar reflected opaque scene and sky"),multiview_mask:None,
                color_attachments:&[Some(wgpu::RenderPassColorAttachment{depth_slice:None,
                    view:t.msaa_color.as_ref().unwrap_or(dst),resolve_target:t.msaa_color.as_ref().map(|_|dst),
                    ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store:if transient && t.msaa_color.is_some() {wgpu::StoreOp::Discard} else {wgpu::StoreOp::Store}}})],
                depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:&t.msaa_depth,
                    depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Clear(1.),store:if transient {wgpu::StoreOp::Discard} else {wgpu::StoreOp::Store}}),stencil_ops:None}),
                timestamp_writes:None,occlusion_query_set:None,
            });
            pass.set_bind_group(0,&bind,&[]);
            for r in &draws {
                let (p,mat,double,alpha,pipelines)=get(r);
                if alpha.transparent() || !r.casting.visible(){continue;}
                let a=p.aux.as_ref();
                pass.set_pipeline(match (r.skinned,a.is_some(),double) {
                    (false,false,false)=>&pipelines.opaque,(false,false,true)=>&pipelines.opaque_double,
                    (false,true,false)=>&pipelines.opaque_aux,(false,true,true)=>&pipelines.opaque_aux_double,
                    (true,false,false)=>&pipelines.opaque_skin,(true,false,true)=>&pipelines.opaque_skin_double,
                    (true,true,false)=>&pipelines.opaque_skin_aux,(true,true,true)=>&pipelines.opaque_skin_aux_double,
                });
                if r.skinned{pass.set_vertex_buffer(1,p.skin.as_ref().unwrap().slice(..));}
                if let Some(a)=a{pass.set_vertex_buffer(1+u32::from(r.skinned),a.slice(..));}
                pass.set_bind_group(1,mat,&[]);pass.set_bind_group(2,&self.object_bind,&[(r.object as u64*OBJECT_STRIDE) as u32]);
                pass.set_vertex_buffer(0,vertex_buffer(r,p).slice(..));draw_prim!(pass,r,p,1);
            }
            if !self.programs.draw_sky(&mut pass,true) && env.show_sky {
                pass.set_pipeline(&self.sky);pass.set_bind_group(0,&bind,&[]);pass.draw(0..3,0..1);
            }
        }
        // 1c. Reflection captures (ADR 0024): six 90° faces of the opaque scene
        // and sky (no AO/SSR/probes; sun cascades are the main view's), then
        // cube → equirect, a box-filtered mip chain and the GGX prefilter.
        // Render the six capture faces around a point into `probes.faces`
        // (reflection captures, ADR 0024; irradiance probes, ADR 0028).
        // Irradiance captures ($gi) use the small GI targets, draw back faces
        // (to detect probes inside geometry) and write hit distances to alpha.
        let cap_spheres: Vec<(Vec3, f32)> = if captures.is_empty() && gi_jobs.is_empty() {
            Vec::new()
        } else {
            draws
                .iter()
                .map(|r| {
                    let (p, ..) = get(r);
                    let m = Mat4::from_cols_array_2d(&objects[r.object as usize].model);
                    let scale = m
                        .x_axis
                        .truncate()
                        .length()
                        .max(m.y_axis.truncate().length())
                        .max(m.z_axis.truncate().length());
                    (
                        m.transform_point3((p.bounds.0 + p.bounds.1) * 0.5),
                        (p.bounds.1 - p.bounds.0).length() * 0.5 * scale,
                    )
                })
                .collect()
        };
        macro_rules! capture_faces {
            ($pos:expr, $gi:expr) => {{
                let pr = &self.probes;
                let pos: Vec3 = $pos;
                let gi: bool = $gi;
                let face_px = if gi {
                    crate::probes::GI_FACE
                } else {
                    crate::probes::FACE
                } as f32;
                for (k, (f, u)) in crate::probes::FACES.iter().enumerate() {
                    let fview = Mat4::look_at_rh(pos, pos + *f, *u);
                    let fproj =
                        Mat4::perspective_rh(std::f32::consts::FRAC_PI_2, 1., cam.near, cam.far);
                    let vp = (fproj * fview).to_cols_array_2d();
                    let mut ffu = fu;
                    ffu.view_proj = vp;
                    ffu.view_proj_nojitter = vp;
                    ffu.prev_view_proj = vp;
                    ffu.inv_view_proj = (fproj * fview).inverse().to_cols_array_2d();
                    ffu.view = fview.to_cols_array_2d();
                    ffu.camera_pos = [pos.x, pos.y, pos.z, 1.];
                    ffu.screen = [face_px, face_px, 1. / face_px, 1. / face_px];
                    ffu.misc[0] = 0.;
                    ffu.misc[3] = if gi { 1. } else { 0. };
                    ffu.ssr = [0.; 4];
                    ffu.probes = [[0.; 4]; 24];
                    ffu.rt_shadow = [0.; 4];
                    let cl = crate::lights::build(
                        &scene.lights,
                        &crate::lights::ClusterView {
                            view: fview,
                            fov_y_radians: std::f32::consts::FRAC_PI_2,
                            orthographic: None,
                            aspect: 1.,
                            near: cam.near,
                            far: cam.far,
                        },
                        |i| alloc.slots[i],
                    );
                    ffu.clusters[2] = cl.lights.len() as f32;
                    let mut lb = crate::lights::LightBuffers::new(d);
                    lb.upload(d, &self.gpu.queue, &cl);
                    let fbuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("probe face frame"),
                        contents: bytemuck::bytes_of(&ffu),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let bind = frame_bind_with(&self.cascade_layers[0], &fbuf, &lb,&t.lighting_no_planar);
                    let face_view = crate::probes::ProbeResources::layer_view(
                        if gi { &pr.gi_faces } else { &pr.faces },
                        k as u32,
                        0,
                    );
                    // Store, not Discard: wgpu tracks every discarded attachment
                    // per encoder and rescans that list on each new discard, which
                    // made hundreds of capture passes per frame quadratic.
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        multiview_mask: None,
                        label: Some("probe capture face"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            depth_slice: None,
                            view: if self.quality.samples == 1 {
                                &face_view
                            } else if gi {
                                &pr.gi_msaa_color
                            } else {
                                &pr.msaa_color
                            },
                            resolve_target: (self.quality.samples > 1).then_some(&face_view),
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: if gi {
                                &pr.gi_msaa_depth
                            } else {
                                &pr.msaa_depth
                            },
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    pass.set_bind_group(0, &bind, &[]);
                    let right = f.cross(*u);
                    let planes = [*f + right, *f - right, *f + *u, *f - *u]
                        .map(|n| n * std::f32::consts::FRAC_1_SQRT_2);
                    for (r, (c, rad)) in draws.iter().zip(&cap_spheres) {
                        if planes.iter().any(|n| n.dot(*c - pos) < -rad) {
                            continue;
                        }
                        let (p, mat, double, alpha, pipelines) = get(r);
                        if alpha.transparent() || !r.casting.visible() {
                            continue;
                        }
                        let aux = p.aux.as_ref();
                        pass.set_pipeline(match (r.skinned, aux.is_some(), double || gi) {
                            (false, false, false) => &pipelines.opaque,
                            (false, false, true) => &pipelines.opaque_double,
                            (false, true, false) => &pipelines.opaque_aux,
                            (false, true, true) => &pipelines.opaque_aux_double,
                            (true, false, false) => &pipelines.opaque_skin,
                            (true, false, true) => &pipelines.opaque_skin_double,
                            (true, true, false) => &pipelines.opaque_skin_aux,
                            (true, true, true) => &pipelines.opaque_skin_aux_double,
                        });
                        if r.skinned {
                            pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                        }
                        if let Some(aux) = aux {
                            pass.set_vertex_buffer(1 + u32::from(r.skinned), aux.slice(..));
                        }
                        pass.set_bind_group(1, mat, &[]);
                        pass.set_bind_group(
                            2,
                            &self.object_bind,
                            &[(r.object as u64 * OBJECT_STRIDE) as u32],
                        );
                        pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                        draw_prim!(pass, r, p, 1);
                    }
                    if env.show_sky {
                        pass.set_pipeline(&self.sky);
                        pass.set_bind_group(0, &bind, &[]);
                        pass.draw(0..3, 0..1);
                    }
                }
            }};
        }
        for (slot, want, authored) in &captures {
            let pr = &self.probes;
            let (source, source_width, source_mips) = match authored {
                Some((tex, w, m)) => (tex.create_view(&Default::default()), *w, *m),
                None => {
                    capture_faces!(Vec3::from_array(want.position), false);
                    let faces_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("probe faces"),
                        layout: &pr.bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: pr.faces_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&pr.faces_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(&self.linear),
                            },
                        ],
                    });
                    simple_pass(
                        encoder,
                        "probe equirect",
                        &crate::probes::ProbeResources::layer_view(&pr.source, 0, 0),
                        &pr.pipeline,
                        &faces_bind,
                    );
                    for m in 1..pr.source_mips {
                        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("probe source mip"),
                            layout: &self.step_bgl,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: self.post_buf.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(
                                        &crate::probes::ProbeResources::layer_view(
                                            &pr.source,
                                            0,
                                            m - 1,
                                        ),
                                    ),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::Sampler(&self.linear),
                                },
                            ],
                        });
                        simple_pass(
                            encoder,
                            "probe source mip",
                            &crate::probes::ProbeResources::layer_view(&pr.source, 0, m),
                            &self.copy_hdr,
                            &bind,
                        );
                    }
                    (
                        pr.source.create_view(&Default::default()),
                        crate::probes::PROBE_W,
                        pr.source_mips,
                    )
                }
            };
            for mip in 0..PREFILTER_MIPS {
                let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("probe prefilter"),
                    contents: bytemuck::cast_slice(&[
                        mip as f32 / (PREFILTER_MIPS - 1) as f32,
                        source_width as f32,
                        source_mips as f32,
                        0.,
                    ]),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("probe prefilter"),
                    layout: &self.step_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: ubuf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&source),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.env_sampler),
                        },
                    ],
                });
                simple_pass(
                    encoder,
                    "probe prefilter",
                    &crate::probes::ProbeResources::layer_view(&pr.maps, *slot as u32, mip),
                    &self.prefilter,
                    &bind,
                );
            }
        }
        // 1d. Irradiance probe refreshes: capture faces, project to SH L1.
        for (index, pos) in &gi_jobs {
            capture_faces!(*pos, true);
            let mut faces = [[0f32; 4]; 12];
            for (k, (f, u)) in crate::probes::FACES.iter().enumerate() {
                faces[2 * k] = [f.x, f.y, f.z, 0.];
                faces[2 * k + 1] = [u.x, u.y, u.z, 0.];
            }
            let job = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gi job"),
                contents: bytemuck::bytes_of(&GiJob {
                    probe: [
                        *index,
                        (GI_OFFSET / 16) as u32,
                        (GI_VIS_OFFSET / 16) as u32,
                        0,
                    ],
                    faces,
                    params: [gi_max_distance, GI_BACKFACE_LIMIT, 0., 0.],
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gi project"),
                layout: &self.gi.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.probes.gi_faces_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.local_shadows.matrices.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: job.as_entire_binding(),
                    },
                ],
            });
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("gi project"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.gi.pipe);
            cpass.set_bind_group(0, &bind, &[]);
            cpass.dispatch_workgroups(1, 1, 1);
        }
        // 2. Depth / view normal / motion prepass.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("prepass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &t.normal,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.,
                                g: 0.,
                                b: 1.,
                                a: 0.,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &t.velocity,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.pre_depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &pre_frame_bind, &[]);
            for r in &draws {
                let (p, mat, double, alpha, pipelines) = get(r);
                if !r.casting.visible() || !r.raster.geometry(alpha) {
                    continue;
                }
                pass.set_pipeline(match (r.skinned, double) {
                    (false, false) => &pipelines.prepass,
                    (false, true) => &pipelines.prepass_double,
                    (true, false) => &pipelines.prepass_skin,
                    (true, true) => &pipelines.prepass_skin_double,
                });
                if r.skinned {
                    pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                }
                pass.set_bind_group(1, mat, &[]);
                pass.set_bind_group(
                    2,
                    &self.object_bind,
                    &[(r.object as u64 * OBJECT_STRIDE) as u32],
                );
                pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                draw_prim!(pass, r, p, 0);
            }
        }
        // Skinned and blend-shape program draws deform first.
        self.programs.deform(&self.gpu, encoder);
        // Opaque program draws join the prepass depth, which later stages
        // (transparency, screen-space effects) read.
        if self.programs.has_depth() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("program depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.pre_depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            self.programs.draw_depth(&mut pass);
        }
        // 2b. Mark the virtual shadow pages this frame's pixels sample.
        if let (Some(cfg), Some((light_view, _, footprint, centers))) = (&vsm_cfg, &vsm_setup) {
            if self.vsm.pending.is_none() {
                let mut c = [[0i32; 4]; 8];
                for (l, v) in centers.iter().enumerate() {
                    c[l / 2][(l % 2) * 2] = v[0];
                    c[l / 2][(l % 2) * 2 + 1] = v[1];
                }
                let u = MarkUniform {
                    inv_view_proj: view_proj.inverse().to_cols_array_2d(),
                    light_view: light_view.to_cols_array_2d(),
                    camera: [cam.eye[0], cam.eye[1], cam.eye[2], *footprint],
                    params: [
                        cfg.texel_size,
                        cfg.levels as f32,
                        canvas[0] as f32,
                        canvas[1] as f32,
                    ],
                    centers: c,
                };
                let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("vsm mark"),
                    contents: bytemuck::bytes_of(&u),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("vsm mark"),
                    layout: &self.vsm.mark_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: ubuf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&t.pre_depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: self.vsm.requests.as_entire_binding(),
                        },
                    ],
                });
                encoder.clear_buffer(&self.vsm.requests, 0, None);
                {
                    let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("vsm mark"),
                        timestamp_writes: None,
                    });
                    cpass.set_pipeline(&self.vsm.mark_pipe);
                    cpass.set_bind_group(0, &bind, &[]);
                    cpass.dispatch_workgroups(canvas[0].div_ceil(8), canvas[1].div_ceil(8), 1);
                }
                encoder.copy_buffer_to_buffer(
                    &self.vsm.requests,
                    0,
                    &self.vsm.staging,
                    0,
                    self.vsm.requests.size(),
                );
                vsm_marked = Some(centers.clone());
            }
        }
        // The reduced fog-pattern resolve consumes the opaque depth prepass.
        // A separate layer of the existing lighting array avoids an additional
        // sampled texture in the forward stage (already at the 16-slot limit).
        if let (Some(pattern),Some(dst),Some((_,_,texture)))=(pattern,&t.fog_pattern,&self.fog_pattern_image) {
            let scale=|v:[f32;3]| [1./v[0],1./v[1],1./v[2],0.];
            let offset=|v:[f32;3],s:[f32;3]|[v[0]*scene.time/s[0],v[1]*scene.time/s[1],v[2]*scene.time/s[2],0.];
            let u=FogPatternUniform{inverse_vp:view_proj.inverse().to_cols_array_2d(),view:view.to_cols_array_2d(),
                eye:[cam.eye[0],cam.eye[1],cam.eye[2],pattern.near_fade],
                far_scale:scale(pattern.far_range),near_scale:scale(pattern.near_range),
                far_offset:offset(pattern.far_velocity,pattern.far_range),near_offset:offset(pattern.near_velocity,pattern.near_range)};
            let ub=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("fog pattern"),contents:bytemuck::bytes_of(&u),usage:wgpu::BufferUsages::UNIFORM});
            let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("fog pattern"),layout:&self.fog_pattern_bgl,entries:&[
                wgpu::BindGroupEntry{binding:0,resource:ub.as_entire_binding()},
                wgpu::BindGroupEntry{binding:1,resource:wgpu::BindingResource::TextureView(&t.pre_depth)},
                wgpu::BindGroupEntry{binding:2,resource:wgpu::BindingResource::TextureView(texture)},
                wgpu::BindGroupEntry{binding:3,resource:wgpu::BindingResource::Sampler(&self.material_sampler)}]});
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("fog pattern"),multiview_mask:None,
                color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:dst,depth_slice:None,resolve_target:None,
                    ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color::BLACK),store:wgpu::StoreOp::Store}})],
                depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None});
            pass.set_viewport(0.,0.,fog_size[0] as f32,fog_size[1] as f32,0.,1.);
            pass.set_pipeline(&self.fog_pattern_pipe);pass.set_bind_group(0,&bind,&[]);pass.draw(0..3,0..1);
        }
        // 3. SSAO + blur.
        {
            let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ssao"),
                contents: bytemuck::bytes_of(&ssao_u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let raw = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ssao"),
                layout: &self.ssao_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&t.pre_depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&t.normal),
                    },
                ],
            });
            simple_pass(encoder, "ssao", &t.ao_raw, &self.ssao_pipe, &raw);
            let blur = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ssao blur"),
                layout: &self.blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&t.pre_depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&t.normal),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&t.ao_raw),
                    },
                ],
            });
            simple_pass(encoder, "ssao blur", &t.ao, &self.blur_pipe, &blur);
        }
        if let Some(rt) = &mut self.hardware_rt {
            let towards = (-l).normalize_or_zero();
            ensure!(
                towards.length_squared() > 0.5,
                "hardware shadow sun direction must be nonzero"
            );
            let shadow_view = crate::rt_pbr::ShadowView {
                inverse_view_projection: view_proj.inverse(),
                view_projection: view_proj,
                view,
                towards_sun: towards,
                angular_diameter_degrees: sun.angular_diameter_degrees,
                local: [0, 1].map(|k| {
                    rt_local.get(k).map(|i| {
                        let l = &scene.lights[*i];
                        crate::rt_pbr::LocalShadow {
                            position: Vec3::from_array(l.position),
                            radius: l.source_radius,
                            range: l.range,
                        }
                    })
                }),
            };
            rt.encode_shadows(
                &self.gpu,
                rt_draws.as_deref().unwrap_or(&[]),
                &self.material_bgl,
                &self.palette_buf,
                &shadow_view,
                canvas,
                &t.pre_depth,
                &t.normal,
                &t.ao,
                t.rt_ao.as_ref().context("RT target absent")?,
                encoder,
            )?;
            self.hardware_encoded = true;
            if !rt_gi_jobs.is_empty() {
                let e = self.env.as_ref().context("environment for RT probes")?;
                let gi_view = crate::rt_pbr::GiView {
                    sun_dir: fu.sun_dir,
                    sun_color: fu.sun_color,
                    env_intensity: fu.env[0],
                    env_rotation: fu.env[1],
                    gi_center: fu.gi_center,
                    gi_extent: fu.gi_extent,
                    gi_counts: fu.gi_counts,
                    gi_offset: (GI_OFFSET / 16) as u32,
                    visibility_offset: (GI_VIS_OFFSET / 16) as u32,
                    max_distance: gi_max_distance,
                    backface_limit: GI_BACKFACE_LIMIT,
                    light_count: clusters.lights.len() as u32,
                };
                rt.encode_gi(
                    &self.gpu,
                    &gi_view,
                    &rt_gi_jobs,
                    &e.source,
                    &self.env_sampler,
                    &self.local_shadows.matrices,
                    &self.light_bufs.lights,
                    encoder,
                )?;
            }
        }
        // 3b. Reflections: ray traced against the scene on the hardware RT
        // path when requested (ADR 0058), otherwise screen space against the
        // prepass, colored by the previous frame.
        let mut traced_reflections = false;
        if let (Some(r), Some(rt)) = (&env.reflections, &mut self.hardware_rt) {
            if r.ray_traced {
                let reflection_view = crate::rt_pbr::ReflectionView {
                    inverse_view_projection: view_proj.inverse(),
                    view_projection: view_proj,
                    view,
                    previous_view_projection: t.prev_valid.then_some(prev_view_proj),
                    camera: Vec3::from_array(cam.eye),
                    sun_dir: fu.sun_dir,
                    sun_color: fu.sun_color,
                    env_intensity: fu.env[0],
                    env_rotation: fu.env[1],
                    sh: fu.sh,
                    max_distance: r.max_distance,
                    samples: r.ray_samples,
                    diffuse: false,
                    light_count: clusters.lights.len() as u32,
                };
                traced_reflections = rt.encode_reflections(
                    &self.gpu,
                    &reflection_view,
                    canvas,
                    &t.pre_depth,
                    &t.normal,
                    &t.prev_hdr,
                    &self.linear,
                    &t.ssr,
                    &self.light_bufs.lights,
                    &self
                        .env
                        .as_ref()
                        .context("environment for RT reflection")?
                        .source,
                    encoder,
                )?;
            }
        }
        if let (Some(g), Some(rt)) = (&env.ray_traced_gi, &mut self.hardware_rt) {
            let view = crate::rt_pbr::ReflectionView {
                inverse_view_projection: view_proj.inverse(),
                view_projection: view_proj,
                view,
                previous_view_projection: None,
                camera: Vec3::from_array(cam.eye),
                sun_dir: fu.sun_dir,
                sun_color: fu.sun_color,
                env_intensity: fu.env[0],
                env_rotation: fu.env[1],
                sh: fu.sh,
                max_distance: g.max_distance,
                samples: g.samples,
                diffuse: true,
                light_count: clusters.lights.len() as u32,
            };
            let traced = rt.encode_reflections(
                &self.gpu,
                &view,
                canvas,
                &t.pre_depth,
                &t.normal,
                &t.prev_hdr,
                &self.linear,
                &t.pixel_gi,
                &self.light_bufs.lights,
                &self
                    .env
                    .as_ref()
                    .context("environment for pixel GI")?
                    .source,
                encoder,
            )?;
            ensure!(
                traced,
                "per-pixel RT GI requires nonempty traceable scene geometry"
            );
        }
        if let Some(r) = env.reflections.as_ref().filter(|_| !traced_reflections) {
            let u = SsrUniform {
                proj: jproj.to_cols_array_2d(),
                inv_proj: jproj.inverse().to_cols_array_2d(),
                reproject: (prev_view_proj * view.inverse()).to_cols_array_2d(),
                params: [
                    r.max_distance,
                    r.thickness,
                    r.steps as f32,
                    if t.prev_valid { 1. } else { 0. },
                ],
                screen: fu.screen,
                misc: [(self.frame_index % 64) as f32, cam.near, 0., 0.],
            };
            let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ssr"),
                contents: bytemuck::bytes_of(&u),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ssr"),
                layout: &self.ssr_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&t.pre_depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&t.normal),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&t.prev_hdr),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            });
            simple_pass(encoder, "ssr", &t.ssr, &self.ssr_pipe, &bind);
        }
        // The producer sees the existing normal attachment as a one-layer
        // array. Never bind a sampled view overlapping the writable resolve.
        if let Some(dst)=&t.screen_surface {
            let source=frame_bind_with(&t.pre_depth,&self.frame_buf,&self.light_bufs,&t.normal_read);
            simple_pass(encoder,"local irradiance + solar visibility",dst,&self.screen_surface_pipe,&source);
        }
        // Program draws that receive sun shadows sample them screen-space.
        if self.programs.needs_shadow_mask() {
            self.programs.bind_shadow_mask(&self.gpu, encoder, &self.frame_bgl, &frame_bind, t.pre_depth.texture().size())?;
        }
        // 4. Opaque + sky, with an HDR resolve when multisampling is enabled.
        if let Some((low,z))=&t.reduced_particles {
            let (fog,depth,_) = self.reduced_pipes.as_ref().expect("selected reduced mode");
            depth.encode(d,encoder,&t.pre_depth,z)?;
            let source=frame_bind_for(z);
            simple_pass(encoder,"write fog before reduced particles",low,fog,&source);
            let mut lp=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("far / middle / near world particles"),
                color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:low,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}})],
                depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:z,depth_ops:None,stencil_ops:None}),
                timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
            self.particles.draw_bucket_range(&mut lp,1);
        } else {self.particles.render_coverage_layer(d, encoder, &t.pre_depth);}
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("pbr opaque"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: t.msaa_color.as_ref().unwrap_or(&t.resolved),
                    resolve_target: (self.quality.samples > 1).then_some(&t.resolved),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(if self.photo_alpha { wgpu::Color::TRANSPARENT } else { wgpu::Color::BLACK }),
                        store: if self.quality.samples > 1 { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.msaa_depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &frame_bind, &[]);
            for &r in &geometry_draws {
                let (p, mat, double, alpha, pipelines) = get(r);
                let slot = usize::from(r.skinned) * 2 + usize::from(double);
                let write = r.raster.queue.is_none_or(|q| q.depth_write);
                let pipeline = if alpha == AlphaMode::Blend {
                    if write { &pipelines.depth_blend[slot] } else { &pipelines.geometry_blend[slot] }
                } else if !write {
                    &pipelines.geometry_no_write[slot]
                } else {
                    match (r.skinned, p.aux.is_some(), double) {
                        (false, false, false) => &pipelines.opaque,
                        (false, false, true) => &pipelines.opaque_double,
                        (false, true, false) => &pipelines.opaque_aux,
                        (false, true, true) => &pipelines.opaque_aux_double,
                        (true, false, false) => &pipelines.opaque_skin,
                        (true, false, true) => &pipelines.opaque_skin_double,
                        (true, true, false) => &pipelines.opaque_skin_aux,
                        (true, true, true) => &pipelines.opaque_skin_aux_double,
                    }
                };
                let aux_pipeline = p.aux.is_some() && alpha != AlphaMode::Blend && write;
                pass.set_pipeline(pipeline);
                if r.skinned {
                    pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                }
                if aux_pipeline {
                    pass.set_vertex_buffer(1 + u32::from(r.skinned), p.aux.as_ref().unwrap().slice(..));
                }
                pass.set_bind_group(1, mat, &[]);
                pass.set_bind_group(
                    2,
                    &self.object_bind,
                    &[(r.object as u64 * OBJECT_STRIDE) as u32],
                );
                pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                draw_prim!(pass, r, p, 0);
            }
            // Toon outlines: the opaque hull again, extruded, front faces culled.
            for r in &draws {
                let (p, mat, _, alpha, pipelines) = get(r);
                if alpha.transparent() || !r.casting.visible() || !outlined(r) {
                    continue;
                }
                pass.set_pipeline(if r.skinned { &pipelines.outline_skin } else { &pipelines.outline });
                if r.skinned {
                    pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                }
                pass.set_bind_group(1, mat, &[]);
                pass.set_bind_group(
                    2,
                    &self.object_bind,
                    &[(r.object as u64 * OBJECT_STRIDE) as u32],
                );
                pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                draw_prim!(pass, r, p, 0);
            }
            self.programs.draw(&mut pass, false,&frame_bind);
            if !self.programs.draw_sky(&mut pass,false) && env.show_sky {
                pass.set_pipeline(&self.sky);
                pass.set_bind_group(0, &frame_bind, &[]);
                pass.draw(0..3, 0..1);
            }
            // A surface readback must not mix translucent particle radiance into
            // albedo, world coordinates, or the measured shadow visibility.
            if hdr_probe::surface_channel(scene.time) == 0. && !hdr_probe::geometry_only(scene.time) {
                if reduced_edge.is_some(){self.particles.draw_bucket_range(&mut pass,0);}
                else {self.particles.draw(&mut pass);}
            }
        }
        if let (Some(edge),Some((low,z)))=(reduced_edge,&t.reduced_particles) {
            let (_,_,resolve)=self.reduced_pipes.as_ref().expect("selected reduced mode");
            let source=resolve.bind(d,low,&t.pre_depth,z,edge)?;
            let color=||Some(wgpu::RenderPassColorAttachment{view:&t.resolved,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}});
            {let mut rp=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("composite reduced fog and world effects"),color_attachments:&[color()],depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
                resolve.draw(&mut rp,&source);}
            {let mut rp=encoder.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("full resolution foreground effects"),color_attachments:&[color()],depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:&t.pre_depth,depth_ops:None,stencil_ops:None}),timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});
                self.particles.draw_bucket_range(&mut rp,2);}
        }
        // The native fog program supplies premultiplied HDR scatter from
        // the opaque depth attachment. Keep the ordinary draw buckets and
        // coverage path intact; do not enable reduced particle composition.
        if native_scene_fog && let Some(pipe)=&self.native_scene_fog_pipe {
            let source=frame_bind_for(&t.pre_depth);
            let mut pass=encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label:Some("native depth-resolved scene atmosphere"),
                color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:&t.resolved,depth_slice:None,resolve_target:None,
                    ops:wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}})],
                depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0,&source,&[]);
            pass.draw(0..3,0..1);
        }
        // 5. TAA resolve into the history ping-pong.
        let write = (self.frame_index % 2) as usize;
        let hdr_out: &wgpu::TextureView = if env.temporal_aa {
            let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("taa"),
                contents: bytemuck::cast_slice(&[
                    1. / canvas[0] as f32,
                    1. / canvas[1] as f32,
                    if t.history_valid { 1. } else { 0. },
                    0.1,
                ]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("taa"),
                layout: &self.taa_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&t.resolved),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&t.history[1 - write]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&t.velocity),
                    },
                ],
            });
            simple_pass(encoder, "taa", &t.history[write], &self.taa_pipe, &bind);
            &t.history[write]
        } else {
            &t.resolved
        };
        let hdr_out = if transparent_draws.is_empty() && lines.is_empty() && overlay_lines.is_empty() && !self.programs.has_transparent() {
            hdr_out
        } else {
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("copy opaque history"),
                layout: &self.step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.post_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(hdr_out),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            });
            simple_pass(
                encoder,
                "opaque HDR copy",
                &t.composite,
                &self.copy_hdr,
                &bind,
            );
            // Later blended world draws must still be fogged at *their own*
            // depth; the earlier half-resolution layer only covers opaque depth.
            let transparent_bind=reduced_edge.map(|_|{
                let mut f=fu;f.reduced_fog=[0.;4];
                let b=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("late-surface fog frame"),contents:bytemuck::bytes_of(&f),usage:wgpu::BufferUsages::UNIFORM});
                frame_bind_with(&t.pre_depth,&b,&self.light_bufs,&t.lighting_array)
            });
            let transparent_frame=transparent_bind.as_ref().unwrap_or(&frame_bind);
            self.programs.bind_scene(&self.gpu, encoder, hdr_out, &t.pre_depth, t.pre_depth.texture().size(),
                t.planar_color.as_ref().filter(|_|mirrored.is_some()), proj, cam.far);
            let depth_attachment = if let Some(writable) = &t.transparency_depth {
                let source = t.pre_depth.texture();
                encoder.copy_texture_to_texture(source.as_image_copy(), writable.texture().as_image_copy(), source.size());
                wgpu::RenderPassDepthStencilAttachment { view: writable,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }), stencil_ops: None }
            } else {
                wgpu::RenderPassDepthStencilAttachment { view: &t.pre_depth, depth_ops: None, stencil_ops: None }
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    multiview_mask: None,
                    label: Some("sorted HDR transparency"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        depth_slice: None,
                        view: &t.composite,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(depth_attachment),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_bind_group(0, transparent_frame, &[]);
                for r in transparent_draws {
                    let (p, mat, double, alpha, pipelines) = get(r);
                    let mode = match alpha {
                        AlphaMode::Blend => 0,
                        AlphaMode::Additive => 1,
                        AlphaMode::Premultiplied => 2,
                        AlphaMode::SoftAdditive => 3,
                        _ => unreachable!(),
                    };
                    let slot = usize::from(r.skinned) * 2 + usize::from(double);
                    let depth_write = r.raster.queue.is_some_and(|q| q.depth_write);
                    let aux = (depth_write && !r.skinned).then_some(p.aux.as_ref()).flatten();
                    let pipeline = if let Some(_) = aux {
                        &pipelines.late_depth_blend_aux[usize::from(double)]
                    } else if depth_write {
                        &pipelines.late_depth_blend[slot]
                    } else { &pipelines.transparent[mode * 4 + slot] };
                    pass.set_pipeline(pipeline);
                    if r.skinned {
                        pass.set_vertex_buffer(1, p.skin.as_ref().unwrap().slice(..));
                    } else if let Some(aux) = aux {
                        pass.set_vertex_buffer(1, aux.slice(..));
                    }
                    pass.set_bind_group(1, mat, &[]);
                    pass.set_bind_group(
                        2,
                        &self.object_bind,
                        &[(r.object as u64 * OBJECT_STRIDE) as u32],
                    );
                    pass.set_vertex_buffer(0, vertex_buffer(r, p).slice(..));
                    draw_prim!(pass, r, p, 0);
                }
                self.programs.draw(&mut pass, true,transparent_frame);
                // Lines after the blended stage: depth-tested, then overlays.
                for (list, overlay) in [(&lines, false), (&overlay_lines, true)] {
                    if list.is_empty() {
                        continue;
                    }
                    let buffer = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("world lines"),
                        contents: bytemuck::cast_slice(list),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                    pass.set_pipeline(&self.line_pipelines[usize::from(overlay)]);
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..list.len() as u32, 0..1);
                }
            }
            &t.composite
        };
        let warped=self.particles.encode_heat(d,encoder,hdr_out,&t.pre_depth)?;
        let hdr_out=warped.as_ref().unwrap_or(hdr_out);
        // 5b. Keep this frame's HDR color for next frame's reflections.
        let reflections = env.reflections.is_some();
        if reflections {
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("previous HDR copy"),
                layout: &self.step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.post_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(hdr_out),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            });
            simple_pass(
                encoder,
                "previous HDR copy",
                &t.prev_hdr,
                &self.copy_hdr,
                &bind,
            );
        }
        // 6. Bloom chain.
        let step = |src: &wgpu::TextureView, texel: [f32; 2], first: bool| {
            let ubuf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bloom step"),
                contents: bytemuck::cast_slice(&[
                    texel[0],
                    texel[1],
                    if first { 1. } else { 0. },
                    if env.glow.is_some() { 1. } else { 0. },
                    env.glow.map_or(0., |g| g.threshold),
                    env.glow.map_or(0., |g| g.knee),
                    env.glow.map_or(0., |g| g.clamp),
                    0.,
                ]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom step"),
                layout: &self.step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(src),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.linear),
                    },
                ],
            })
        };
        let scatter = env.glow.and_then(|g| g.scatter);
        let up = if scatter.is_some() { &self.bloom_mix } else { &self.bloom_up };
        let scatter = f64::from(scatter.unwrap_or(0.));
        let run = |enc: &mut wgpu::CommandEncoder,
                   dst: &wgpu::TextureView,
                   pipe: &wgpu::RenderPipeline,
                   bind: &wgpu::BindGroup,
                   load: wgpu::LoadOp<wgpu::Color>| {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("bloom"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: dst,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bind, &[]);
            pass.set_blend_constant(wgpu::Color { r: scatter, g: scatter, b: scatter, a: scatter });
            pass.draw(0..3, 0..1);
        };
        let mut src_size = canvas;
        let mut src = hdr_out;
        for (i, (dst, size)) in t.bloom.iter().enumerate() {
            let b = step(
                src,
                [1. / src_size[0] as f32, 1. / src_size[1] as f32],
                i == 0,
            );
            run(
                encoder,
                dst,
                &self.bloom_down,
                &b,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            );
            src = dst;
            src_size = *size;
        }
        for i in (1..t.bloom.len()).rev() {
            let (small, s) = &t.bloom[i];
            let b = step(small, [1. / s[0] as f32, 1. / s[1] as f32], false);
            run(
                encoder,
                &t.bloom[i - 1].0,
                up,
                &b,
                wgpu::LoadOp::Load,
            );
        }
        // 6b. Auto exposure: meter the HDR frame into the next state texture.
        if let Some(ae) = &env.auto_exposure {
            let x = &mut self.exposure;
            let dt = x.last_time.map_or(0., |t| (scene.time - t).clamp(0., 0.25));
            x.last_time = Some(scene.time);
            self.gpu.queue.write_buffer(
                &x.buf,
                0,
                bytemuck::cast_slice(&[
                    ae.min_log2,
                    ae.max_log2,
                    ae.speed_up,
                    ae.speed_down,
                    dt,
                    if x.valid { 1. } else { 0. },
                    0.,
                    0.,
                ]),
            );
            let (prev, next) = (x.current, 1 - x.current);
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("auto exposure"),
                layout: &x.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: x.buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(hdr_out),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&x.state[prev].1),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("auto exposure"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: &x.state[next].1,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&x.pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            x.current = next;
            // While virtual shadow pages are still missing (first frames) the
            // sun is unshadowed; do not let that seed the exposure history.
            x.valid = vsm_cfg.is_none() || self.vsm.cache.stats.resident > 0;
        } else {
            self.exposure.valid = false;
            self.exposure.last_time = None;
        }
        // Operate on this frame's composed/warped scene, not the previous HDR
        // reflection history. Add only the native RGB increment, before host optics.
        let hdr_out = if let Some(spec) = nd_glow {
            self.nd_title_glow.get_or_insert_with(|| crate::nd_title_glow::Passes::new(d))
                .encode(d, encoder, hdr_out, spec, nd_exposure)
        } else {
            self.nd_title_glow = None;
            hdr_out
        };
        // Optics operate on the scene, including transparent scene draws, not on
        // composited HUD. The thresholded bloom pyramid and exposure meter remain separate.
        let camera_hdr=if let Some(views)=t.dof_targets.as_ref(){
            let mut packed=[0f32;24];
            if let Some([focus,k,max_radius])=env.thin_lens {
                packed[0]=focus;
                packed[6]=k;
                packed[7]=max_radius.min(t.size[1] as f32 * 0.05);
            } else if let Some(opt)=dof {
                packed[..4].copy_from_slice(&opt.distances);
                packed[4..6].copy_from_slice(&opt.strengths);
                packed[12..21].copy_from_slice(&opt.kernel);
            }
            packed[8..12].copy_from_slice(&[proj.z_axis.z,proj.w_axis.z,proj.z_axis.w,proj.w_axis.w]);
            let ub=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("camera focus curve"),contents:bytemuck::cast_slice(&packed),usage:wgpu::BufferUsages::UNIFORM});
            for j in 0..views.len() {
                let source=if j==0 {hdr_out}else{&views[0]};
                let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("camera focus"),layout:&self.dof_bgl,entries:&[
                    wgpu::BindGroupEntry{binding:0,resource:ub.as_entire_binding()},
                    wgpu::BindGroupEntry{binding:1,resource:wgpu::BindingResource::TextureView(source)},
                    wgpu::BindGroupEntry{binding:2,resource:wgpu::BindingResource::TextureView(&t.pre_depth)},
                    wgpu::BindGroupEntry{binding:3,resource:wgpu::BindingResource::TextureView(hdr_out)},
                ]});
                run(encoder,&views[j],&self.dof_pipes[j],&bind,wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
            }
            &views[views.len()-1]
        } else {hdr_out};
        match env.smaa {
            Some(q) if self.smaa.as_ref().is_none_or(|s| s.size != canvas || s.quality != q) => {
                self.smaa = Some(smaa::Smaa::new(&self.gpu, self.output_format, canvas, q));
            }
            None => self.smaa = None,
            _ => {}
        }
        // One immutable byte table, not an HDR history or the authored 3D cube.
        let display = if nd_title_sdr {
            self.nd_title_sdr_lut.get_or_insert_with(||
                crate::nd_title_transfer::upload(d, &self.gpu.queue))
        } else {
            self.nd_title_sdr_lut = None;
            self.color_lut.as_ref().map_or(&t.bloom[0].0, |(_, _, view)| view)
        };
        // 7. Tonemap into the caller's target.
        let post_bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tonemap"),
            layout: &self.post_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.post_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(camera_hdr),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.linear),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&t.bloom[0].0),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        &self.exposure.state[self.exposure.current].1,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(display),
                },
            ],
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                multiview_mask: None,
                label: Some("tonemap"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    depth_slice: None,
                    view: self.smaa.as_ref().map_or(target, |s| &s.color),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if self.smaa.is_none() { pass.set_viewport(vp[0], vp[1], vp[2], vp[3], 0., 1.); }
            pass.set_pipeline(&self.tonemap);
            pass.set_bind_group(0, &post_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        if let Some(smaa) = &self.smaa {
            smaa.encode(encoder, target, vp);
        }
        if hdr_probe::enabled() {
            let normal_layer=2+u32::from(env.planar_reflection.is_some())+u32::from(pattern.is_some());
            let mut views=vec![("scene",hdr_out,0),("opaque",&t.resolved,0),("bloom",&t.bloom[0].0,0),("meter",&self.exposure.state[self.exposure.current].1,0),("final",target,0),("pre-normal",&t.normal,normal_layer)];
            if let Some(light)=&t.screen_surface{views.push(("surface-diffuse-sun",light,normal_layer+1));}
            if let Some(field)=self.particles.heat_probe(){views.push(("effect-heat-field",field,0));}
            if let Some((low,z))=&t.reduced_particles{views.push(("fog-particles-rgba",low,0));views.push(("particle-half-depth",z,0));}
            hdr_probe::record(d,encoder,scene.time,&views);
        }
        // History for the next frame.
        self.targets.as_mut().unwrap().history_valid = env.temporal_aa;
        self.targets.as_mut().unwrap().prev_valid = reflections;
        for (slot, want, _) in captures {
            self.probes.slots[slot] = Some(want);
        }
        self.vsm.copied = vsm_marked;
        self.prev_view_proj = Some(view_proj_nojitter);
        self.prev_models = next_prev_models;
        self.prev_palettes = next_prev_palettes;
        Ok(())
    }
}

/// A simple physically plausible sky gradient + ground for scenes without an HDR.
fn procedural_sky(w: u32, h: u32) -> cpu::HdrImage {
    let mut rgb = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let theta = (y as f32 + 0.5) / h as f32 * std::f32::consts::PI;
        let up = theta.cos();
        for _ in 0..w {
            let c = if up >= 0. {
                let t = up.powf(0.5);
                Vec3::new(0.9, 1.0, 1.1).lerp(Vec3::new(0.25, 0.45, 0.95), t) * 1.2
            } else {
                Vec3::new(0.25, 0.22, 0.2) * (1. + up * 0.5)
            };
            rgb.push(c.to_array());
        }
    }
    cpu::HdrImage {
        width: w,
        height: h,
        rgb,
    }
}

/// Project an equirectangular image onto SH9 and fold in the clamped-cosine
/// convolution and basis constants, so the shader evaluates irradiance with
/// plain polynomials (Ramamoorthi & Hanrahan 2001).
fn project_sh9(level: &(u32, u32, Vec<[f32; 3]>)) -> [[f32; 4]; 9] {
    let (w, h, px) = level;
    let mut c = [[0f64; 3]; 9];
    let pi = std::f64::consts::PI;
    for y in 0..*h {
        let theta = (y as f64 + 0.5) / *h as f64 * pi;
        let d_omega = (2. * pi / *w as f64) * (pi / *h as f64) * theta.sin();
        for x in 0..*w {
            let phi = ((x as f64 + 0.5) / *w as f64 - 0.5) * 2. * pi;
            let (dx, dy, dz) = (
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            );
            let basis = [
                1.,
                dy,
                dz,
                dx,
                dx * dy,
                dy * dz,
                3. * dz * dz - 1.,
                dx * dz,
                dx * dx - dy * dy,
            ];
            let p = px[(y * w + x) as usize];
            for (i, b) in basis.iter().enumerate() {
                for k in 0..3 {
                    c[i][k] += p[k] as f64 * b * d_omega;
                }
            }
        }
    }
    // K_lm^2 * A_l: projection uses the polynomial basis, so multiply by the
    // squared normalization once here.
    let k = [
        0.282095f64,
        0.488603,
        0.488603,
        0.488603,
        1.092548,
        1.092548,
        0.315392,
        1.092548,
        0.546274,
    ];
    let a = [
        pi,
        2. * pi / 3.,
        2. * pi / 3.,
        2. * pi / 3.,
        pi / 4.,
        pi / 4.,
        pi / 4.,
        pi / 4.,
        pi / 4.,
    ];
    let mut out = [[0f32; 4]; 9];
    for i in 0..9 {
        for ch in 0..3 {
            out[i][ch] = (c[i][ch] * k[i] * k[i] * a[i]) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a real wgpu adapter; execute explicitly"]
    fn lazy_shadow_atlas_promotes_and_preserves_rendered_and_cached_pages() {
        use crysirror_core::service::InputFrame;
        use crysirror_runtime::Runtime;
        use serde_json::json;
        let gpu = Arc::new(
            pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap(),
        );
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let size = [320, 180];
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p = json!({"schema":2,"name":"atlas","content_revision":"1","canvas":size,"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"atlas","systems":{"entities":[
                {"id":1,"name":"ground","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[200,0.1,200]},"color":[200,200,200,255]},
                {"id":2,"name":"blocker","geometry":{"kind":"cube"},"transform":{"translation":[0,1,0],"scale":[3,2,3]},"color":[200,200,200,255]},
                {"id":3,"name":"lamp","transform":{"translation":[0,5,0],"rotation_degrees":[-90,0,0]},
                 "light":{"shape":{"kind":"point"},"intensity":20,"range":8,"shadows":false}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,8,30],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":40,"near":0.1,"far":500}},
            {"op":"set_environment","environment":{"sun":{"direction":[0.6,-1,0],"intensity":3,"shadows":false},"intensity":0.2,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","shadow_distance":10,"show_sky":false}}
        ]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut scene = rt.render_pbr().unwrap().unwrap();
        let quality = crysirror_scene::view::RasterQuality { samples: 1, shadow_map_size: 1024, anisotropy: 1 };
        scene.environment.raster_quality = Some(quality);
        assert_eq!(scene.lights.len(), 1);

        let run = |rt: &mut Runtime, lazy, local_first| {
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let mut renderer = crate::Renderer::new(gpu.clone(), format);
            renderer.pbr = Some(PbrRenderer::new_with_shadow_policy(gpu.clone(), format, quality, lazy).unwrap());
            let mut history = Vec::new();
            let (w, h) = (crate::lights::SHADOW_ATLAS_WIDTH, crate::lights::SHADOW_ATLAS);
            let mut pinned = None;
            let mut total_rendered = 0;
            let phases = if local_first {
                [(false,false),(true,false),(false,false),(false,true),(false,true)]
            } else {
                [(false,false),(false,true),(false,true),(false,false),(true,false)]
            };
            for (i, (local, virtual_sun)) in phases.into_iter().enumerate() {
                let mut next = scene.clone();
                next.lights[0].shadows = local;
                next.environment.sun.as_mut().unwrap().shadows = virtual_sun;
                next.environment.virtual_shadows = virtual_sun.then_some(
                    crysirror_scene::view::VirtualShadows { texel_size: 0.02, levels: 10 },
                );
                renderer.set_pbr_scene(Some(next)).unwrap();
                let rgba = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
                let pbr = renderer.pbr().unwrap();
                let atlas = &pbr.local_shadows;
                assert_eq!(atlas.view.texture(), &atlas.texture);
                assert_eq!(
                    (atlas.texture.width(), atlas.texture.height()),
                    if lazy && i == 0 { (1,1) } else { (w,h) },
                );
                if i >= 1 {
                    let original = pinned.get_or_insert_with(|| atlas.texture.clone());
                    assert_eq!(&atlas.texture, original);
                }
                assert_eq!(pbr.local_shadow_stats().1, usize::from(local));
                let stats = pbr.vsm_stats();
                if virtual_sun {
                    assert!(stats.resident > 0 && stats.dropped == 0, "{stats:?}");
                    if i > 0 && phases[i-1].1 {
                        assert_eq!(stats.rendered, 0, "cached physical pages must survive");
                        assert_eq!(stats.total_rendered, total_rendered);
                        assert_eq!(history.last(), Some(&rgba));
                    } else {
                        // Offscreen capture can warm through more than one pass.
                        // Its final pass may already reuse the newly drawn pages.
                        assert!(stats.total_rendered > total_rendered, "{stats:?}");
                    }
                }
                total_rendered = stats.total_rendered;
                history.push(rgba);
            }
            history
        };
        for local_first in [true, false] {
            let eager = run(&mut rt, false, local_first);
            let lazy = run(&mut rt, true, local_first);
            for (i, (a,b)) in eager.iter().zip(&lazy).enumerate() {
                assert!(a == b, "image mismatch at phase {i}, local first {local_first}");
            }
            assert!(eager[0] != eager[1], "positive shadow sample must change the image");
        }
    }

    #[test]
    #[ignore = "requires a native adapter with 4× MSAA; compare captures across the two policies"]
    fn transient_raster_attachments_preserve_main_and_planar_resolves() {
        use crysirror_core::service::InputFrame;
        use crysirror_runtime::Runtime;
        let reference = std::env::var_os("CRYSIRROR_RASTER_TEST_CAPTURES").map(std::path::PathBuf::from);
        let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
        let supports_transient = gpu.adapter.get_info().transient_saves_memory == Some(true);
        let transient = supports_transient && std::env::var_os("CRYSIRROR_WGPU_TRANSIENT_RASTER_TARGETS")
            .as_deref() == Some(std::ffi::OsStr::new("1"));
        let shot = |env: serde_json::Value, samples: u32| {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            std::fs::create_dir_all(dir.join("assets")).unwrap();
            let p = serde_json::json!({"schema":2,"name":"ssr","content_revision":"1","canvas":[160,90],"assets":"assets",
                "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"ssr","systems":{"entities":[
                    {"id":1,"name":"mirror","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,-10],"scale":[40,0.1,40]},
                     "material":{"base_color_factor":[1,1,1,1],"alpha_mode":"blend","double_sided":true,"effect":{"kind":"planar_water","brightness":1.0,"exponent":1.0,"clamp":[0.0,1.0],"incidence":[0.98,0.98]}}},
                    {"id":2,"name":"red","geometry":{"kind":"cube"},"transform":{"translation":[0,1,-6],"scale":[2,2,0.5]},
                     "material":{"base_color_factor":[1,0,0,1],"unlit":true}}]}}]});
            std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
            let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
            let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
                {"op":"set_camera","camera":{"eye":[0,1,0],"target":[0,0.6,-10],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":200}},
                {"op":"set_environment","environment":&env}]})).unwrap();
            rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
            rt.tick(0, InputFrame::default()).unwrap();
            let mut renderer = crate::Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
            renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
            let rgba = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
            let pbr = renderer.pbr().unwrap();
            // Unsupported original sample counts are not evidence about 4×.
            assert_eq!(pbr.quality.samples, samples);
            let t = pbr.targets.as_ref().unwrap();
            let policy = |v: &wgpu::TextureView| v.texture().usage().contains(wgpu::TextureUsages::TRANSIENT_ATTACHMENT);
            assert_eq!(policy(&t.msaa_depth), transient);
            assert_eq!(t.msaa_color.as_ref().map(policy), (samples > 1).then_some(transient));
            assert!(!policy(&t.resolved));
            assert_eq!(t.planar_color.as_ref().map(policy), env.get("planar_reflection").map(|_| false));
            rgba
        };
        for samples in [1, 4] {
            let base = serde_json::json!({"sun":{"direction":[0.2,-1,0.3],"intensity":0,"shadows":false},"intensity":1,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","raster_quality":{"samples":samples}});
            let mut with = base.clone();
            with["planar_reflection"] = serde_json::json!([0,1,0,0]);
            let off = shot(base, samples);
            let on = shot(with, samples);
            let red = |p: [u8; 4]| p[0] > 128 && i32::from(p[0]) > i32::from(p[1]) + 75 && i32::from(p[0]) > i32::from(p[2]) + 75;
            let n = (51..85).flat_map(|y| (25..135).map(move |x| (x,y)))
                .filter(|(x,y)| red(on.get_pixel(*x,*y).0) && !red(off.get_pixel(*x,*y).0)).count();
            assert!(n > 15, "planar receiver has only {n} newly reflected red pixels");
            if let Some(dir) = &reference {
                off.save(dir.join(format!("{samples}-main.png"))).unwrap();
                on.save(dir.join(format!("{samples}-planar.png"))).unwrap();
            }
        }
        eprintln!("adapter transient_saves_memory={supports_transient}, enabled={transient}");
    }

    #[test]
    fn sh9_of_constant_environment_gives_pi_times_radiance() {
        // Irradiance of a uniform radiance L is pi * L for every normal.
        let px = vec![[2.0f32, 1.0, 0.5]; 64 * 32];
        let sh = project_sh9(&(64, 32, px));
        assert!(
            (sh[0][0] - 2.0 * std::f32::consts::PI).abs() < 0.02,
            "{:?}",
            sh[0]
        );
        for band in &sh[1..] {
            assert!(band[0].abs() < 0.02);
        }
    }
}

/// The shader's fog model selector (`FogModel` order).
fn fog_model(f: &crysirror_scene::view::Fog) -> f32 {
    match f.model {
        crysirror_scene::view::FogModel::Exponential => 0.,
        crysirror_scene::view::FogModel::Gaussian => 1.,
        crysirror_scene::view::FogModel::GaussianViewDepth => 3.,
        crysirror_scene::view::FogModel::Smoothstep => 2.,
        crysirror_scene::view::FogModel::LinearViewDepth => 4.,
        crysirror_scene::view::FogModel::ExponentialViewDepth => 5.,
    }
}
