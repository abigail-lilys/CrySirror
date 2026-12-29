// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. https://mozilla.org/MPL/2.0/.
//! Isolated engine subtree rendering. Uses the same renderer for both inputs;
//! child opacity is applied before the crossfade, never independently faded.
use super::*;
use wgpu::util::DeviceExt;
#[path = "composite_filter.rs"]
mod filter;
#[path = "snapshot_key.rs"]
mod snapshot_key;
use crysirror_scene::layer::SubtreeTransitionEffect;
struct Snapshot {
    before: wgpu::TextureView,
    after: wgpu::TextureView,
    _a: wgpu::Texture,
    _b: wgpu::Texture,
}

/// Ordinary crossfades sample only the old image at progress zero. Draws
/// with persistent outputs or temporal state must still run at that point.
fn can_defer_input(p: &Primitive) -> bool {
    p.target.is_none() && p.output.is_none() && p.puppet.is_none() && p.composite.is_none()
        && p.coverage == crysirror_scene::layer::coverage::Operation::None
        && matches!(p.paint, Paint::Solid { .. } | Paint::Image { .. } | Paint::Text { .. }
            | Paint::GlyphRun { .. } | Paint::Snapshot { .. } | Paint::ProjectedMesh { .. })
}

fn prefetch_input(assets: &mut Assets, primitives: &[Primitive]) -> Result<()> {
    let mut images = BTreeSet::new();
    for p in primitives {
        match &p.paint {
            Paint::Image { asset, .. } => { images.insert((p.owner, asset.as_str())); }
            Paint::ProjectedMesh { frame, .. } => {
                images.extend(frame.parts.iter().filter_map(|part|
                    part.texture.as_deref().map(|path| (p.owner, path))));
            }
            _ => {}
        }
    }
    for (owner, path) in images {
        if !assets.prefetch_image(ClientId(owner), path)? { break; }
    }
    Ok(())
}

pub(super) struct CompositePipeline {
    extended: std::sync::atomic::AtomicBool,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

pub(super) struct Compositor {
    renderer: Box<Renderer>,
    filter: Option<filter::Filter>,
    snapshots: BTreeMap<(String, u64, [u32; 2]), Snapshot>,
}
impl CompositePipeline {
    pub(super) fn new(d: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("subtree crossfade"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // Rule image of a universal wipe (1x1 white when unused).
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("isolated crossfade"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::COMPOSITE.into()),
        });
        let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("subtree crossfade"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("subtree crossfade"),
            layout: Some(&pl),
            cache: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
        });
        Self {
            layout, pipeline,
            extended: std::sync::atomic::AtomicBool::new(!cfg!(any(target_os = "vita", target_os = "horizon"))),
        }
    }
}

impl Compositor {
    fn new(parent: &Renderer) -> Self {
        Self {
            renderer: Box::new(Renderer::with_draw_pipelines(
                parent.gpu.clone(), parent.format, parent.draw_pipelines.clone(), false,
            )),
            filter: None,
            snapshots: BTreeMap::new(),
        }
    }
}
impl Renderer {
    /// Require a native library match for the complete composite module
    /// before enabling modes absent from older console packages.
    pub fn prepare_native_transitions(
        &mut self, resolve: impl FnOnce(&str) -> std::result::Result<(), String>,
    ) -> std::result::Result<(), String> {
        resolve(crysirror_shaders::wgsl::COMPOSITE)?;
        self.draw_pipelines.composite.extended.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// A capture can sample the parent's already uploaded immutable image or
    /// snapshot with the same device layouts. Lend the handles only during
    /// this draw. Both caches keep their conservative per-texture budgets.
    fn render_subtree_input(
        &self, child: &mut Renderer, assets: &mut Assets, primitives: &[Primitive],
        view: &wgpu::TextureView, canvas: [u32; 2],
    ) -> Result<()> {
        let mut keys = BTreeSet::new();
        for p in primitives {
            if p.target.is_some() || p.output.is_some() || p.composite.is_some() || p.puppet.is_some() {
                continue;
            }
            match &p.paint {
                Paint::Snapshot { size, layers } => {
                    keys.insert(Self::snapshot_key(assets, p.owner, *size, layers)?);
                }
                Paint::Image { asset, .. } if !asset.starts_with("__crysirror_composite/") => {
                    keys.insert(Self::image_key(assets, p.owner, asset)?);
                    keys.insert(Self::sampled_image_key(assets, p.owner, asset, p.sampling)?);
                }
                _ => {}
            }
        }
        child.set_engine_frame(primitives.to_vec())?;
        keys.retain(|key| {
            if child.textures.contains_key(key) { return false; }
            if let Some(texture) = self.textures.get(key) {
                child.textures.insert(key.clone(), texture.clone());
                return true;
            }
            false
        });
        let result = child.render(&SceneState::default(), assets, RenderTarget { view, size: canvas }, canvas, [0; 4]);
        for key in keys { child.textures.remove(&key); }
        result
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn texture_readback_reader(
        &self, texture: wgpu::Texture, size: [u32;2],
    ) -> std::sync::Arc<dyn crysirror_core::service::AssetReader> {
        std::sync::Arc::new(SnapshotReadback {
            gpu:self.gpu.clone(), texture, size, pixels:std::sync::OnceLock::new(),
        })
    }
    fn transition_inputs_ready(
        &mut self,
        assets: &mut Assets,
        inputs: &[crysirror_scene::layer::Primitive],
    ) -> Result<bool> {
        let mut ready = true;
        for primitive in inputs {
            if let Some(composite) = &primitive.composite {
                ready &= self.transition_inputs_ready(assets, &composite.before)?;
                ready &= self.transition_inputs_ready(assets, &composite.after)?;
                continue;
            }
            match &primitive.paint {
                Paint::Image { asset, .. } => {
                    let key = Self::sampled_image_key(
                        assets,
                        primitive.owner,
                        asset,
                        primitive.sampling,
                    )?;
                    ready &= self.ensure_sampled_image(
                        assets,
                        primitive.owner,
                        asset,
                        &key,
                        primitive.sampling,
                    )?;
                }
                Paint::Snapshot { size, layers } => {
                    let key = Self::snapshot_key(assets, primitive.owner, *size, layers)?;
                    ready &= self.textures.contains_key(&key);
                }
                _ => {}
            }
            if let Some(filter) = &primitive.filter {
                for asset in filter
                    .mask
                    .as_ref()
                    .map(|m| m.asset.as_str())
                    .into_iter()
                    .chain(filter.tone_curve.as_ref().map(|m| m.asset.as_str()))
                {
                    let key = Self::image_key(assets, primitive.owner, asset)?;
                    ready &= self.ensure_image(assets, primitive.owner, asset, &key)?;
                }
            }
        }
        Ok(ready)
    }
    /// Advance only work with temporal state before the presentation fence.
    /// A live crossfade is composed by the normal draw. Re-extracting and
    /// preparing it here as well can redraw an entire gallery on every
    /// intermediate script or image-loading step.
    pub fn advance_layer_histories(
        &mut self, assets: &mut Assets, layers: &crysirror_scene::layer::LayerSystem, canvas: [u32; 2],
    ) -> Result<()> {
        let mut needed = self.histories.active();
        if !needed {
            for (owner, id, serial) in layers.frozen_subtree_inputs() {
                let key = Self::image_key(assets, owner, &format!("__crysirror_composite/{id}"))?;
                if !self.compositor.as_ref().is_some_and(|c| c.snapshots.contains_key(&(key, serial, canvas))) {
                    needed = true;
                    break;
                }
            }
        }
        if needed {
            self.advance_frame_histories(assets, layers.frame(canvas)?, canvas)?;
        }
        Ok(())
    }

    pub(super) fn prepare_composites(
        &mut self,
        assets: &mut Assets,
        canvas: [u32; 2],
    ) -> Result<()> {
        self.retire_unused_textures(assets)?;
        let composites: Vec<_> = self
            .engine_frame
            .iter()
            .filter_map(|p| p.composite.as_ref().map(|f| (p.owner, p.id, f.clone())))
            .collect();
        if composites.is_empty() {
            if let Some(compositor) = self.compositor.as_mut() {
                compositor.snapshots.clear();
            }
            if !self
                .engine_frame
                .iter()
                .any(|p| matches!(p.paint, Paint::Snapshot { .. }))
            {
                self.compositor = None;
            }
            return Ok(());
        }
        ensure!(composites.len() <= 8, "subtree composition limit");
        let bytes_per_pixel = self
            .format
            .block_copy_size(None)
            .context("unsupported composite format")? as u64;
        let pixel_count = u64::from(canvas[0]) * u64::from(canvas[1]);
        ensure!(
            canvas
                .iter()
                .all(|n| *n > 0 && *n <= self.gpu.device.limits().max_texture_dimension_2d),
            "composite canvas exceeds device dimensions"
        );
        // All retained products, two isolated inputs and the child renderer's
        // depth target share one explicit working-set budget.
        let effect_bytes: u64 = composites
            .iter()
            .map(|(_, _, frame)| match frame.effect.as_ref() {
                Some((SubtreeTransitionEffect::Blur { dynamic, .. }, _)) => {
                    32 + if !dynamic { 2 * bytes_per_pixel } else { 0 }
                }
                Some((SubtreeTransitionEffect::Dim { .. }, _)) => 24,
                Some((SubtreeTransitionEffect::Glitch { .. }, _)) => 0,
                Some((SubtreeTransitionEffect::ZoomFade { .. } | SubtreeTransitionEffect::Scroll { .. }, _)) => 0,
                Some((SubtreeTransitionEffect::Scanline { .. }, _)) => 0,
                None => 0,
            })
            .sum();
        let work_bytes =
            pixel_count * (bytes_per_pixel * (composites.len() as u64 + 2) + 4 + effect_bytes);
        ensure!(
            work_bytes <= 128 * 1024 * 1024,
            "composite working set exceeds 128 MiB"
        );
        let mut c = self
            .compositor
            .take()
            .unwrap_or_else(|| Compositor::new(self));
        if composites.iter().any(|(_, _, frame)| {
            matches!(
                frame.effect.as_ref(),
                Some((
                    SubtreeTransitionEffect::Blur { .. } | SubtreeTransitionEffect::Dim { .. },
                    _
                ))
            )
        }) && c.filter.is_none()
        {
            for format in [wgpu::TextureFormat::Rgba32Float, filter::product_format(&self.gpu)] {
                let usages = self
                    .gpu
                    .adapter
                    .get_texture_format_features(format)
                    .allowed_usages;
                ensure!(
                    usages.contains(
                        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING
                    ),
                    "GPU lacks storage/sample support for subtree filter {format:?}"
                );
            }
            let limits = self.gpu.device.limits();
            ensure!(
                limits.max_compute_workgroup_size_x >= 64
                    && limits.max_compute_invocations_per_workgroup >= 64
                    && limits.max_compute_workgroup_storage_size >= 5120,
                "GPU lacks bounded transition filter workgroup limits"
            );
            c.filter = Some(filter::Filter::new(&self.gpu));
        }
        let desired_snapshots: std::collections::BTreeSet<_> = composites
            .iter()
            .filter_map(|(owner, id, frame)| {
                matches!(
                    frame.effect.as_ref(),
                    Some((SubtreeTransitionEffect::Blur { dynamic: false, .. }, _))
                )
                .then(|| {
                    Self::image_key(assets, *owner, &format!("__crysirror_composite/{id}"))
                        .map(|key| (key, frame.serial, canvas))
                })
            })
            .collect::<Result<_>>()?;
        c.snapshots.retain(|key, _| desired_snapshots.contains(key));
        let result = (|| {
            let mut products = BTreeMap::new();
            let mut active_snapshots = std::collections::BTreeSet::new();
            for (owner, id, frame) in composites {
                ensure!(
                    frame.progress.is_finite() && (0.0..=1.0).contains(&frame.progress),
                    "invalid composite progress"
                );
                // Nested composites (an inner crossfade inside this one's
                // inputs) are prepared by the child renderer's own compositor.
                ensure!(
                    frame
                        .before
                        .iter()
                        .chain(&frame.after)
                        .all(|p| p.owner == owner),
                    "foreign-client compositor input"
                );
                // The rule image is an ordinary immutable image texture.
                // Until an asynchronously decoded rule is ready the wipe has
                // not visibly started: show the before input.
                let mut rule_ready = false;
                let mut rule_key = "solid:white".to_string();
                if let Some((r, _)) = &frame.rule {
                    let key = Self::image_key(assets, owner, &r.asset)?;
                    if self.ensure_image(assets, owner, &r.asset, &key)? {
                        rule_key = key;
                        rule_ready = true;
                    }
                }
                if rule_key == "solid:white" && !self.textures.contains_key("solid:white") {
                    self.upload("solid:white".into(), 1, 1, &[255; 4])?;
                }
                let asset = format!("__crysirror_composite/{id}");
                ensure!(
                    assets.surface(ClientId(owner), &asset).is_none(),
                    "composite name collides with a dynamic surface"
                );
                // Match prepare's ordinary Paint::Image cache namespace.
                let key = Self::image_key(assets, owner, &asset)?;
                ensure!(!products.contains_key(&key), "duplicate composite product");
                //The child still owns the preceding isolated input's cache.
                //Admit this input pair only after removing those dead keys,
                //rather than counting both generations before render.prepare.
                let mut child_frame = frame.before.clone();
                child_frame.extend(frame.after.iter().cloned());
                c.renderer.set_engine_frame(child_frame)?;
                c.renderer.scene_texture_keys.clear();
                c.renderer.retire_unused_textures(assets)?;
                let (cached, child_cached) =
                    self.trim_isolated_snapshot_caches(&mut c.renderer, work_bytes);
                ensure!(
                    cached + child_cached + work_bytes <= 256 * 1024 * 1024,
                    "composite and texture caches exceed 256 MiB"
                );
                let texture = |label| {
                    self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: canvas[0],
                            height: canvas[1],
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: self.format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                };
                let snapshot_key = (key.clone(), frame.serial, canvas);
                let static_input = matches!(
                    frame.effect.as_ref(),
                    Some((SubtreeTransitionEffect::Blur { dynamic: false, .. }, _))
                );
                let retained = static_input
                    .then(|| c.snapshots.get(&snapshot_key))
                    .flatten();
                let a = retained
                    .map(|snapshot| snapshot._a.clone())
                    .unwrap_or_else(|| texture("subtree before"));
                let defer_after = frame.effect.is_none() && frame.progress == 0.
                    && frame.after.iter().all(can_defer_input);
                let b = if defer_after {
                    // Decode future input while the old image is still visible.
                    // Publishing its GPU pixels still follows the visible draw.
                    prefetch_input(assets, &frame.after)?;
                    a.clone()
                } else {
                    retained.map(|snapshot| snapshot._b.clone())
                        .unwrap_or_else(|| texture("subtree after"))
                };
                let output = texture("subtree crossfade product");
                let av = a.create_view(&Default::default());
                let bv = b.create_view(&Default::default());
                let view = output.create_view(&Default::default());

                if static_input {
                    active_snapshots.insert(snapshot_key.clone());
                }
                let inputs_ready = if static_input && !c.snapshots.contains_key(&snapshot_key) {
                    c.renderer.transition_inputs_ready(assets, &frame.before)?
                        && c.renderer.transition_inputs_ready(assets, &frame.after)?
                } else {
                    true
                };
                let capture_inputs = !static_input || !c.snapshots.contains_key(&snapshot_key);
                if capture_inputs {
                    self.render_subtree_input(&mut c.renderer, assets, &frame.before, &av, canvas)?;
                    if defer_after {
                        // Validate the later input now; only its invisible
                        // raster work is deferred until the blend advances.
                        c.renderer.set_engine_frame(frame.after.clone())?;
                    } else {
                        self.render_subtree_input(&mut c.renderer, assets, &frame.after, &bv, canvas)?;
                    }
                }
                if static_input && capture_inputs && inputs_ready {
                    c.snapshots.insert(
                        snapshot_key.clone(),
                        Snapshot {
                            before: av.clone(),
                            after: bv.clone(),
                            _a: a.clone(),
                            _b: b.clone(),
                        },
                    );
                }
                let (mut input_a, mut input_b) =
                    if static_input && c.snapshots.contains_key(&snapshot_key) {
                        let snapshot = &c.snapshots[&snapshot_key];
                        (snapshot.before.clone(), snapshot.after.clone())
                    } else {
                        (av.clone(), bv.clone())
                    };
                let mut _processed_inputs = Vec::new();
                let mut _processed_rule = Vec::new();
                let mut rule_view = self.textures[&rule_key].view.clone();
                let mut mode = if frame.rule.is_some() && rule_ready {
                    1.
                } else {
                    0.
                };
                let mut progress = frame.progress;
                let mut phase = 0.;
                let mut effect_parameter = None;
                let mut _glitch_table = None;
                let mut _scanline_table = None;
                if let Some((effect, rect)) = &frame.effect {
                    effect.validate()?;
                    progress = effect.progress(frame.timing[0], frame.timing[1]) as f32;
                    match effect {
                        SubtreeTransitionEffect::Blur { .. } => {
                            let (before, after) = effect.radii(frame.timing[0], frame.timing[1]);
                            _processed_inputs = c.filter.as_ref().unwrap().process(
                                &self.gpu,
                                &[(&input_a, before), (&input_b, after)],
                                canvas,
                                *rect,
                                false,
                                false,
                            );
                            input_a = _processed_inputs[0].view.clone();
                            input_b = _processed_inputs[1].view.clone();
                            mode = 2.;
                        }
                        SubtreeTransitionEffect::Dim {
                            rule,
                            blur,
                            negative,
                            ..
                        } if rule_ready => {
                            _processed_rule = c.filter.as_ref().unwrap().process(
                                &self.gpu,
                                &[(&rule_view, *blur)],
                                canvas,
                                *rect,
                                true,
                                *negative,
                            );
                            rule_view = _processed_rule[0].view.clone();
                            mode = 3.;
                            phase = (effect.progress(frame.timing[0], frame.timing[1])
                                * (255. + f64::from(rule.vague)))
                            .floor() as f32;
                        }
                        SubtreeTransitionEffect::Dim { .. } => {}
                        SubtreeTransitionEffect::Glitch { .. } => {
                            let size = [rect[2].max(1.) as u32, rect[3].max(1.) as u32];
                            let glitch = effect
                                .glitch_frame(frame.timing[0], frame.timing[1], size)
                                .context("glitch frame")?;
                            let table = self.glitch_table(&glitch, size)?;
                            rule_view = table.create_view(&Default::default());
                            _glitch_table = Some(table);
                            mode = 4.;
                            phase = glitch.field.block() as f32;
                            effect_parameter = Some(glitch.tint.map_or(-1., |[r, g, b]| {
                                (u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)) as f32
                            }));
                        }
                        SubtreeTransitionEffect::Scroll { from, stationary } => {
                            use crysirror_scene::layer::{ScrollEdge, ScrollInput};
                            ensure!(
                                self.draw_pipelines.composite.extended.load(std::sync::atomic::Ordering::Acquire),
                                "scroll requires an updated native composite shader"
                            );
                            let (edge, extent) = match from {
                                ScrollEdge::Left => (0, rect[2]),
                                ScrollEdge::Top => (1, rect[3]),
                                ScrollEdge::Right => (2, rect[2]),
                                ScrollEdge::Bottom => (3, rect[3]),
                            };
                            let fixed = match stationary {
                                None => 0,
                                Some(ScrollInput::Outgoing) => 1,
                                Some(ScrollInput::Incoming) => 2,
                            };
                            let [elapsed, duration] = frame.timing;
                            let length = extent.max(1.).round() as u32;
                            phase = (u128::from(length) * u128::from(elapsed.min(duration))
                                / u128::from(duration.max(1))) as f32;
                            effect_parameter = Some((edge + 4 * fixed) as f32);
                            mode = 6.;
                        }
                        SubtreeTransitionEffect::Scanline { .. } => {
                            ensure!(
                                self.draw_pipelines.composite.extended.load(std::sync::atomic::Ordering::Acquire),
                                "scanline transitions require an updated native composite shader"
                            );
                            let size = [rect[2].max(1.).round() as u32, rect[3].max(1.).round() as u32];
                            let table = effect
                                .scanline_frame(frame.timing[0], frame.timing[1], size)
                                .context("scanline frame")??;
                            let texture = self.scanline_table(&table)?;
                            rule_view = texture.create_view(&Default::default());
                            _scanline_table = Some(texture);
                            mode = 7.;
                            progress = 1.;
                        }
                        SubtreeTransitionEffect::ZoomFade { .. } => {
                            ensure!(
                                self.draw_pipelines.composite.extended.load(std::sync::atomic::Ordering::Acquire),
                                "zoom fade requires an updated native composite shader"
                            );
                            let (step, [before, after]) = effect
                                .zoom_sample(frame.timing[0], frame.timing[1])
                                .context("zoom fade frame")?;
                            mode = 5.;
                            progress = f32::from(step) / 255.;
                            effect_parameter = Some(before);
                            phase = after;
                        }
                    }
                }
                let uniform =
                    self.gpu
                        .device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("crossfade progress"),
                            contents: bytemuck::cast_slice(&{
                                let (mut vague, _, mut rect) = match &frame.rule {
                                    Some((r, rect)) if rule_ready => (r.vague as f32, 1., *rect),
                                    _ => (0., 0., [0., 0., 1., 1.]),
                                };
                                if let Some(parameter) = effect_parameter {
                                    vague = parameter;
                                }
                                if let Some((_, effect_rect)) = &frame.effect {
                                    rect = *effect_rect;
                                }
                                let pending =
                                    (frame.rule.is_some() && !rule_ready) || !inputs_ready;
                                [
                                    if pending { 0. } else { progress.clamp(0., 1.) },
                                    vague,
                                    mode,
                                    phase,
                                    rect[0],
                                    rect[1],
                                    rect[2].max(1.),
                                    rect[3].max(1.),
                                ]
                            }),
                            usage: wgpu::BufferUsages::UNIFORM,
                        });
                let bind = self
                    .gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("crossfade inputs"),
                        layout: &self.draw_pipelines.composite.layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&input_a),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(&input_b),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: uniform.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(&rule_view),
                            },
                        ],
                    });
                let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("isolated crossfade"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&self.draw_pipelines.composite.pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.draw(0..3, 0..1);
                }
                self.gpu.queue.submit(Some(encoder.finish()));
                let (cached, child_cached) =
                    self.trim_isolated_snapshot_caches(&mut c.renderer, work_bytes);
                ensure!(
                    cached + child_cached + work_bytes <= 256 * 1024 * 1024,
                    "composite and texture caches exceed 256 MiB"
                );
                let bind = self
                    .gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("composite layer"),
                        layout: &self.draw_pipelines.texture_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                        ],
                    });
                products.insert(
                    key,
                    Texture {
                        bind,
                        view,
                        texture: output,
                        bytes: pixel_count * bytes_per_pixel,
                    },
                );
            }
            c.snapshots.retain(|key, _| active_snapshots.contains(key));
            self.textures
                .retain(|key, _| !key.contains(":__crysirror_composite/"));
            self.textures.extend(products);
            Ok(())
        })();
        // Failed preparation must not strand newly loaded child textures and
        // make every later frame fail the same budget check.
        self.compositor = if result.is_ok() { Some(c) } else { None };
        result
    }
}

/// Snapshot draws one frame may reference; their memory is bounded by the
/// working-set and cache budgets checked per snapshot.
const MAX_FRAME_SNAPSHOTS: usize = 512;

impl Renderer {
    /// Per-row, per-block glitch offsets as 24-bit biased integers: rows
    /// `3v..3v+2` hold the x shift (alpha: row uses the new input), the y
    /// shift and the channel split of every block column.
    fn glitch_table(
        &self,
        glitch: &crysirror_scene::layer::GlitchFrame,
        size: [u32; 2],
    ) -> Result<wgpu::Texture> {
        let cols = glitch.field.columns() as u32;
        let rows = 3 * size[1];
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        ensure!(
            cols <= limit && rows <= limit,
            "glitch table {cols}x{rows} exceeds the device texture limit"
        );
        let mut texels = vec![0u8; (cols * rows * 4) as usize];
        for (v, (use_new, coef)) in glitch.rows.iter().enumerate() {
            for bx in 0..cols as usize {
                let offsets = glitch.field.offsets(v, bx, *coef);
                for (k, value) in offsets.iter().enumerate() {
                    let biased = ((*value).clamp(-(1 << 23), (1 << 23) - 1) + (1 << 23)) as u32;
                    let at = (((3 * v + k) * cols as usize + bx) * 4) as usize;
                    texels[at..at + 3].copy_from_slice(&biased.to_le_bytes()[..3]);
                    texels[at + 3] = if k == 0 && *use_new { 255 } else { 0 };
                }
            }
        }
        let extent = wgpu::Extent3d {
            width: cols,
            height: rows,
            depth_or_array_layers: 1,
        };
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glitch table"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.gpu.queue.write_texture(
            texture.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(cols * 4),
                rows_per_image: Some(rows),
            },
            extent,
        );
        Ok(texture)
    }
    /// A scanline transition frame as an RGBA8 texture, one word per texel.
    fn scanline_table(&self, table: &crysirror_scene::layer::ScanlineFrame) -> Result<wgpu::Texture> {
        let (cols, rows) = (table.width as u32, table.rows as u32);
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        ensure!(
            cols <= limit && rows <= limit,
            "scanline table {cols}x{rows} exceeds the device texture limit"
        );
        let extent = wgpu::Extent3d { width: cols, height: rows, depth_or_array_layers: 1 };
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scanline transition table"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.gpu.queue.write_texture(
            texture.as_image_copy(),
            &table.texels(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(cols * 4), rows_per_image: Some(rows) },
            extent,
        );
        Ok(texture)
    }
    pub(super) fn snapshot_key(
        assets: &Assets, owner: u32, size: [u32; 2], layers: &Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<String> {
        snapshot_key::cached(assets, owner, size, layers)
    }

    /// Frozen engine resources only. A namespace-shaped string is not proof:
    /// generated_for must find the bytes in the owner's immutable resource map.
    fn snapshot_dependencies(
        plain: &mut std::collections::HashMap<(u32, String), blake3::Hash>,
        assets: &mut Assets,
        owner: u32,
        layers: &[crysirror_scene::layer::LayerSpec],
    ) -> Result<Option<Vec<crysirror_runtime::assets::AssetLease>>> {
        let mut names = BTreeSet::new();
        // Nested snapshot payloads are rasterized first by the isolated
        // renderer; their images are dependencies of this snapshot too.
        let mut pending = vec![layers];
        let mut seen = BTreeSet::new();
        while let Some(page) = pending.pop() {
            for layer in page {
                let paint = match &layer.paint { Paint::CoverageWrite{paint} => paint.as_ref(), p => p };
                if let Paint::Snapshot { layers, .. } = paint {
                    if seen.insert(Arc::as_ptr(layers) as usize) {
                        ensure!(seen.len() <= crysirror_scene::layer::MAX_LAYERS, "distinct snapshot dependency pages");
                        pending.push(layers.as_slice());
                    }
                }
                match paint {
                    Paint::Solid { .. } | Paint::Backdrop { .. } | Paint::WorldView => {}
                    Paint::Image { asset, .. } => {
                        names.insert(asset.as_str());
                    }
                    // Fonts are pinned by content digest in the snapshot key.
                    Paint::Text { font, .. } => {
                        assets.text.for_client(crysirror_core::state::ClientId(owner)).font_digest(font)?;
                    }
                    Paint::GlyphRun { font, glyphs, .. } => {
                        let text = assets.text.for_client(crysirror_core::state::ClientId(owner));
                        text.font_digest(font)?;
                        for glyph in glyphs {
                            if let Some(font) = &glyph.font { text.font_digest(font)?; }
                            if let Some(image) = &glyph.image { names.insert(image.asset.as_str()); }
                        }
                    }
                    Paint::Snapshot { .. } => {}
                    Paint::Mesh { frame, .. } => {
                        for texture in &frame.textures {names.insert(texture.as_str());}
                    }
                    Paint::ProjectedMesh { frame, .. } => {
                        for part in &frame.parts {
                            if let Some(texture) = &part.texture { names.insert(texture.as_str()); }
                        }
                    }
                    Paint::LegacyMesh { spec } => {
                        for asset in spec.textures.iter().flatten() { names.insert(asset.as_str()); }
                    }
                    Paint::CoverageWrite{..}=>{},
                    Paint::CoverageReset{..}|Paint::GlyphView{..}|Paint::Group { .. } | Paint::OrderedState { .. } => {},
                    Paint::Puppet { .. } => anyhow::bail!("dynamic snapshot dependency"),
                }
                if let Some(filter) = &layer.filter {
                    if let Some(mask) = &filter.mask {
                        names.insert(mask.asset.as_str());
                    }
                    if let Some(curve) = &filter.tone_curve {
                        names.insert(curve.asset.as_str());
                    }
                }
            }
        }
        let mut ready = true;
        let mut pins = Vec::new();
        for name in names {
            // Immutable worker images have no encoded file at this logical
            // name. Resolve the actual scoped catalog entry; the capture's
            // frozen SurfaceSnapshot retains its resource lease throughout
            // preflight/upload. Never accept a namespace-shaped fake path or
            // fall back to another client's resource/filesystem.
            if name.starts_with("__image_resource/") {
                assets.surface(ClientId(owner),name).with_context(||format!("snapshot published image is missing from owner catalog: {name}"))?;
                continue;
            }

            // Engine-published images must be self-contained PNG (other codecs
            // can read mutable companion files). Images served by a mounted
            // container are immutable while mounted; plain files are refused.
            if !assets.container_backed(ClientId(owner), name) {
                if name.starts_with("__crysirror/") {
                    let bytes =
                        assets
                            .generated_for(ClientId(owner), name)?
                            .with_context(|| {
                                format!(
                                    "snapshot requires a published immutable engine image: {name}"
                                )
                            })?;
                    ensure!(
                        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                        "snapshot immutable image profile requires self-contained PNG: {name}"
                    );
                } else {
                    // A plain project file: only self-contained codecs (no
                    // companion files), pinned by content on first use; a
                    // later change fails visibly instead of reusing a stale
                    // snapshot keyed by name.
                    let bytes = assets.read_for(ClientId(owner), name)?;
                    ensure!(
                        self_contained_image(name, &bytes),
                        "snapshot requires a self-contained image (PNG, JPEG, BMP, g00, GYU): {name}"
                    );
                    let hash = blake3::hash(&bytes);
                    let pinned = *plain.entry((owner, name.to_owned())).or_insert(hash);
                    ensure!(pinned == hash, "snapshot image changed on disk: {name}");
                }
            }
            // Preflight every dependency before rasterization. In nonblocking
            // mode None means pending, never a successful blank snapshot.
            pins.push(assets.lease(
                ClientId(owner),
                name,
                crysirror_runtime::assets::AssetKind::Image,
            )?);
            ready &= assets.image_for(ClientId(owner), name)?.is_some();
        }
        Ok(ready.then_some(pins))
    }

    pub(super) fn prepare_snapshots(&mut self, assets: &mut Assets) -> Result<()> {
        self.retire_unused_textures(assets)?;
        // The same frozen content drawn several times is one snapshot.
        let mut seen = BTreeSet::new();
        let mut snapshots = Vec::new();
        for p in &self.engine_frame {
            if let Paint::Snapshot { size, layers } = &p.paint {
                if seen.insert(Self::snapshot_key(assets, p.owner, *size, layers)?) {
                    snapshots.push((p.owner, *size, layers.clone()));
                }
            }
        }
        if snapshots.is_empty() {
            return Ok(());
        }
        ensure!(
            snapshots.len() <= MAX_FRAME_SNAPSHOTS,
            "snapshot frame count limit ({} > {MAX_FRAME_SNAPSHOTS})",
            snapshots.len()
        );
        ensure!(
            snapshots
                .iter()
                .map(|(_, _, layers)| layers.len())
                .sum::<usize>()
                <= 32768,
            "snapshot frame node budget"
        );
        let pixel_bytes = self
            .format
            .block_copy_size(None)
            .context("snapshot color format")? as u64;
        let mut c = self
            .compositor
            .take()
            .unwrap_or_else(|| Compositor::new(self));
        let gpu = self.gpu.clone();
        let format = self.format;
        let result = (|| {
            let mut scratch = None::<([u32; 2], wgpu::TextureView)>;
            let mut alpha_uniform = None;
            for (owner, size, layers) in snapshots {
                let key = Self::snapshot_key(assets, owner, size, &layers)?;
                if self.textures.contains_key(&key) {
                    continue;
                }
                if let Some(texture) = self.recent_snapshots.take(&key) {
                    let _reuse = crysirror_tasks::profile::span_current("renderer.snapshot.reuse_small");
                    self.textures.insert(key, texture);
                    continue;
                }
                let paint = Paint::Snapshot {
                    size,
                    layers: layers.clone(),
                };
                paint.validate()?;
                if scratch.as_ref().is_some_and(|(previous, _)| *previous != size) {
                    scratch = None;
                }
                ensure!(
                    size.iter()
                        .all(|n| *n > 0 && *n <= self.gpu.device.limits().max_texture_dimension_2d),
                    "snapshot size exceeds device limits"
                );
                let pixels = u64::from(size[0]) * u64::from(size[1]);
                let work_bytes = pixels * (pixel_bytes * 2 + 4);
                ensure!(
                    work_bytes <= 128 * 1024 * 1024,
                    "snapshot working set exceeds 128 MiB"
                );
                let mut isolated = crysirror_scene::layer::LayerSystem::default();
                isolated.install(ClientId(owner), &layers)?;
                c.renderer.set_engine_frame(isolated.frame(size)?)?;
                c.renderer.scene_texture_keys.clear();
                c.renderer.retire_unused_textures(assets)?;
                let (resident_bytes, isolated_bytes) =
                    self.trim_isolated_snapshot_caches(&mut c.renderer, work_bytes);
                ensure!(
                    resident_bytes + isolated_bytes + work_bytes
                        <= 256 * 1024 * 1024,
                    "snapshot and texture caches exceed 256 MiB (resident={resident_bytes}, isolated={isolated_bytes}, working={work_bytes})"
                );
                let Some(_pins) = Self::snapshot_dependencies(
                    &mut self.snapshot_plain_images,
                    assets,
                    owner,
                    &layers,
                )?
                else {
                    continue;
                };
                let make = |label| {
                    gpu.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size: wgpu::Extent3d {
                            width: size[0],
                            height: size[1],
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        // COPY_SRC: compacted canvases are materialized from it.
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_SRC,
                        view_formats: &[],
                    })
                };
                // The conversion below is submitted before the next isolated
                // draw. Queue order protects the reused attachment while the
                // immutable outputs keep their own textures.
                let (_, input) = scratch.get_or_insert_with(|| {
                    let view = make("immutable snapshot isolated input")
                        .create_view(&Default::default());
                    (size, view)
                });
                c.renderer.render(
                    &SceneState::default(),
                    assets,
                    RenderTarget { view: input, size },
                    size,
                    [0; 4],
                )?;
                let (resident_bytes, isolated_bytes) =
                    self.trim_isolated_snapshot_caches(&mut c.renderer, work_bytes);
                ensure!(
                    resident_bytes + isolated_bytes + work_bytes
                        <= 256 * 1024 * 1024,
                    "snapshot and texture caches exceed 256 MiB (resident={resident_bytes}, isolated={isolated_bytes}, working={work_bytes})"
                );
                let output = make("immutable snapshot straight alpha");
                let view = output.create_view(&Default::default());
                let uniform = alpha_uniform.get_or_insert_with(|| {
                    self.gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("snapshot alpha conversion"),
                        contents: bytemuck::cast_slice(&[0.0f32; 8]),
                        usage: wgpu::BufferUsages::UNIFORM,
                    })
                });
                // Reuse the tested isolated compositor's alpha conversion with
                // identical endpoints. There is no animation or screen capture.
                let bind = self
                    .gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("snapshot isolated input"),
                        layout: &self.draw_pipelines.composite.layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(input),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(input),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: uniform.as_entire_binding(),
                            },
                            // Rule slot unused here (params.a.z = 0).
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::TextureView(input),
                            },
                        ],
                    });
                let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("snapshot alpha conversion"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&self.draw_pipelines.composite.pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.draw(0..3, 0..1);
                }
                self.gpu.queue.submit(Some(encoder.finish()));
                let bind = self
                    .gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("immutable snapshot texture"),
                        layout: &self.draw_pipelines.texture_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&self.sampler),
                            },
                        ],
                    });
                self.textures.insert(
                    key,
                    Texture {
                        bind,
                        view,
                        texture: output,
                        bytes: pixels * pixel_bytes,
                    },
                );
                self.snapshot_rasterizations = self.snapshot_rasterizations.saturating_add(1);
            }
            Ok(())
        })();
        self.compositor = if result.is_ok() { Some(c) } else { None };
        result
    }
}

impl Renderer {
    /// The straight-alpha pixels of a snapshot this renderer has rasterized
    /// (a compacted canvas), or `None` while it has not been drawn yet.
    pub fn read_snapshot(
        &self,
        assets: &Assets,
        owner: u32,
        size: [u32; 2],
        layers: &[crysirror_scene::layer::LayerSpec],
    ) -> Result<Option<image::RgbaImage>> {
        let key = snapshot_key::uncached(assets, owner, size, layers)?;
        let Some(texture) = self.textures.get(&key) else {
            return Ok(None);
        };
        self.read_texture(&texture.texture, size[0], size[1])
            .map(Some)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prepare_snapshot_texture(
        &mut self,
        assets: &mut Assets,
        owner: u32,
        size: [u32; 2],
        layers: &std::sync::Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<String> {
        let key = Self::snapshot_key(assets, owner, size, layers)?;
        self.snapshot_readbacks.retain(|cached|cached!=&key);
        self.snapshot_readbacks.push_back(key.clone());
        while self.snapshot_readbacks.len()>2 {
            self.snapshot_readbacks.pop_front();
        }
        if !self.textures.contains_key(&key) {
            let probe = crysirror_scene::layer::Primitive {
                target: None, output: None,
                coverage:crysirror_scene::layer::coverage::Operation::None,
                tie_order:None,
                depth_order:None,
                composite: None,
                owner,
                id: 0,
                sub: 0,
                order: [0, 0],
                size,
                extent: [size[0] as f32, size[1] as f32],
                paint: Paint::Snapshot {
                    size,
                    layers: layers.clone(),
                },
                quad: [[0.; 4]; 4],
                clip: None,
                opacity: 255,
                blend: crysirror_scene::layer::Blend::Normal,
                uv: [0., 0., 1., 1.],
                sampling: Default::default(),
                filter: None,
                puppet: None,
            };
            //The probe is temporary. Keep the actual display frame and every
            //worker-owned reader alive while preparing its immutable input.
            let mut protected = self.frame_cache_keys(assets, &self.engine_frame)?;
            protected.extend(self.capture_texture_keys.iter().cloned());
            let saved_keys = std::mem::replace(&mut self.capture_texture_keys, protected);
            let saved = std::mem::replace(&mut self.engine_frame, vec![probe]);
            let result = self.prepare_snapshots(assets);
            self.engine_frame = saved;
            self.capture_texture_keys = saved_keys;
            result?;
        }
        Ok(key)
    }

    /// Prepare an immutable texture using the normal engine compositor. The
    /// returned capability reads and de-pads GPU pixels lazily on the calling
    /// worker. None means image dependencies are still loading.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn snapshot_readback(
        &mut self,
        assets: &mut Assets,
        owner: u32,
        size: [u32; 2],
        layers: &std::sync::Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>>> {
        let key = self.prepare_snapshot_texture(assets, owner, size, layers)?;
        let reader = self.textures.get(&key).map(|texture| {
            std::sync::Arc::new(SnapshotReadback {
                gpu: self.gpu.clone(), texture: texture.texture.clone(), size,
                pixels: std::sync::OnceLock::new(),
            }) as std::sync::Arc<dyn crysirror_core::service::AssetReader>
        });
        if let Some(reader) = &reader {
            self.snapshot_readers.entry(key).or_default().push(std::sync::Arc::downgrade(reader));
        }
        Ok(reader)
    }
    /// Browser GPU objects stay on the presenter worker. A CPU reader must
    /// not carry JS textures into shared-memory workers or block their owner.
    #[cfg(target_arch = "wasm32")]
    pub fn snapshot_readback(
        &mut self, _: &mut Assets, _: u32, _: [u32; 2],
        _: &std::sync::Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<Option<std::sync::Arc<dyn crysirror_core::service::AssetReader>>> {
        anyhow::bail!("browser GPU snapshot readback requires an asynchronous presenter-owned transfer")
    }
    /// Synchronous compaction helper. Explicit ImageJobs use snapshot_readback
    /// and put its read fence on an engine worker instead.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn materialize_snapshot(
        &mut self, assets: &mut Assets, owner: u32, size: [u32;2],
        layers: &std::sync::Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<Option<image::RgbaImage>> {
        let key = {
            let _span = crysirror_tasks::profile::span_current("canvas.compaction.prepare");
            self.prepare_snapshot_texture(assets, owner, size, layers)?
        };
        self.textures.get(&key).map(|texture| {
            let _span = crysirror_tasks::profile::span_current("canvas.compaction.readback");
            self.read_texture(&texture.texture, size[0], size[1])
        }).transpose()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn materialize_snapshot(
        &mut self, assets: &mut Assets, owner: u32, size: [u32;2],
        layers: &std::sync::Arc<Vec<crysirror_scene::layer::LayerSpec>>,
    ) -> Result<Option<image::RgbaImage>> {
        if self.snapshot_readback(assets,owner,size,layers)?.is_none() { return Ok(None); }
        self.read_snapshot(assets,owner,size,layers)
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct SnapshotReadback {
    gpu: std::sync::Arc<crate::Gpu>,
    texture: wgpu::Texture,
    size: [u32;2],
    pixels: std::sync::OnceLock<std::result::Result<std::sync::Arc<[u8]>,String>>,
}
#[cfg(not(target_arch = "wasm32"))]
impl crysirror_core::service::AssetReader for SnapshotReadback {
    fn len(&self) -> crysirror_core::Result<u64> { Ok(u64::from(self.size[0])*u64::from(self.size[1])*4) }
    fn read_at(&self,offset:u64,output:&mut[u8])->crysirror_core::Result<usize> {
        if output.is_empty()||offset>=u64::from(self.size[0])*u64::from(self.size[1])*4 {return Ok(0);}
        let pixels=self.pixels.get_or_init(|| {
            super::frame_history::read_texture(&self.gpu,&self.texture,self.size[0],self.size[1])
                .map(|image| std::sync::Arc::<[u8]>::from(image.into_raw()))
                .map_err(|reason|format!("{reason:#}"))
        }).as_ref().map_err(|reason|crysirror_core::Error::Io(reason.clone()))?;
        if offset>=pixels.len() as u64 { return Ok(0); }
        let offset=offset as usize;
        let count=output.len().min(pixels.len()-offset);
        output[..count].copy_from_slice(&pixels[offset..offset+count]);
        Ok(count)
    }
}

/// Image files whose decode reads no other file.
fn self_contained_image(name: &str, bytes: &[u8]) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"BM")
        || (ext == "g00" && bytes.first().is_some_and(|v| *v <= 2))
        // ExHibit GYU: header, palette and pixel planes in one file.
        || (ext == "gyu" && bytes.starts_with(b"GYU\x1a"))
}


#[cfg(test)]
mod published_snapshot_tests {
    use super::*;
    #[test]
    #[ignore = "uses a real GPU"]
    fn isolated_renderers_share_draw_pipelines_and_keep_separate_targets() {
        let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
        let parent = Renderer::new(gpu, wgpu::TextureFormat::Rgba8Unorm);
        let child = Compositor::new(&parent);
        let nested = Compositor::new(&child.renderer);
        assert!(Arc::ptr_eq(&parent.draw_pipelines, &nested.renderer.draw_pipelines));
        assert_ne!(parent.camera_buffer, child.renderer.camera_buffer);
        assert_ne!(child.renderer.camera_buffer, nested.renderer.camera_buffer);
    }
    use crysirror_core::{image_processing::{ImageInput,ImageProcessState},service::HostServices};
    use std::time::{Duration,Instant};
    #[test]
    fn snapshot_preflight_resolves_scoped_immutable_worker_images_without_file_assets(){
        let root=tempfile::tempdir().unwrap();std::fs::create_dir(root.path().join("game")).unwrap();
        let project:crysirror_runtime::Project=serde_json::from_value(serde_json::json!({"schema":2,"name":"published snapshot","content_revision":"1","assets":"game","canvas":[4,4],"clients":[{"name":"one","adapter":"crysirror-script-v1","game":"authored"},{"name":"two","adapter":"crysirror-script-v1","game":"authored"}]})).unwrap();
        let mut rt=crysirror_runtime::Runtime::with_asset_root(project,root.path(),&root.path().join("state"),Default::default()).unwrap();
        let mut job=rt.host.image_metadata(ClientId(1)).unwrap().begin_process(ImageInput::Solid{size:[4,4],color:[200,10,30,255]},b"[]".as_slice().into()).unwrap();
        let until=Instant::now()+Duration::from_secs(10);
        let image=loop{match job.poll().unwrap(){ImageProcessState::Ready(r)=>break r,ImageProcessState::Failed(e)=>panic!("{e}"),ImageProcessState::Pending=>{}}assert!(Instant::now()<until);std::thread::yield_now();};
        let published=rt.host.publish_image_resource(ClientId(1),100,image).unwrap();let path=published.path.relative();
        let layers=vec![serde_json::from_value(serde_json::json!({"id":1,"rect":[0,0,4,4],"paint":{"kind":"image","asset":path}})).unwrap()];
        let mut hashes=Default::default();
        assert!(Renderer::snapshot_dependencies(&mut hashes,&mut rt.assets,1,&layers).unwrap().unwrap().is_empty(),"published RGBA must not schedule a file decode/AssetLease");
        assert!(Renderer::snapshot_dependencies(&mut hashes,&mut rt.assets,2,&layers).is_err(),"another owner cannot borrow the same logical name");
        let frozen=rt.assets.freeze_surfaces();rt.host.release_image_resource(ClientId(1),path).unwrap();
        assert!(Renderer::snapshot_dependencies(&mut hashes,&mut rt.assets,1,&layers).is_err(),"released live resource is absent");
        rt.assets.with_frame_surfaces(frozen,|assets|{
            assert!(Renderer::snapshot_dependencies(&mut hashes,assets,1,&layers)?.is_some());
            assert!(Renderer::snapshot_dependencies(&mut hashes,assets,2,&layers).is_err());Ok(())
        }).unwrap();
        assert!(rt.assets.surface(ClientId(1),path).is_none());
    }
}
