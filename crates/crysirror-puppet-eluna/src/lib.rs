// SPDX-License-Identifier: MPL-2.0
//! The eluna E-mote player as a [`PuppetSource`] (ADR 0029).
//!
//! E-mote models are loaded from the owner's local PSB files with the
//! vendored eluna runtime (the same player the Siglus adapter uses). This
//! bridge only *supplies data* through the engine interface: frames,
//! parameters (E-mote variables) and motions (timelines). Packages never
//! contain PSB; [`crysirror_puppet::bake`] turns a source into the engine's
//! own rig format.
//!
//! Sprite geometry follows siglus_scene_vm `render_plan/emote.rs`
//! (`sprite_vertices`, `mesh_sprite_vertices`, `transform_sprite_point`,
//! `native_corner_color`, stencil chains) at the vendored commit; the
//! difference is that positions stay in model space instead of the Siglus
//! render-target clip space.
#![forbid(unsafe_code)]
pub mod inertia;
pub mod modulation;
pub mod motion;
pub use eluna::{derive_emote_key, emote_key_from_body, emote_key_from_header};
use anyhow::{bail, ensure, Context, Result};
use crysirror_puppet::{FramePart, MotionInfo, ParameterInfo, PartBlend, PlayOptions, PuppetFrame, PuppetSource};
use eluna::{EmoteDrawPass, EmoteStaticScene, EmoteStaticSprite, TimelinePlayMode};
pub mod player_runtime;
use player_runtime::EmoteRuntime;
pub use player_runtime::ElunaModel;
use std::collections::{HashMap, HashSet};

/// E-mote ticks per second (the player runs on a 60 Hz tick clock).
const TICKS_PER_SECOND: f32 = 60.;

/// What the bridge could not express in the engine frame model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BridgeDiagnostics {
    /// Feedback (previous-framebuffer) sprites, which have no texture.
    pub feedback_sprites: usize,
    /// Sprites whose texture resource was not decoded.
    pub missing_textures: usize,
    /// Mask chains mixing inside (phase 1) and outside (phase 2) masks;
    /// only the inside masks are kept.
    pub mixed_mask_chains: usize,
}

/// A CPU playback checkpoint; immutable model and texture storage remain shared.
#[derive(Clone)]
pub struct PlaybackCheckpoint { runtime: EmoteRuntime, pending_ms: f32 }

pub struct ElunaPuppet {
    runtime: EmoteRuntime,
    /// Model-space origin (bounds minimum at load) and canvas size.
    origin: [f32; 2],
    size: [f32; 2],
    /// Decoded texture resource indices, in engine texture order.
    textures: Vec<u32>,
    /// Fractional milliseconds not yet passed to the integer-ms player.
    pending_ms: f32,
    diagnostics: std::cell::Cell<BridgeDiagnostics>,
    parameter_offsets: std::collections::BTreeMap<String, f32>,
    parameter_batch: bool,
    parameter_batch_dirty: bool,
}

impl ElunaModel {
    /// Start at the authored neutral pose with independent timelines, physics and output.
    pub fn instantiate(&self) -> Result<ElunaPuppet> {
        ElunaPuppet::from_runtime(self.new_runtime()?)
    }
}

impl ElunaPuppet {
    pub fn model(&self) -> ElunaModel {
        self.runtime.model()
    }

    /// Fade the previous action out and the selected action in on the SDK clock.
    pub fn crossfade_indexed_action(&mut self, previous: Option<&str>, index: usize, ticks: f32, easing: f32) -> Result<String> {
        let name = self.runtime.indexed_timeline(index, false)
            .with_context(|| format!("unknown E-mote action index {index}"))?;
        self.runtime.crossfade_timelines(previous, &name, ticks, easing)?;
        Ok(name)
    }
    /// Coalesce parameter geometry updates until `end_parameter_batch`.
    /// Values remain readable immediately; render the puppet after ending the
    /// batch. Batches cannot nest. Checkpoint restores retain this boundary.
    pub fn begin_parameter_batch(&mut self) -> Result<()> {
        ensure!(!self.parameter_batch, "nested puppet parameter batch");
        self.parameter_batch = true;
        self.parameter_batch_dirty = false;
        Ok(())
    }

    /// End a parameter batch and evaluate its final geometry once.
    pub fn end_parameter_batch(&mut self) -> Result<()> {
        ensure!(self.parameter_batch, "puppet parameter batch is not open");
        self.parameter_batch = false;
        if std::mem::take(&mut self.parameter_batch_dirty) {
            self.runtime.commit_variables()?;
        }
        Ok(())
    }
    pub fn checkpoint(&self) -> PlaybackCheckpoint {
        PlaybackCheckpoint { runtime: self.runtime.clone(), pending_ms: self.pending_ms }
    }
    pub fn restore_checkpoint(&mut self, checkpoint: &PlaybackCheckpoint) {
        self.runtime = checkpoint.runtime.clone();
        self.pending_ms = checkpoint.pending_ms;
        self.parameter_offsets.clear();
    }
    /// Additive parameter values applied only while sampling a frame. Timelines and
    /// their interpolation targets retain their own unmodified state.
    pub fn set_parameter_offsets(&mut self, mut offsets: std::collections::BTreeMap<String, f32>) -> Result<()> {
        ensure!(offsets.values().all(|value| value.is_finite()), "non-finite puppet parameter offset");
        // Finished transitions commonly leave zero entries behind. They must
        // not cause a player clone and a second complete geometry evaluation.
        offsets.retain(|_, value| *value != 0.);
        self.parameter_offsets = offsets;
        Ok(())
    }
    /// Loads PSB sources (main file first) with an optional decryption key.
    pub fn from_psb(sources: &[&[u8]], key: Option<u32>) -> Result<Self> {
        Self::from_runtime(EmoteRuntime::from_psb_sources(sources, key)?)
    }

    fn from_runtime(runtime: EmoteRuntime) -> Result<Self> {
        let mut textures: Vec<u32> = runtime.decoded_textures().keys().copied().collect();
        textures.sort_unstable();
        let mut this = Self {
            runtime,
            origin: [0.; 2],
            size: [1.; 2],
            textures,
            pending_ms: 0.,
            diagnostics: Default::default(),
            parameter_offsets: Default::default(),
            parameter_batch: false,
            parameter_batch_dirty: false,
        };
        let scene = this.runtime.current_scene();
        let (min, max) = match scene.bounds {
            Some(b) => ([b.min_x, b.min_y], [b.max_x, b.max_y]),
            None => {
                let frame = this.frame_in_model_space()?;
                let mut lo = [f32::MAX; 2];
                let mut hi = [f32::MIN; 2];
                for p in frame.parts.iter().flat_map(|p| &p.positions) {
                    for c in 0..2 {
                        lo[c] = lo[c].min(p[c]);
                        hi[c] = hi[c].max(p[c]);
                    }
                }
                ensure!(lo[0] < hi[0] && lo[1] < hi[1], "E-mote model has no visible geometry at rest");
                (lo, hi)
            }
        };
        this.origin = min;
        this.size = [(max[0] - min[0]).max(1.), (max[1] - min[1]).max(1.)];
        Ok(this)
    }
    /// Model-space point at the frame's top-left corner.
    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }
    /// IEmotePlayer::IsAnimating: a timeline or variable transition is running.
    pub fn is_animating(&self) -> bool {
        self.runtime.is_settling()
    }
    pub fn diagnostics(&self) -> BridgeDiagnostics {
        self.diagnostics.get()
    }

    fn frame_in_model_space(&self) -> Result<PuppetFrame> {
        ensure!(!self.parameter_batch, "finish puppet parameter batch before sampling");
        let sampled = if self.parameter_offsets.is_empty() { None } else {
            let mut sampled = self.runtime.clone();
            let values = self.parameter_offsets.iter().filter_map(|(name, offset)| self.runtime.variable_value(name).map(|value| (name.clone(), value + offset))).collect::<Vec<_>>();
            sampled.set_variables_immediate(&values)?;
            Some(sampled)
        };
        let scene = sampled.as_ref().unwrap_or(&self.runtime).current_scene();
        self.frame_from_scene(scene, [128; 3])
    }

    fn frame_from_scene(&self, scene: &EmoteStaticScene, player_rgb: [u8; 3]) -> Result<PuppetFrame> {
        let texture_slot: HashMap<u32, u32> = self.textures.iter().enumerate().map(|(i, r)| (*r, i as u32)).collect();
        let mut diag = BridgeDiagnostics::default();
        let usable = |s: &EmoteStaticSprite, diag: &mut BridgeDiagnostics| {
            if s.feedback_history {
                diag.feedback_sprites += 1;
                return false;
            }
            if !texture_slot.contains_key(&s.texture_resource_index) {
                diag.missing_textures += 1;
                return false;
            }
            true
        };
        let layer_infos: HashMap<&[u64], &eluna::EmoteDrawFrameInfo> = scene
            .layer_states
            .iter()
            .map(|st| (st.draw_frame_info.native_draw_key.as_slice(), &st.draw_frame_info))
            .collect();
        // Each sprite's mask list comes from its own stencil chain.
        let mut parts: Vec<FramePart> = Vec::new();
        let mut mask_indices = HashMap::new();
        let mut pending_masks = Vec::new();
        let mut required = HashSet::new();
        for sprite in scene.sprites.iter().filter(|s| s.visible && s.opacity > 0.) {
            let is_mask = matches!(sprite.draw_frame_info.pass, EmoteDrawPass::MaskGeneration | EmoteDrawPass::StencilCompositeMask);
            if !usable(sprite, &mut diag) {
                continue;
            }
            let (inside, outside, empty_inside) = stencil_sources(scene, &layer_infos, sprite);
            if !inside.is_empty() && !outside.is_empty() {
                diag.mixed_mask_chains += 1;
            }
            let (masks, invert) = if inside.is_empty() { (outside, true) } else { (inside, false) };
            let i = parts.len();
            required.extend(masks.iter().cloned());
            pending_masks.push((i, masks, invert, empty_inside));
            let mut part = sprite_part(sprite, texture_slot[&sprite.texture_resource_index])?;
            part.visible = !is_mask;
            if !is_mask && player_rgb != [128; 3] && matches!(sprite.blend_mode, 0x10 | 0x118) {
                modulate_player_rgb(&mut part.colors, player_rgb);
            }
            if part.colors.iter().all(|c| c[3] == 1.) {
                mask_indices.insert(sprite.draw_frame_info.native_draw_key.as_slice(), i);
            }
            parts.push(part);
        }
        // The stencil replay samples geometry with unmodulated texture alpha.
        // Reuse opaque colour geometry. Fading or hidden contributors need a
        // separate mask mesh so the colour draw keeps its authored opacity.
        for sprite in &scene.sprites {
            let key = sprite.draw_frame_info.native_draw_key.as_slice();
            if required.contains(key) && !mask_indices.contains_key(key) && usable(sprite, &mut diag) {
                let mut mask = sprite_part(sprite, texture_slot[&sprite.texture_resource_index])?;
                mask.id.push_str("/stencil");
                mask.visible = false;
                mask.colors.fill([1.; 4]);
                mask_indices.insert(key, parts.len());
                parts.push(mask);
            }
        }
        let empty = pending_masks.iter().any(|(_, _, _, empty)| *empty).then(|| append_empty_stencil(&mut parts));
        for (i, keys, invert, empty_inside) in pending_masks {
            if let Some(index) = empty.filter(|_| empty_inside) {
                parts[i].masks = vec![index];
                parts[i].invert_mask = false;
                continue;
            }
            let masks: Vec<usize> = keys.iter().filter_map(|k| mask_indices.get(k.as_slice()).copied()).collect();
            parts[i].invert_mask = invert && !masks.is_empty();
            parts[i].masks = masks;
        }
        self.diagnostics.set(diag);
        Ok(PuppetFrame { layers: Vec::new(), stored_rgb: false, coverage_masks: false, size: self.size, parts, textures: self.texture_names() })
    }
}

/// An active inclusion scope with no contributing draws clears coverage to
/// zero. Keep the native color mesh and represent its empty mask explicitly
/// so both the fractional and binary render paths retain that draw boundary.
fn append_empty_stencil(parts: &mut Vec<FramePart>) -> usize {
    let index = parts.len();
    parts.push(FramePart {
        id: "__empty_stencil".into(), texture: 0, positions: Vec::new(), uvs: Vec::new(),
        indices: Vec::new(), colors: Vec::new(), blend: PartBlend::Normal, masks: Vec::new(),
        screen: Vec::new(),
        alpha_transfer: None,
        invert_mask: false, visible: false,
    });
    index
}

fn stencil_parent<'a>(
    info: &'a eluna::EmoteDrawFrameInfo,
    layers: &HashMap<&[u64], &'a eluna::EmoteDrawFrameInfo>,
) -> Option<&'a [u64]> {
    if let Some(key) = info.stencil_parent_native_key.as_deref() {
        return Some(key);
    }
    // The root of a nested motion inherits its host's mask path while its own
    // player has no local stencil owner. Resolve through that instance's host.
    let path = info.parent_mask_path.as_deref()?;
    for len in (1..info.native_draw_key.len()).rev() {
        let Some(host) = layers.get(&info.native_draw_key[..len]) else { continue };
        if host.layer_type == 3
            && let Some(key) = host.stencil_parent_native_key.as_deref()
            && let Some(owner) = layers.get(key)
            && owner.layer_type == 12 && owner.stencil_type & 4 != 0
            && owner.ready_to_draw && owner.path == path
        {
            return Some(key);
        }
    }
    None
}

/// Stencil chain of `sprite` as in siglus_scene_vm `stencil_groups_for_sprite`:
/// ancestors with phase 1 (inside) or 2 (outside), expanding composite masks.
fn stencil_sources(
    scene: &EmoteStaticScene,
    layer_infos: &HashMap<&[u64], &eluna::EmoteDrawFrameInfo>,
    sprite: &EmoteStaticSprite,
) -> (Vec<Vec<u64>>, Vec<Vec<u64>>, bool) {
    let (groups,empty_inside)=stencil_groups(scene,layer_infos,sprite);
    let mut inside=Vec::new();
    let mut outside=Vec::new();
    for (invert,keys) in groups{
        if invert{outside.extend(keys)}else{inside.extend(keys)}
    }
    (inside,outside,empty_inside)
}

fn stencil_groups(
    scene:&EmoteStaticScene,
    layer_infos:&HashMap<&[u64],&eluna::EmoteDrawFrameInfo>,
    sprite:&EmoteStaticSprite,
)->(Vec<(bool,Vec<Vec<u64>>)>,bool){
    let mut groups=Vec::new();
    let mut empty_inside=false;
    let mut cursor = stencil_parent(&sprite.draw_frame_info, layer_infos);
    let mut visited = HashSet::new();
    while let Some(key) = cursor {
        if !visited.insert(key) {
            break;
        }
        let Some(info) = layer_infos.get(key).copied() else { break };
        if matches!(info.stencil_phase, 1 | 2) {
            let sources = if (info.stencil_type & 4) != 0 {
                let members = scene.composite_mask_sources_by_key.get(&info.native_draw_key);
                if info.ready_to_draw && info.stencil_phase == 1 && members.is_some_and(Vec::is_empty) {
                    empty_inside = true;
                }
                members.cloned().unwrap_or_default()
            } else {
                vec![info.native_draw_key.clone()]
            };
            if !sources.is_empty(){groups.push((info.stencil_phase==2,sources));}
        }
        cursor = stencil_parent(info, layer_infos);
    }
    (groups,empty_inside)
}

fn part_id(s: &EmoteStaticSprite) -> String {
    let key: Vec<String> = s.draw_frame_info.native_draw_key.iter().map(u64::to_string).collect();
    format!("{}#{}", s.label.as_deref().unwrap_or(&s.motion_name), key.join("."))
}
fn corner_color(packed: u32, blend_mode: u32, opacity: f32) -> [f32; 4] {
    let c = |shift: u32| ((packed >> shift) & 0xff) as f32 / 255.;
    // The reference shader doubles the normalized vertex RGB. The common
    // 0x80 vertex byte therefore contributes 256/255; alpha has no gain.
    let gain = if blend_mode & 0xF0 == 0x10 { 2. } else { 1. };
    [c(24) * gain, c(16) * gain, c(8) * gain, (c(0) * opacity).clamp(0., 1.)]
}

// Windows modulate-2x normal and darken colour passes apply the player
// modulation twice and saturate the diffuse byte before shader doubling.
// Stencil, multiply and the layer's independent opacity keep their own data.
fn modulate_player_rgb(colors: &mut [[f32; 4]], rgb: [u8; 3]) {
    for vertex in colors {
        for (channel, gain) in vertex[..3].iter_mut().zip(rgb) {
            if gain != 128 {
                let byte = *channel * (255. / 2.);
                let factor = f32::from(gain) / 128.;
                *channel = (byte * factor * factor).clamp(0., 255.).floor() * (2. / 255.);
            }
        }
    }
}
fn bilerp(c: &[[f32; 4]; 4], u: f32, v: f32) -> [f32; 4] {
    let mut out = [0.; 4];
    for i in 0..4 {
        let top = c[0][i] + (c[1][i] - c[0][i]) * u;
        let bottom = c[2][i] + (c[3][i] - c[2][i]) * u;
        out[i] = top + (bottom - top) * v;
    }
    out
}
fn blend(mode: u32) -> PartBlend {
    // siglus_scene_vm native_blend_index / native_blend_state.
    match mode & 0xFF0F {
        // Buffered mode 0x108 takes the per-channel minimum against the
        // existing puppet colour and uses texture alpha as its strength.
        0x108 => PartBlend::Darken,
        0x102 => PartBlend::Overlay,
        0x103 => PartBlend::HardLight,
        0x105 => PartBlend::ColorDodge,
        // Unrecognized buffer flags use the native low-nibble operation.
        _ => match mode & 15 {
            1 => PartBlend::Add,
            2 | 5 => PartBlend::Subtract,
            3 => PartBlend::Multiply,
            4 => PartBlend::Screen,
            _ => PartBlend::Normal,
        },
    }
}
fn frame_blend(mode: u32, parameter: f32) -> Result<PartBlend> {
    if mode & 0xFF0F == 0x10c {
        ensure!(
            parameter.is_finite(),
            "nonfinite E-mote mosaic grid density"
        );
        let columns = std::num::NonZeroU32::new(parameter.round() as u32)
            .unwrap_or(std::num::NonZeroU32::MIN);
        Ok(PartBlend::Pixelate { columns })
    } else {
        Ok(blend(mode))
    }
}

fn sprite_part(s: &EmoteStaticSprite, texture: u32) -> Result<FramePart> {
    let corners = s.corner_colors.map(|color| corner_color(color, s.blend_mode, s.opacity));
    let (dx, dy) = match &s.mesh {
        Some(m) => (m.division_x.max(1) as usize, m.division_y.max(1) as usize),
        None => (1, 1),
    };
    let (mut positions, mut uvs, mut colors) = (Vec::new(), Vec::new(), Vec::new());
    for iy in 0..=dy {
        for ix in 0..=dx {
            let u = ix as f32 / dx as f32;
            let v = iy as f32 / dy as f32;
            positions.push(s.mesh_vertex(ix, iy));
            uvs.push([s.uv_left + (s.uv_right - s.uv_left) * u, s.uv_top + (s.uv_bottom - s.uv_top) * v]);
            colors.push(bilerp(&corners, u, v));
        }
    }
    let mut indices = Vec::with_capacity(dx * dy * 6);
    let row = (dx + 1) as u32;
    for y in 0..dy as u32 {
        for x in 0..dx as u32 {
            let tl = y * row + x;
            let (tr, bl, br) = (tl + 1, tl + row, tl + row + 1);
            indices.extend_from_slice(&[tl, bl, tr, tr, bl, br]);
        }
    }
    Ok(FramePart {
        id: part_id(s),
        texture,
        positions,
        uvs,
        indices,
        colors,
        blend: frame_blend(s.blend_mode, s.blend_parameter)?,
        masks: Vec::new(),
        screen: Vec::new(),
        alpha_transfer: s.draw_frame_info.stencil_wipe_enabled.then_some([
            s.draw_frame_info.stencil_wipe_scale,
            s.draw_frame_info.stencil_wipe_bias,
        ]),
        invert_mask: false,
        visible: true,
    })
}

impl PuppetSource for ElunaPuppet {
    fn size(&self) -> [f32; 2] {
        self.size
    }
    fn parameters(&self) -> Vec<ParameterInfo> {
        let mut out: Vec<ParameterInfo> = self
            .runtime
            .variable_infos()
            .into_iter()
            .map(|v| {
                let mut keys: Vec<f32> = v.frames.iter().map(|f| f.value).filter(|x| x.is_finite()).collect();
                keys.sort_by(f32::total_cmp);
                keys.dedup();
                let lo = v.min_value.or(keys.first().copied()).unwrap_or(v.default_value).min(v.default_value);
                let mut hi = v.max_value.or(keys.last().copied()).unwrap_or(v.default_value).max(v.default_value);
                if hi <= lo {
                    hi = lo + 1.;
                }
                ParameterInfo { id: v.name, min: lo, max: hi, default: v.default_value, keys }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
    fn motions(&self) -> Vec<MotionInfo> {
        self.runtime
            .timeline_summaries()
            .into_iter()
            .map(|t| MotionInfo {
                id: t.name,
                duration_ms: t.total_ticks.filter(|t| *t > 0.).map(|t| t * 1000. / TICKS_PER_SECOND),
                looping: t.looping,
            })
            .collect()
    }
    fn parameter_value(&self, id: &str) -> Option<f32> {
        self.runtime.variable_value(id)
    }
    fn set_parameter(&mut self, id: &str, value: f32, duration_ms: f32) -> Result<()> {
        ensure!(self.runtime.variable_value(id).is_some(), "unknown E-mote variable '{id}'");
        let ticks = duration_ms.max(0.) * TICKS_PER_SECOND / 1000.;
        if self.parameter_batch {
            self.runtime.stage_variable(id, value, ticks, 0.);
            self.parameter_batch_dirty = true;
            Ok(())
        } else {
            self.runtime.set_variable(id, value, ticks, 0.)
        }
    }
    /// E-mote variables are not latched: timelines keep writing them, so a
    /// release has nothing to undo.
    fn release_parameter(&mut self, id: &str) -> Result<()> {
        ensure!(self.runtime.variable_value(id).is_some(), "unknown E-mote variable '{id}'");
        Ok(())
    }
    fn play(&mut self, motion: &str, options: PlayOptions) -> Result<()> {
        let info = self.motions().into_iter().find(|m| m.id == motion).with_context(|| format!("unknown E-mote timeline '{motion}'"))?;
        if (options.weight - 1.).abs() > 1e-6 {
            bail!("E-mote timelines have no play weight; use 1.0");
        }
        let mode = TimelinePlayMode::ONCE.with_looping(options.looping.unwrap_or(info.looping));
        self.runtime.play_timeline_mode(motion, mode)
    }
    fn stop(&mut self, motion: &str) -> Result<()> {
        if motion.is_empty() {
            self.runtime.stop_all_timelines()
        } else {
            ensure!(self.motions().iter().any(|m| m.id == motion), "unknown E-mote timeline '{motion}'");
            self.runtime.stop_timeline(motion)
        }
    }
    fn advance(&mut self, dt_ms: f32) -> Result<()> {
        ensure!(dt_ms.is_finite() && dt_ms >= 0., "invalid time step");
        if dt_ms == 0. {
            return self.runtime.progress_ms(0);
        }
        self.pending_ms += dt_ms;
        let whole = self.pending_ms.floor();
        self.pending_ms -= whole;
        let mut left = whole as i64;
        while left > 0 {
            let step = left.min(i32::MAX as i64) as i32;
            self.runtime.progress_ms(step)?;
            left -= step as i64;
        }
        Ok(())
    }
    fn frame(&self) -> Result<PuppetFrame> {
        let mut f = self.frame_in_model_space()?;
        for p in &mut f.parts {
            for v in &mut p.positions {
                v[0] -= self.origin[0];
                v[1] -= self.origin[1];
            }
        }
        Ok(f)
    }
    fn texture_names(&self) -> Vec<String> {
        self.textures.iter().map(|r| format!("emote-resource-{r}")).collect()
    }
    fn texture_rgba(&self, index: u32) -> Option<(u32, u32, Vec<u8>)> {
        let r = self.textures.get(index as usize)?;
        let t = self.runtime.decoded_textures().get(r)?;
        Some((t.width, t.height, t.rgba.as_ref().clone()))
    }
}

/// Unparameterized engine blend for a native E-mote `bm` value.
/// Frame publication additionally resolves effects using the authored `bp`.
pub fn blend_for_native_mode(mode: u32) -> PartBlend {
    blend(mode)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modulate2x_doubles_normalized_rgb_without_doubling_vertex_alpha() {
        let color = 0x8040_ff80;
        let doubled = corner_color(color, 0x10, 0.5);
        assert_eq!(doubled, [256. / 255., 128. / 255., 2., 64. / 255.]);
        assert_eq!(corner_color(color, 0, 0.5), [128. / 255., 64. / 255., 1., 64. / 255.]);
    }
    #[test]
    fn native_blend_modes_map_to_engine_blends() {
        assert_eq!(blend_for_native_mode(0), PartBlend::Normal);
        assert_eq!(blend_for_native_mode(1), PartBlend::Add);
        assert_eq!(blend_for_native_mode(2), PartBlend::Subtract);
        assert_eq!(blend_for_native_mode(5), PartBlend::Subtract);
        assert_eq!(blend_for_native_mode(3), PartBlend::Multiply);
        assert_eq!(blend_for_native_mode(0x118), PartBlend::Darken);
        assert_eq!(blend_for_native_mode(0x108), PartBlend::Darken);
        assert_eq!(blend_for_native_mode(0x105), PartBlend::ColorDodge);
        assert_eq!(blend_for_native_mode(0x115), PartBlend::ColorDodge);
        assert_eq!(blend_for_native_mode(0x112), PartBlend::Overlay);
        assert_eq!(blend_for_native_mode(0x113), PartBlend::HardLight);
        assert_eq!(blend_for_native_mode(4), PartBlend::Screen);
        // High nibble 0x10 (MODULATE2X) does not change the equation.
        assert_eq!(blend_for_native_mode(0x11), PartBlend::Add);
    }
    #[test]
    fn native_pixelate_uses_the_authored_grid_density() {
        let mode = frame_blend(284, 52.).unwrap();
        assert_eq!(mode.pixel_cell(1280), Some(25));
        assert_eq!(mode.pixel_cell(640), Some(13));
        assert!(frame_blend(284, 0.).is_err());
        assert!(frame_blend(284, f32::NAN).is_err());
    }
    #[test]
    fn invalid_psb_fails_visibly() {
        assert!(ElunaPuppet::from_psb(&[b"not a psb"], None).is_err());
    }
}
