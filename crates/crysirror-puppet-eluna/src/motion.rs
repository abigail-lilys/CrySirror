// Copyright (c) 2026 CrySirror contributors.
// SPDX-License-Identifier: MPL-2.0
//! CPU-only M2 motion resources and sampling into engine-owned puppet meshes.
//!
//! No upstream renderer is used.
//! Callers may load/sample immutable models on workers; only the owner publishes
//! the returned textures and PuppetFrame. No VM, filesystem or device is owned here.
use anyhow::{bail, ensure, Context, Result};
use crysirror_puppet::{PuppetFrame, MAX_PARTS, MAX_VERTICES};
use eluna::{
    EmoteDrawPass, EmoteModelSchema, EmoteStaticScene, PsbFile, PsbNormalizeOptions, PsbValue,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

mod events;
mod geometry;
pub use geometry::{measure_pose, point_bounds, point_in_quad};
mod outline;
pub use events::MotionEvent;

const MAX_BYTES: usize = 256 * 1024 * 1024;
#[derive(Clone, Debug)]
pub struct MotionTexture {
    pub resource: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}
#[derive(Clone, Debug)]
pub struct MotionTiming {
    pub duration: f64,
    pub loop_start: Option<f64>,
}
/// Immutable parsed model shared by independent players and sampling workers.
#[derive(Clone)]
pub struct MotionModel {
    psb: Arc<PsbFile>,
    bytes: Arc<[u8]>,
    schema: EmoteModelSchema,
    textures: Vec<MotionTexture>,
    events: Arc<events::Events>,
}
impl MotionModel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BYTES,
            "motion exceeds 256 MiB input limit"
        );
        Self::from_vec(bytes.to_vec())
    }
    /// [`Self::from_bytes`] taking ownership: a plain PSB is parsed in place,
    /// and only its non-pixel resources (meshes) stay resident once the
    /// textures are decoded. Peak memory is the input plus one texture.
    pub fn from_vec(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BYTES,
            "motion exceeds 256 MiB input limit"
        );
        let (plain, mut psb) = PsbFile::parse_normalized_owned(bytes, &PsbNormalizeOptions::default())?;
        ensure!(plain.len() <= MAX_BYTES, "normalized motion exceeds limit");
        let mut budget = 2_000_000usize;
        check_tree(&psb.root, 0, &mut budget)?;
        // Motion texture and mesh references share a flat index space.
        // Rebase v4 extra references before indexing or compacting either pool.
        fn rebase(v: &mut PsbValue, base: u32, count: usize) -> Result<()> {
            match v {
                PsbValue::ExtraResource(n) => {
                    ensure!((*n as usize) < count, "invalid motion extra resource");
                    *v = PsbValue::Resource(
                        base.checked_add(*n).context("motion resource overflow")?,
                    );
                }
                PsbValue::Resource(n) => ensure!(*n < base, "invalid motion resource"),
                PsbValue::List(items) => {
                    for child in items {
                        rebase(child, base, count)?;
                    }
                }
                PsbValue::Object(items) => {
                    for (_, child) in items {
                        rebase(child, base, count)?;
                    }
                }
                _ => {}
            }
            Ok(())
        }
        if psb.version >= 4 {
            rebase(
                &mut psb.root,
                psb.resources.len().try_into()?,
                psb.extra_resources.len(),
            )?;
            psb.resources.append(&mut psb.extra_resources);
        }
        let events = Arc::new(events::Events::index(&psb.root)?);
        let (textures, consumed) = texture_resources(&psb, &plain)?;
        let plain = retain_resources(&mut psb, plain, &consumed)?;
        normalize(&mut psb.root)?;
        let schema = EmoteModelSchema::from_psb(&psb)?;
        ensure!(
            !textures.is_empty(),
            "motion has no decoded texture resources"
        );
        Ok(Self {
            events,
            psb: Arc::new(psb),
            bytes: plain.into(),
            schema,
            textures,
        })
    }
    pub fn psb(&self) -> &PsbFile {
        &self.psb
    }
    pub fn textures(&self) -> &[MotionTexture] {
        &self.textures
    }
    pub fn base_object(&self) -> &str {
        &self.schema.base_object
    }
    pub fn motions(&self, object: &str) -> Result<Vec<String>> {
        let table = self.motion_table(object)?;
        Ok(table.iter().map(|(name, _)| name.clone()).collect())
    }
    fn motion_table(&self, object: &str) -> Result<&[(String, PsbValue)]> {
        self.psb
            .root
            .field("object")
            .and_then(|v| v.field(object))
            .and_then(|v| v.field("motion"))
            .and_then(PsbValue::as_object)
            .with_context(|| format!("unknown motion object {object:?}"))
    }
    pub fn timing(&self, object: &str, animation: &str) -> Result<MotionTiming> {
        let motion = self
            .motion_table(object)?
            .iter()
            .find(|(k, _)| k == animation)
            .map(|(_, v)| v)
            .with_context(|| format!("unknown motion {object}/{animation}"))?;
        let mut schema = self.schema.clone();
        schema.base_object = object.to_owned();
        let duration = schema
            .motion_infos(&self.psb)?
            .into_iter()
            .find(|v| v.name == animation)
            .context("missing motion timing")?
            .duration_ticks;
        ensure!(
            duration.is_finite() && duration >= 0.,
            "invalid motion duration"
        );
        Ok(MotionTiming {
            duration: f64::from(duration),
            loop_start: motion
                .field_f32("loopTime")
                .filter(|v| v.is_finite() && *v >= 0. && *v < duration)
                .map(f64::from),
        })
    }
    /// Sample meshes in model coordinates; affine and viewport conversion happen
    /// here, leaving native adapters responsible only for argument mapping.
    /// Stateless: a serialized type-0 HOLD keyframe has no previous step to
    /// hold here; players use [`MotionModel::step`].
    pub fn frame(
        &self,
        object: &str,
        animation: &str,
        tick: f64,
        variables: &BTreeMap<String, f32>,
        affine: [f32; 6],
        size: [f32; 2],
        opacity: f32,
    ) -> Result<PuppetFrame> {
        self.step(object, animation, tick, variables, affine, size, opacity, None)
            .map(|(frame, _)| frame)
    }
    /// One native StepFrame: like [`MotionModel::frame`], continuing from the
    /// player's previous step so type-0 HOLD keyframes keep the decoded layer
    /// state (MMotionPlayer sub_1032FB00, eluna's previous-scene path). The
    /// returned scene is the next step's `previous`.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &self,
        object: &str,
        animation: &str,
        tick: f64,
        variables: &BTreeMap<String, f32>,
        affine: [f32; 6],
        size: [f32; 2],
        opacity: f32,
        previous: Option<&EmoteStaticScene>,
    ) -> Result<(PuppetFrame, EmoteStaticScene)> {
        self.step_colored(
            object,
            animation,
            tick,
            variables,
            affine,
            size,
            opacity,
            previous,
            [128; 3],
            &BTreeMap::new(),
            None,
        )
    }
    /// Resolve a read-only layer query before the first published step.
    /// Does not build a puppet frame or advance any live controller.
    pub fn pose(
        &self,
        object: &str,
        animation: &str,
        tick: f64,
        variables: &BTreeMap<String, f32>,
        edits: &BTreeMap<String, eluna::emote::EmoteLayerEdit>,
        previous: Option<&EmoteStaticScene>,
    ) -> Result<EmoteStaticScene> {
        ensure!((tick as f32).is_finite() && tick >= 0., "invalid motion pose time");
        let mut schema = self.schema.clone();
        schema.base_object = object.to_owned();
        Ok(schema.build_edited_pose(
            &self.psb, &self.bytes, animation, tick as f32, variables, edits, previous,
        )?)
    }
    #[allow(clippy::too_many_arguments)]
    fn step_colored(
        &self,
        object: &str,
        animation: &str,
        tick: f64,
        variables: &BTreeMap<String, f32>,
        affine: [f32; 6],
        size: [f32; 2],
        opacity: f32,
        previous: Option<&EmoteStaticScene>,
        rgb: [u8; 3],
        edits: &BTreeMap<String, eluna::emote::EmoteLayerEdit>,
        history: Option<&MotionHistory>,
    ) -> Result<(PuppetFrame, EmoteStaticScene)> {
        self.timing(object, animation)?;
        ensure!(
            tick.is_finite()
                && tick >= 0.
                && affine.iter().all(|v| v.is_finite())
                && size.iter().all(|v| v.is_finite() && *v > 0.)
                && opacity.is_finite(),
            "invalid motion sample"
        );
        let scene = self.pose(object,animation,tick,variables,edits,previous)?;
        ensure!(
            scene.sprites.len() <= MAX_PARTS,
            "motion part limit exceeded"
        );
        let slots: HashMap<u32, u32> = self
            .textures
            .iter()
            .enumerate()
            .map(|(i, t)| (t.resource, i as u32))
            .collect();
        let infos = scene
            .layer_states
            .iter()
            .map(|s| (s.draw_frame_info.native_draw_key.as_slice(), &s.draw_frame_info))
            .collect();
        let mut parts = Vec::new();
        let mut uses_history = false;
        let mut vertices_left = MAX_VERTICES;
        let mut masks = Vec::new();
        let mut keys = HashMap::new();
        if std::env::var_os("CRYSIRROR_MOTION_TRACE_PARTS").is_some() {
            for s in &scene.sprites {
                eprintln!(
                    "[motion-sprite] {object}/{animation} tick={tick:.1} label={:?} tex={} visible={} opacity={:.2} pass={:?} blend={} mask_key={:?}",
                    s.label, s.texture_resource_index, s.visible, s.opacity, s.draw_frame_info.pass, s.blend_mode,
                    s.draw_frame_info.native_draw_key
                );
            }
        }
        for sprite in scene.sprites.iter().filter(|s| s.visible && s.opacity > 0.) {
            if sprite.feedback_history && history.is_none() {
                // Stateless callers that supply only a pose can still seed a trail.
                let Some(old) = previous.filter(|old| old.base_object == scene.base_object) else {
                    continue;
                };
                let old_infos = old
                    .layer_states
                    .iter()
                    .map(|s| {
                        (
                            s.draw_frame_info.native_draw_key.as_slice(),
                            &s.draw_frame_info,
                        )
                    })
                    .collect();
                let prefix = parts.len() as u64;
                let tag = |key: &[u64]| [vec![u64::MAX, prefix], key.to_vec()].concat();
                let tint = sprite
                    .corner_colors
                    .map(|v| super::corner_color(v, sprite.blend_mode, sprite.opacity));
                let [a, b, c, d, tx, ty] = sprite.world_transform;
                let rect = [sprite.left(), sprite.top(), sprite.right(), sprite.bottom()];
                for prior in old
                    .sprites
                    .iter()
                    .filter(|s| s.visible && !s.feedback_history && s.opacity > 0.)
                {
                    let Some(&slot) = slots.get(&prior.texture_resource_index) else {
                        continue;
                    };
                    ensure!(parts.len() < MAX_PARTS, "motion feedback part limit");
                    if let Some(mesh) = prior.mesh {
                        ensure!(
                            (u64::from(mesh.division_x) + 1) * (u64::from(mesh.division_y) + 1)
                                <= MAX_VERTICES as u64,
                            "feedback mesh limit"
                        );
                    }
                    let mut part = super::sprite_part(prior, slot)?;
                    part.visible = prior.blend_mode & 15 != 6
                        && !matches!(
                            prior.draw_frame_info.pass,
                            EmoteDrawPass::MaskGeneration | EmoteDrawPass::StencilCompositeMask
                        );
                    part.id = format!("feedback/{prefix}/{}", part.id);
                    if let Some(clip) = prior.draw_frame_info.clip_rect {
                        crysirror_puppet::clip_part_rect(&mut part, clip)?;
                    }
                    crysirror_puppet::clip_part_rect(&mut part, rect)?;
                    for (xy, color) in part.positions.iter_mut().zip(&mut part.colors) {
                        let u = (xy[0] - rect[0]) / sprite.width;
                        let v = (xy[1] - rect[1]) / sprite.height;
                        let x = if sprite.scale_x < 0. {
                            rect[2] - u * sprite.width
                        } else {
                            xy[0]
                        };
                        let y = if sprite.scale_y < 0. {
                            rect[3] - v * sprite.height
                        } else {
                            xy[1]
                        };
                        *xy = [a * x + c * y + tx, b * x + d * y + ty];
                        if part.visible {
                            let gain = super::bilerp(&tint, u, v);
                            for ch in 0..3 {
                                color[ch] = (color[ch] * gain[ch]).min(2.);
                            }
                            color[3] *= gain[3] * opacity.clamp(0., 1.);
                        }
                    }
                    if let Some(clip) = sprite.draw_frame_info.clip_rect {
                        crysirror_puppet::clip_part_rect(&mut part, clip)?;
                    }
                    if sprite.blend_mode & 0xff0f != 0 {
                        part.blend = super::frame_blend(sprite.blend_mode, sprite.blend_parameter)?;
                    }
                    let (mut groups, empty) = super::stencil_groups(old, &old_infos, prior);
                    for (_, keys) in &mut groups {
                        for key in keys {
                            *key = tag(key);
                        }
                    }
                    let (parent, hidden) = super::stencil_groups(&scene, &infos, sprite);
                    groups.extend(parent);
                    masks.push((groups, empty || hidden));
                    keys.insert(tag(&prior.draw_frame_info.native_draw_key), parts.len());
                    vertices_left = vertices_left
                        .checked_sub(part.positions.len())
                        .context("motion feedback vertex limit")?;
                    parts.push(part);
                }
                continue;
            }
            let slot = if sprite.feedback_history {
                uses_history = true;
                self.textures.len() as u32
            } else {
                *slots
                    .get(&sprite.texture_resource_index)
                    .context("motion texture missing")?
            };
            if let Some(mesh) = sprite.mesh {
                ensure!(
                    (u64::from(mesh.division_x) + 1) * (u64::from(mesh.division_y) + 1)
                        <= MAX_VERTICES as u64,
                    "motion mesh exceeds vertex limit"
                );
            }
            let (groups,empty_inside)=super::stencil_groups(&scene,&infos,sprite);
            masks.push((groups,empty_inside));
            keys.insert(sprite.draw_frame_info.native_draw_key.clone(), parts.len());
            let mut part = super::sprite_part(sprite, slot)?;
            if sprite.feedback_history {
                history
                    .context("missing motion history")?
                    .project(sprite, &mut part)?;
            }
            if let Some(rect) = sprite.draw_frame_info.clip_rect {
                crysirror_puppet::clip_part_rect(&mut part, rect)?;
            }
            part.visible = sprite.blend_mode & 15 != 6
                && !matches!(
                    sprite.draw_frame_info.pass,
                    EmoteDrawPass::MaskGeneration | EmoteDrawPass::StencilCompositeMask
                );
            if std::env::var_os("CRYSIRROR_MOTION_TRACE_PARTS").is_some() {
                let xs = part.positions.iter().map(|p| p[0]);
                let ys = part.positions.iter().map(|p| p[1]);
                eprintln!(
                    "[motion-part] {object}/{animation} tick={tick:.1} key={:?} left={} top={} w={} h={} raw=[{:.0},{:.0}..{:.0},{:.0}]",
                    sprite.draw_frame_info.native_draw_key, sprite.left(), sprite.top(), sprite.width, sprite.height,
                    xs.clone().fold(f32::INFINITY, f32::min), ys.clone().fold(f32::INFINITY, f32::min),
                    xs.fold(f32::NEG_INFINITY, f32::max), ys.fold(f32::NEG_INFINITY, f32::max),
                );
            }
            if part.visible && rgb != [128; 3] && matches!(sprite.blend_mode, 0x10 | 0x118) {
                super::modulate_player_rgb(&mut part.colors, rgb);
            }
            for color in &mut part.colors {
                color[3] *= opacity.clamp(0., 1.);
            }
            vertices_left = vertices_left
                .checked_sub(part.positions.len())
                .context("motion vertex limit")?;
            parts.push(part);
        }
        ensure!(parts.len()<=MAX_PARTS,"motion total part limit exceeded");
        let empty=masks.iter().any(|(_,zero)|*zero).then(||super::append_empty_stencil(&mut parts));
        let mut stacks=Vec::with_capacity(parts.len());
        for (i,(groups,zero)) in masks.into_iter().enumerate(){
            let mut stack=Vec::new();
            if parts[i].visible {
                if let Some(id)=empty.filter(|_|zero){
                    stack.push((false,vec![id]));
                }else{
                    for (invert,group) in groups{
                        let ids=group.iter().map(|key|keys.get(key).copied().context("motion mask source missing")).collect::<Result<Vec<_>>>()?;
                        stack.push((invert,ids));
                    }
                }
            }
            stacks.push(stack);
        }
        if empty.is_some(){stacks.push(vec![]);}
        ensure!(
            parts.iter().map(|p| p.positions.len()).sum::<usize>() <= MAX_VERTICES,
            "motion total vertex limit exceeded"
        );
        let frame = PuppetFrame {
            layers: Vec::new(),
            stored_rgb: false,
            coverage_masks: false,
            size,
            parts,
            textures: self
                .textures
                .iter()
                .map(|t| format!("motion-texture-{}", t.resource))
                .chain(uses_history.then(|| "motion-feedback".to_owned()))
                .collect(),
        };
        Ok((frame.into_canvas(size, affine)?.with_mask_stacks(stacks)?, scene))
    }
}
/// An independent 60 Hz motion clock. Completion is an edge, delivered once.
#[derive(Clone, Debug)]
pub struct MotionClock {
    pub tick: f64,
    pub speed: f64,
    pub playing: bool,
    pub timing: MotionTiming,
}
impl MotionClock {
    pub fn new(timing: MotionTiming) -> Self {
        Self {
            tick: 0.,
            speed: 1.,
            playing: true,
            timing,
        }
    }
    pub fn advance_ms(&mut self, ms: f64) -> Result<bool> {
        ensure!(
            ms.is_finite() && ms >= 0. && self.speed.is_finite() && self.speed >= 0.,
            "invalid motion clock delta/speed"
        );
        if !self.playing {
            return Ok(false);
        }
        self.tick += ms * 0.06 * self.speed;
        if self.timing.duration == 0. {
            return Ok(false);
        }
        if self.tick < self.timing.duration {
            return Ok(false);
        }
        if let Some(start) = self.timing.loop_start {
            let span = self.timing.duration - start;
            ensure!(span > 0., "invalid loop interval");
            self.tick = start + (self.tick - self.timing.duration) % span;
            Ok(false)
        } else {
            self.tick = self.timing.duration;
            self.playing = false;
            Ok(true)
        }
    }
}
fn check_tree(value: &PsbValue, depth: usize, budget: &mut usize) -> Result<()> {
    ensure!(
        depth <= 128 && *budget > 0,
        "motion PSB tree limit exceeded"
    );
    *budget -= 1;
    match value {
        PsbValue::Object(o) => {
            for (_, v) in o {
                check_tree(v, depth + 1, budget)?
            }
        }
        PsbValue::List(a) => {
            for v in a {
                check_tree(v, depth + 1, budget)?
            }
        }
        _ => {}
    }
    Ok(())
}
fn put(fields: &mut Vec<(String, PsbValue)>, key: &str, value: PsbValue) {
    if let Some((_, v)) = fields.iter_mut().find(|(k, _)| k == key) {
        *v = value
    } else {
        fields.push((key.into(), value))
    }
}
fn dimension(value: &PsbValue, key: &str) -> Result<u32> {
    let n = value
        .field_f32(key)
        .with_context(|| format!("missing texture {key}"))?;
    ensure!(
        n.is_finite() && n >= 1. && n <= 16384.,
        "invalid texture {key}: {n}"
    );
    Ok(n.round() as u32)
}
fn normalize(root: &mut PsbValue) -> Result<()> {
    let PsbValue::Object(fields) = root else {
        bail!("motion root is not object")
    };
    let sources = fields
        .iter_mut()
        .find(|(k, _)| k == "source")
        .context("motion source table missing")?;
    let PsbValue::Object(sources) = &mut sources.1 else {
        bail!("motion source table invalid")
    };
    let mut aliases = BTreeMap::new();
    let mut added = Vec::new();
    for (name, source) in sources.iter() {
        let Some(icons) = source.field("icon").and_then(PsbValue::as_object) else {
            continue;
        };
        for (icon_name, icon) in icons {
            let reference = format!("{name}/{icon_name}");
            if source.field("texture").is_some() {
                aliases.insert(reference, (name.clone(), icon_name.clone()));
                continue;
            }
            let Some(resource) = icon.field_u32("pixel") else {
                log::warn!("motion icon {reference} has no pixel resource: {icon:?}");
                continue;
            };
            let width = dimension(icon, "width")?;
            let height = dimension(icon, "height")?;
            let resolution = icon.field_f32("resolution").unwrap_or(1.);
            ensure!(
                resolution.is_finite() && resolution > 0.,
                "invalid motion icon resolution"
            );
            let mut texture = vec![
                ("pixel".into(), PsbValue::Resource(resource)),
                (
                    "width".into(),
                    PsbValue::Int((width as f32 * resolution).round() as i64),
                ),
                (
                    "height".into(),
                    PsbValue::Int((height as f32 * resolution).round() as i64),
                ),
            ];
            for key in ["compress", "type"] {
                if let Some(v) = icon.field(key).or_else(|| source.field(key)) {
                    texture.push((key.into(), v.clone()))
                }
            }
            let mut rect = vec![
                ("left".into(), PsbValue::Int(0)),
                ("top".into(), PsbValue::Int(0)),
            ];
            for key in [
                "width",
                "height",
                "resolution",
                "originX",
                "originY",
                "attr",
            ] {
                if let Some(v) = icon.field(key) {
                    rect.push((key.into(), v.clone()))
                }
            }
            added.push((
                reference.clone(),
                PsbValue::Object(vec![
                    ("texture".into(), PsbValue::Object(texture)),
                    (
                        "icon".into(),
                        PsbValue::Object(vec![(icon_name.clone(), PsbValue::Object(rect))]),
                    ),
                ]),
            ));
            aliases.insert(reference.clone(), (reference, icon_name.clone()));
        }
    }
    sources.extend(added);
    rewrite(root, &aliases)
}
fn rewrite(value: &mut PsbValue, aliases: &BTreeMap<String, (String, String)>) -> Result<()> {
    match value {
        PsbValue::Object(fields) => {
            fields.retain(|(k, v)| !(k == "parameterize" && matches!(v, PsbValue::Null)));
            let src = fields
                .iter()
                .find(|(k, _)| k == "src")
                .and_then(|(_, v)| v.as_str())
                .map(str::to_owned);
            if let Some(src) = src.and_then(|s| s.strip_prefix("src/").map(str::to_owned)) {
                let explicit_icon = fields
                    .iter()
                    .find(|(k, _)| k == "icon")
                    .and_then(|(_, v)| v.as_str());
                let reference = if src.contains('/') {
                    src
                } else {
                    format!("{src}/{}", explicit_icon.context("motion src lacks icon")?)
                };
                match aliases.get(&reference) {
                    Some((texture, icon)) => {
                        put(fields, "src", PsbValue::String(texture.clone()));
                        put(fields, "icon", PsbValue::String(icon.clone()));
                    }
                    None => {
                        // An icon without decodable pixels (logged with its
                        // structure under CRYSIRROR_KRKR_TRACE_MOTION): the
                        // frame draws nothing, as eluna does for an empty src.
                        log::warn!("motion icon {reference} has no texture; its frames are not drawn");
                        put(fields, "src", PsbValue::String(String::new()));
                    }
                }
            }
            for (_, v) in fields {
                rewrite(v, aliases)?
            }
        }
        PsbValue::List(values) => {
            for v in values {
                rewrite(v, aliases)?
            }
        }
        _ => {}
    }
    Ok(())
}
/// Copy the resources sampling still reads (meshes, extra resources) into a
/// compact buffer and point `psb` at it. Decoded pixel/palette resources
/// (`consumed`) become empty ranges; sampling never reads them.
fn retain_resources(psb: &mut PsbFile, plain: Vec<u8>, consumed: &BTreeSet<u32>) -> Result<Vec<u8>> {
    let keep = |out: &mut Vec<u8>, range: &mut eluna::PsbResourceRange| -> Result<()> {
        let start = usize::try_from(range.offset).context("motion resource offset")?;
        let end = start
            .checked_add(usize::try_from(range.length).context("motion resource length")?)
            .filter(|end| *end <= plain.len())
            .context("motion resource range")?;
        range.offset = out.len() as u64;
        out.extend_from_slice(&plain[start..end]);
        Ok(())
    };
    let mut out = Vec::new();
    for (index, range) in psb.resources.iter_mut().enumerate() {
        if consumed.contains(&(index as u32)) {
            *range = eluna::PsbResourceRange { offset: 0, length: 0 };
        } else {
            keep(&mut out, range)?;
        }
    }
    for range in &mut psb.extra_resources {
        keep(&mut out, range)?;
    }
    Ok(out)
}
/// Decoded textures and the pixel/palette resource indices they consumed.
fn texture_resources(psb: &PsbFile, plain: &[u8]) -> Result<(Vec<MotionTexture>, BTreeSet<u32>)> {
    let mut consumed = BTreeSet::new();
    let sources = psb
        .root
        .field("source")
        .and_then(PsbValue::as_object)
        .context("motion source missing")?;
    let mut textures = BTreeMap::new();
    let mut total = 0usize;
    // KiriKiri/Windows PSBs (`spec` "krkr"/"win") keep 32-bit pixels in the
    // engine's in-memory BGRA order, like their ARGB palettes; other specs
    // store R, G, B, A.
    let bgra = matches!(psb.root.field_str("spec"), Some("krkr" | "win"));
    for (_, source) in sources {
        let entries: Vec<&PsbValue> = if let Some(t) = source.field("texture") {
            vec![t]
        } else {
            source
                .field("icon")
                .and_then(PsbValue::as_object)
                .map(|v| v.iter().map(|(_, v)| v).collect())
                .unwrap_or_default()
        };
        for icon in entries {
            let Some(resource) = icon.field_u32("pixel") else {
                continue;
            };
            if textures.contains_key(&resource) {
                continue;
            }
            let width = dimension(icon, "width")?;
            let height = dimension(icon, "height")?;
            total = total
                .checked_add(width as usize * height as usize * 4)
                .context("texture size overflow")?;
            ensure!(total <= MAX_BYTES, "motion decoded texture budget exceeded");
            let raw = psb
                .resource_bytes(plain, resource as usize)
                .context("missing motion pixel resource")?;
            let palette_index = icon.field_u32("pal");
            let palette = palette_index
                .map(|p| {
                    psb.resource_bytes(plain, p as usize)
                        .context("missing motion palette")
                })
                .transpose()?;
            // Decode straight into the shared buffer (one allocation, no
            // Vec-to-Arc copy of a texture that can reach 64 MiB).
            let mut rgba: Arc<[u8]> = std::iter::repeat_n(0u8, width as usize * height as usize * 4).collect();
            let out = Arc::get_mut(&mut rgba).context("motion texture buffer is shared")?;
            let codec = icon.field_str("compress");
            decode_pixels_into(raw, palette, width, height, codec, out)?;
            if bgra && palette.is_none() && !encoded_texture(codec) {
                for p in out.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
            }
            consumed.insert(resource);
            consumed.extend(palette_index);
            // Diagnostic: CRYSIRROR_MOTION_DUMP_TEXTURES=<dir> writes each
            // decoded texture as raw bytes (`<resource>-<w>x<h>.rgba`).
            if let Some(dir) = std::env::var_os("CRYSIRROR_MOTION_DUMP_TEXTURES") {
                let path = std::path::Path::new(&dir).join(format!("{resource}-{width}x{height}.rgba"));
                let _ = std::fs::write(path, &rgba);
            }
            textures.insert(
                resource,
                MotionTexture {
                    resource,
                    width,
                    height,
                    rgba,
                },
            );
        }
    }
    Ok((textures.into_values().collect(), consumed))
}
fn encoded_texture(codec: Option<&str>) -> bool {
    codec.is_some_and(|c| {
        ["png", "jpg", "jpeg", "webp", "bmp"]
            .iter()
            .any(|v| c.eq_ignore_ascii_case(v))
    })
}
/// Bounded RL decoder; malformed runs cannot allocate beyond declared image size.
pub fn decode_pixels(
    raw: &[u8],
    palette: Option<&[u8]>,
    width: u32,
    height: u32,
    compression: Option<&str>,
) -> Result<Vec<u8>> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .context("texture size overflow")?;
    ensure!(
        pixels > 0 && pixels <= MAX_BYTES / 4,
        "invalid motion texture size"
    );
    let mut out = vec![0; pixels * 4];
    decode_pixels_into(raw, palette, width, height, compression, &mut out)?;
    Ok(out)
}
/// [`decode_pixels`] into a caller-owned RGBA buffer of `width*height*4` bytes.
pub fn decode_pixels_into(
    raw: &[u8],
    palette: Option<&[u8]>,
    width: u32,
    height: u32,
    compression: Option<&str>,
    out: &mut [u8],
) -> Result<()> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .context("texture size overflow")?;
    ensure!(
        pixels > 0 && pixels <= MAX_BYTES / 4 && out.len() == pixels * 4,
        "invalid motion texture size"
    );
    let stride = if palette.is_some() { 1 } else { 4 };
    let expected = pixels * stride;
    // Palette indices are expanded afterwards; direct pixels land in `out`.
    let mut indices = Vec::new();
    let data: &mut [u8] = if palette.is_some() {
        indices.resize(expected, 0);
        &mut indices
    } else {
        out
    };
    match compression.filter(|v| !v.eq_ignore_ascii_case("raw") && !v.eq_ignore_ascii_case("none"))
    {
        Some(codec) if encoded_texture(Some(codec)) => {
            ensure!(
                palette.is_none()
                    && crysirror_image::encoded_dimensions_hint(raw) == Some([width, height]),
                "motion encoded texture dimensions"
            );
            let surface = crysirror_image::decode_standard(raw)?;
            ensure!(
                [surface.width, surface.height] == [width, height]
                    && surface.rgba.len() == expected,
                "motion decoded texture dimensions"
            );
            data.copy_from_slice(&surface.rgba);
        }
        Some(codec)
            if ["zlib", "deflate", "lz4"]
                .iter()
                .any(|c| codec.eq_ignore_ascii_case(c)) =>
        {
            eluna::psb::expand_texture(codec, raw, data)?;
        }
        None | Some("") => {
            ensure!(raw.len() == expected, "motion raw texture size mismatch");
            data.copy_from_slice(raw)
        }
        Some(codec) if codec.eq_ignore_ascii_case("RL") => {
            let mut cursor = 0;
            let mut at = 0;
            while cursor < raw.len() {
                let command = raw[cursor];
                cursor += 1;
                let repeat = command & 128 != 0;
                let count = if repeat {
                    (command & 127) as usize + 3
                } else {
                    command as usize + 1
                };
                let bytes = count * stride;
                ensure!(at + bytes <= expected, "motion RL exceeds declared size");
                let take = if repeat { stride } else { bytes };
                let unit = raw
                    .get(cursor..cursor + take)
                    .context("truncated motion RL stream")?;
                cursor += take;
                if repeat {
                    for chunk in data[at..at + bytes].chunks_exact_mut(stride) {
                        chunk.copy_from_slice(unit)
                    }
                } else {
                    data[at..at + bytes].copy_from_slice(unit)
                }
                at += bytes;
            }
            ensure!(at == expected, "motion RL size mismatch");
        }
        Some(codec) => bail!("unsupported motion texture compression {codec:?}"),
    }
    if let Some(palette) = palette {
        ensure!(
            palette.len().is_multiple_of(4)
                && indices.iter().all(|n| usize::from(*n) < palette.len() / 4),
            "motion pixel references an absent palette entry"
        );
        for (index, rgba) in indices.iter().zip(out.chunks_exact_mut(4)) {
            let p = &palette[*index as usize * 4..*index as usize * 4 + 4];
            rgba.copy_from_slice(&[p[2], p[1], p[0], p[3]])
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_runs_and_palette() {
        let mut p = vec![0; 1024];
        p[4..8].copy_from_slice(&[3, 5, 7, 9]);
        assert_eq!(
            decode_pixels(&[128, 1, 0, 0], Some(&p), 4, 1, Some("RL")).unwrap(),
            [7, 5, 3, 9, 7, 5, 3, 9, 7, 5, 3, 9, 0, 0, 0, 0]
        );
        assert!(decode_pixels(&[255, 0], Some(&p), 4, 1, Some("RL")).is_err());
        assert!(decode_pixels(&[128, 1, 2], None, 3, 1, Some("RL")).is_err());
    }
    #[test]
    fn clock_completion_and_intro_loop() {
        let mut c = MotionClock::new(MotionTiming {
            duration: 60.,
            loop_start: None,
        });
        assert!(!c.advance_ms(500.).unwrap());
        assert!(c.advance_ms(500.).unwrap());
        assert!(!c.advance_ms(500.).unwrap());
        assert_eq!(c.tick, 60.);
        let mut c = MotionClock::new(MotionTiming {
            duration: 60.,
            loop_start: Some(30.),
        });
        c.advance_ms(1750.).unwrap();
        assert_eq!(c.tick, 45.);
        assert!(c.playing);
    }
    #[test]
    #[ignore = "requires owner-provided MOTION_FILE, no game assets in repository"]
    fn external_motion_samples_to_engine_meshes() {
        let path = std::env::var("MOTION_FILE").unwrap();
        let bytes = std::fs::read(path).unwrap();
        let model = MotionModel::from_bytes(&bytes).unwrap();
        let object = std::env::var("MOTION_OBJECT").unwrap_or_else(|_| model.base_object().into());
        let animation = std::env::var("MOTION_NAME")
            .unwrap_or_else(|_| model.motions(&object).unwrap()[0].clone());
        let timing = model.timing(&object, &animation).unwrap();
        let mut populated = 0;
        let mut max_parts = 0;
        for i in 0..=10 {
            let frame = model
                .frame(
                    &object,
                    &animation,
                    timing.duration * i as f64 / 10.,
                    &BTreeMap::new(),
                    [1., 0., 0., 1., 0., 0.],
                    [1920., 1080.],
                    1.,
                )
                .unwrap();
            if !frame.parts.is_empty() {
                populated += 1
            }
            max_parts = max_parts.max(frame.parts.len());
        }
        assert!(populated > 0, "motion never emits engine geometry");
        eprintln!("motion {object}/{animation}: duration={} loop={:?} textures={} max_parts={max_parts} populated_samples={populated}",timing.duration,timing.loop_start,model.textures.len());
    }
    #[test]
    fn physics_snapshots_follow_the_controller_layout() {
        let rules = PsbValue::Object(vec![(
            "hairControl".into(),
            PsbValue::List(vec![PsbValue::Object(vec![("label".into(), PsbValue::String("tail".into())), ("var_lr".into(), PsbValue::String("lr".into()))])]),
        )]);
        let mut a = MotionControl::new();
        a.reset_physics_rules(Some(&rules), None);
        a.progress(2.).unwrap();
        let snap = a.physics_snapshot();
        assert_eq!((snap.controls.pend.len(), snap.pending_ticks), (1, 2.));
        let json = serde_json::to_string(&snap).unwrap();
        let mut b = MotionControl::new();
        b.reset_physics_rules(Some(&rules), None);
        b.restore_physics_snapshot(&serde_json::from_str(&json).unwrap()).unwrap();
        assert_eq!(b.physics_snapshot(), snap);
        assert!(MotionControl::new().restore_physics_snapshot(&snap).is_err());
    }
}

/// Bounded worker owner. Jobs hold immutable model snapshots; publishing and VM
/// callbacks stay on the caller's owner thread. Dropping a job cancels its work.
pub struct MotionWorkers(crysirror_tasks::TaskPool);
pub type MotionJob<T> = crysirror_tasks::Task<T>;
#[derive(Clone)]
pub struct MotionSample {
    pub edits: BTreeMap<String, eluna::emote::EmoteLayerEdit>,
    pub model: Arc<MotionModel>,
    pub object: String,
    pub animation: String,
    pub tick: f64,
    pub variables: BTreeMap<String, f32>,
    pub affine: [f32; 6],
    pub size: [f32; 2],
    pub opacity: f32,
    pub rgb: [u8; 3],
    /// Optional canvas-space silhouette radius and RGB.
    pub outline: Option<(f32, [u8; 3])>,
    /// Previous step or a sanitized cross-model join seed.
    pub previous: Option<Arc<EmoteStaticScene>>,
    /// Native alpha mask mode: clipping meshes apply their continuous alpha
    /// coverage. The stencil mode cuts coverage at 0.5.
    pub coverage_masks: bool,
}
/// One target's completed colour buffer, shared without retaining ancestors.
#[derive(Clone)]
pub struct MotionHistory {
    pub texture: crysirror_puppet::cpu_snapshot::SnapshotTexture,
    affine: [f32; 6],
}
impl MotionHistory {
    fn project(
        &self,
        sprite: &eluna::EmoteStaticSprite,
        part: &mut crysirror_puppet::FramePart,
    ) -> Result<()> {
        // Clip in the old canvas. Carry the destination vertices as temporary
        // interpolants, so rotation, reflection and partial bounds work without
        // an inverse matrix (the previous pose may even have zero scale).
        let [a, b, c, d, x, y] = self.affine;
        let [w, h] = self.texture.size.map(|n| n as f32);
        for (point, uv) in part.positions.iter_mut().zip(&mut part.uvs) {
            let u = sprite.left() + uv[0] * sprite.width;
            let v = sprite.top() + uv[1] * sprite.height;
            *uv = *point;
            *point = [a * u + c * v + x, b * u + d * v + y];
        }
        crysirror_puppet::clip_part_rect(part, [0., 0., w, h])?;
        for (point, uv) in part.positions.iter_mut().zip(&mut part.uvs) {
            std::mem::swap(point, uv);
            uv[0] /= w;
            uv[1] /= h;
        }
        part.id.insert_str(0, "feedback/");
        Ok(())
    }
}

/// A sampled frame and the step state that continues it.
pub struct MotionStep {
    pub frame: PuppetFrame,
    pub scene: Arc<EmoteStaticScene>,
    pub history: Option<MotionHistory>,
}
impl MotionWorkers {
    pub fn new() -> Result<Self> {
        Ok(Self(crysirror_tasks::TaskPool::new("motion", 2, 32)?))
    }
    pub fn load(&self, bytes: Vec<u8>) -> Result<MotionJob<Arc<MotionModel>>> {
        self.0.spawn(move |cancel| {
            cancel.check()?;
            let model = MotionModel::from_vec(bytes)?;
            cancel.check()?;
            Ok(Arc::new(model))
        })
    }
    pub fn sample(&self, sample: MotionSample) -> Result<MotionJob<MotionStep>> {
        self.sample_with_history(sample, None)
    }
    /// Use the last completed capture for this playback and target only.
    pub fn sample_with_history(
        &self,
        sample: MotionSample,
        history: Option<MotionHistory>,
    ) -> Result<MotionJob<MotionStep>> {
        self.0
            .spawn(move |cancel| Self::evaluate(sample, history, false, &|| cancel.check()))
    }
    /// Produce a CPU-readable canvas for a synchronous script capture. No
    /// renderer resources or window handles cross the worker boundary.
    pub fn capture(
        &self,
        sample: MotionSample,
        history: Option<MotionHistory>,
    ) -> Result<MotionHistory> {
        #[cfg(not(target_arch = "wasm32"))]
        let step = self
            .0
            .spawn(move |cancel| Self::evaluate(sample, history, true, &|| cancel.check()))?
            .wait()?;
        #[cfg(target_arch = "wasm32")]
        let step = Self::evaluate(sample, history, true, &|| Ok(()))?;
        step.history.context("missing motion canvas")
    }
    fn evaluate(
        sample: MotionSample,
        history: Option<MotionHistory>,
        capture: bool,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<MotionStep> {
        check()?;
        let (frame, scene) = sample.model.step_colored(
            &sample.object,
            &sample.animation,
            sample.tick,
            &sample.variables,
            sample.affine,
            sample.size,
            sample.opacity,
            sample.previous.as_deref(),
            sample.rgb,
            &sample.edits,
            history.as_ref(),
        )?;
        let mut frame = frame;
        if frame.layers.is_empty() {
            frame.coverage_masks = sample.coverage_masks;
        } else {
            let textures = frame.textures.clone();
            frame.bind_layers(&textures, sample.coverage_masks);
        }
        frame.validate()?;
        if let Some((radius, rgb)) = sample.outline {
            outline::apply(&mut frame, radius, rgb)?;
        }
        check()?;
        let history = if capture || scene.sprites.iter().any(|s| s.feedback_history) {
            use crysirror_puppet::cpu_snapshot::{MeshSnapshot, SnapshotTexture};
            let mut textures: Vec<_> = sample
                .model
                .textures()
                .iter()
                .map(|t| SnapshotTexture {
                    size: [t.width, t.height],
                    rgba: t.rgba.clone(),
                })
                .collect();
            if frame.textures.len() > textures.len() {
                textures.push(history.context("missing previous motion capture")?.texture);
            }
            let size = sample.size.map(|v| v.ceil() as u32);
            let image = MeshSnapshot::new(frame.clone(), textures)?.render(size, check)?;
            Some(MotionHistory {
                texture: SnapshotTexture {
                    size,
                    rgba: image.rgba.into(),
                },
                affine: sample.affine,
            })
        } else {
            None
        };
        check()?;
        Ok(MotionStep {
            frame,
            scene: Arc::new(scene),
            history,
        })
    }
}

/// Timeline, variable-transition and physics state of one motion player.
///
/// [`MotionControl`]'s physics state for a save (`serde`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MotionPhysicsSnapshot {
    pub controls: crysirror_puppet_physics::emote::EmotePhysicsSnapshot,
    pub pending_ticks: f32,
}

/// The shared E-mote control runtime ([`eluna::ElunaPlayer`]) evaluates the
/// model's `metadata.timelineControl` tracks (several at once, main and
/// difference, with blend-ratio transitions and fades), timed variable
/// writes and the physics/wind controllers. Its evaluated variables are the
/// variables a [`MotionSample`] is sampled with; nothing here draws.
#[derive(Clone)]
pub struct MotionControl {
    player: eluna::ElunaPlayer,
    /// Ticks progressed since the last published pose, for the physics pass.
    physics_ticks: f32,
    has_physics: bool,
}
impl Default for MotionControl {
    fn default() -> Self {
        Self::new()
    }
}
impl MotionControl {
    /// A player without a model: plain variables only.
    pub fn new() -> Self {
        Self {
            player: eluna::ElunaPlayer::from_scene(EmoteStaticScene::empty(String::new())),
            physics_ticks: 0.,
            has_physics: false,
        }
    }
    /// The model's declared variables, timelines and control pipeline, all at
    /// their authored defaults with no timeline playing.
    pub fn for_model(model: &MotionModel) -> Self {
        let psb = model.psb();
        let pipeline = eluna::collect_emote_runtime_pipeline(psb);
        let has_physics = !pipeline.physics_controls.is_empty();
        Self {
            player: eluna::ElunaPlayer::from_scene_variables_timelines_runtime(
                EmoteStaticScene::empty(model.base_object()),
                eluna::collect_emote_variables(psb),
                eluna::collect_emote_timelines(psb),
                pipeline,
            ),
            physics_ticks: 0.,
            has_physics,
        }
    }
    pub fn player(&self) -> &eluna::ElunaPlayer {
        &self.player
    }
    pub fn player_mut(&mut self) -> &mut eluna::ElunaPlayer {
        &mut self.player
    }
    /// Advance timelines, variable transitions and the non-physics
    /// controllers. Physics runs when the next sampled pose is published.
    pub fn progress(&mut self, ticks: f32) -> Result<()> {
        ensure!(ticks.is_finite() && ticks >= 0., "invalid motion control delta");
        self.player.progress_ticks_without_physics(ticks);
        // One physics pass covers at most the driver's per-update cap.
        let cap = eluna::milliseconds_to_emote_ticks(eluna::EMOTE_UPDATE_MS_CAP);
        self.physics_ticks = (self.physics_ticks + ticks).min(cap);
        Ok(())
    }
    /// Keep pose scheduling in sync with replacement physics rules.
    pub fn reset_physics_rules(&mut self, script: Option<&PsbValue>, model: Option<&MotionModel>) {
        let authored = model.and_then(|m| m.psb().root.field("metadata"));
        self.player.reset_physics_rules(script, authored);
        self.has_physics = !self.player.runtime_pipeline().physics_controls.is_empty();
        self.physics_ticks = 0.;
    }
    /// The physics integrators and the ticks waiting for the next pose.
    pub fn physics_snapshot(&self) -> MotionPhysicsSnapshot {
        MotionPhysicsSnapshot { controls: self.player.physics_snapshot(), pending_ticks: self.physics_ticks }
    }
    /// Restores a snapshot of the same model's controllers.
    pub fn restore_physics_snapshot(&mut self, s: &MotionPhysicsSnapshot) -> Result<()> {
        ensure!(s.pending_ticks.is_finite() && s.pending_ticks >= 0., "invalid motion physics snapshot");
        self.player.restore_physics_snapshot(&s.controls).map_err(anyhow::Error::msg)?;
        self.physics_ticks = s.pending_ticks;
        Ok(())
    }
    /// Variable values the next sample uses (mirror and clamp applied).
    pub fn variables(&self) -> BTreeMap<String, f32> {
        self.player.evaluated_variable_values()
    }
    /// Whether published poses feed a physics controller.
    pub fn needs_pose(&self) -> bool {
        self.has_physics && self.player.is_physics_enabled()
    }
    /// Publish a sampled pose: physics anchors follow it, then the solver
    /// runs for the ticks progressed since the previous publication (the
    /// driver's order: pose first, then physics, whose outputs drive the
    /// next pose).
    pub fn publish(&mut self, scene: &EmoteStaticScene) {
        let ticks = std::mem::take(&mut self.physics_ticks);
        if !self.needs_pose() {
            return;
        }
        self.player.replace_scene(scene.clone());
        self.player.evaluate_physics_for_current_scene(ticks);
    }
}

/// AARRGGBB player modulation. Retargeting starts from the current sample.
#[derive(Clone, Copy)]
pub struct MotionColor {
    from: [f32; 4],
    target: [u8; 4],
    elapsed: f32,
    duration: f32,
    easing: f32,
}
impl Default for MotionColor {
    fn default() -> Self {
        Self { from: [255., 128., 128., 128.], target: [255, 128, 128, 128], elapsed: 0., duration: 0., easing: 0. }
    }
}
impl MotionColor {
    pub fn set(&mut self, argb: u32, ticks: f32, easing: f32) {
        self.from = self.channels();
        self.target = argb.to_be_bytes();
        self.elapsed = 0.;
        self.duration = ticks.max(0.);
        self.easing = easing;
    }
    pub fn progress(&mut self, ticks: f32) {
        self.elapsed = (self.elapsed + ticks).min(self.duration);
    }
    fn channels(&self) -> [f32; 4] {
        if self.elapsed >= self.duration {
            return self.target.map(f32::from);
        }
        let t = eluna::runtime::preview_easing(self.elapsed / self.duration, self.easing);
        std::array::from_fn(|i| self.from[i] + (f32::from(self.target[i]) - self.from[i]) * t)
    }
    pub fn argb(&self) -> u32 {
        u32::from_be_bytes(self.channels().map(|v| v.round() as u8))
    }
}

#[test]
fn color_retargets_at_the_sampled_channels() {
    let mut c = MotionColor::default();
    c.set(0x7f0080ff, 10., 0.);
    c.progress(5.);
    assert_eq!(c.argb(), 0xbf4080c0);
    c.set(0xff808080, 2., 1.);
    assert_eq!(c.argb(), 0xbf4080c0);
    c.progress(2.);
    assert_eq!(c.argb(), 0xff808080);
}

/// One numeric motion channel. Retargeting samples the running curve first.
#[derive(Clone, Copy, Debug, Default)]
pub struct MotionChannel {
    start:f32, end:f32, elapsed:f32, duration:f32, ease:f32,
}
impl MotionChannel {
    pub fn constant(value:f32)->Self{Self{start:value,end:value,..Default::default()}}
    pub fn set(&mut self,value:f32,ticks:f32,ease:f32){
        *self=Self{start:self.value(),end:value,elapsed:0.,duration:ticks.max(0.),ease};
    }
    pub fn progress(&mut self,ticks:f32){self.elapsed=(self.elapsed+ticks).min(self.duration);}
    pub fn active(&self)->bool{self.elapsed<self.duration}
    pub fn value(&self)->f32{
        if !self.active(){return self.end}
        let t=eluna::runtime::preview_easing(self.elapsed/self.duration,self.ease);
        self.start+(self.end-self.start)*t
    }
}

/// Local pose followed by the caller's canvas mapping, with a final camera offset.
pub fn motion_affine(canvas:[f32;6], position:[f32;2], scale:[f32;2], radians:f32, shear:f32, camera:[f32;2])->[f32;6]{
    let [a,b,c,d,x,y]=canvas;
    let (sin,cos)=radians.sin_cos();
    let u=a*cos+c*sin;
    let v=b*cos+d*sin;
    [u*scale[0],v*scale[0],(u*shear-a*sin+c*cos)*scale[1],(v*shear-b*sin+d*cos)*scale[1],
     x+a*position[0]+c*position[1]+camera[0],y+b*position[0]+d*position[1]+camera[1]]
}
