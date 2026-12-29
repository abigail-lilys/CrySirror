// SPDX-License-Identifier: MPL-2.0
//! Engine E-mote player and immutable texture/draw resources.
//!
//! Eluna owns PSB parsing, timeline/physics state and native draw-list recovery.
//! This module only adapts the original Siglus object contract around it.

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
use std::cell::Cell;
use std::collections::HashMap;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, anyhow, bail};
use eluna::{EmotePlayerControl, EmoteStaticScene, EmoteTextureSource, TimelinePlayMode};

mod player;
mod puppet_api;
pub use puppet_api::EmoteTimelineSummary;

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
static NEXT_RENDER_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
thread_local! {
    static NEXT_RENDER_ID: Cell<u64> = Cell::new(1);
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn next_render_id() -> u64 {
    NEXT_RENDER_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn next_render_id() -> u64 {
    NEXT_RENDER_ID.with(|next| {
        let id = next.get();
        next.set(id.wrapping_add(1).max(1));
        id
    })
}

#[derive(Debug, Clone)]
pub struct EmoteDecodedTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct EmoteHitSurface {
    version: u64,
    width: u32,
    height: u32,
    alpha: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct EmoteRenderPacket {
    pub render_id: u64,
    pub version: u64,
    pub width: u32,
    pub height: u32,
    pub rep_x: f32,
    pub rep_y: f32,
    pub alpha_readback: bool,
    pub scene: Arc<EmoteStaticScene>,
    pub textures: Arc<HashMap<u32, EmoteDecodedTexture>>,
    hit_surface: Arc<RwLock<Option<EmoteHitSurface>>>,
}

impl EmoteRenderPacket {
    pub fn alpha_hit_test(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let Ok(surface) = self.hit_surface.read() else {
            return false;
        };
        let Some(surface) = surface.as_ref() else {
            return false;
        };
        if surface.version != self.version
            || surface.width != self.width
            || surface.height != self.height
        {
            return false;
        }
        let x = x as u32;
        let y = y as u32;
        if x >= surface.width || y >= surface.height {
            return false;
        }
        surface
            .alpha
            .get((y as usize) * (surface.width as usize) + x as usize)
            .copied()
            .unwrap_or(0)
            != 0
    }

    pub(crate) fn has_current_hit_surface(&self) -> bool {
        let Ok(surface) = self.hit_surface.read() else {
            return false;
        };
        surface.as_ref().is_some_and(|surface| {
            surface.version == self.version
                && surface.width == self.width
                && surface.height == self.height
        })
    }

    pub(crate) fn publish_hit_alpha(&self, alpha: Vec<u8>) {
        if alpha.len() != self.width as usize * self.height as usize {
            return;
        }
        let Ok(mut surface) = self.hit_surface.write() else {
            return;
        };
        if surface
            .as_ref()
            .is_some_and(|current| current.version > self.version)
        {
            return;
        }
        *surface = Some(EmoteHitSurface {
            version: self.version,
            width: self.width,
            height: self.height,
            alpha,
        });
    }
}

#[derive(Debug, Clone)]
struct PresentedPose {
    scene: Arc<EmoteStaticScene>,
    coord: [f32; 2],
    scale: f32,
    player_rgb: [u8; 3],
}

/// Immutable PSB resources from which independent puppet players can be created.
#[derive(Clone)]
pub struct ElunaModel {
    model: Arc<player::Model>,
    textures: Arc<HashMap<u32, EmoteDecodedTexture>>,
}

impl ElunaModel {
    pub(super) fn new_runtime(&self) -> Result<EmoteRuntime> {
        let player = player::Player::instantiate(Arc::clone(&self.model))?;
        Ok(EmoteRuntime::new_player(player, Arc::clone(&self.textures)))
    }
}

#[derive(Debug, Clone)]
pub struct EmoteRuntime {
    runtime: player::Player,
    presented: Option<PresentedPose>,
    player_rgb: [u8; 3],
    decoded_textures: Arc<HashMap<u32, EmoteDecodedTexture>>,
    render_id: u64,
    version: u64,
    hit_surface: Arc<RwLock<Option<EmoteHitSurface>>>,
}

impl EmoteRuntime {
    pub fn from_psb_bytes(data: &[u8], key: Option<u32>) -> Result<Self> {
        Self::from_psb_sources(&[data], key)
    }

    pub fn from_psb_sources(sources: &[&[u8]], key: Option<u32>) -> Result<Self> {
        let runtime = player::Player::from_sources(sources, key)
            .context("Eluna failed to create Emote runtime")?;
        let spec = runtime.schema().spec.as_deref();

        let mut decoded = HashMap::new();
        for source in runtime.schema().textures.values() {
            let bytes = runtime
                .texture_bytes(source.resource_index)
                .ok_or_else(|| {
                    anyhow!("missing Emote texture resource {}", source.resource_index)
                })?;
            let tex = decode_texture_source(source, bytes, spec).with_context(|| {
                format!(
                    "failed to decode Emote texture {} resource {}",
                    source.name, source.resource_index
                )
            })?;
            decoded.insert(source.resource_index, tex);
        }

        Ok(Self::new_player(runtime, Arc::new(decoded)))
    }

    fn new_player(runtime: player::Player, decoded_textures: Arc<HashMap<u32, EmoteDecodedTexture>>) -> Self {
        Self {
            runtime,
            presented: None,
            player_rgb: [128; 3],
            decoded_textures,
            render_id: next_render_id(),
            version: 1,
            hit_surface: Arc::new(RwLock::new(None)),
        }
    }

    pub(super) fn model(&self) -> ElunaModel {
        ElunaModel {
            model: Arc::clone(&self.runtime.model),
            textures: Arc::clone(&self.decoded_textures),
        }
    }

    pub fn clone_for_object(&self) -> Self {
        let mut cloned = self.clone();
        // C_elm_object::copy clones the player but creates a fresh render target.
        cloned.render_id = next_render_id();
        cloned.version = cloned.version.wrapping_add(1).max(1);
        cloned.hit_surface = Arc::new(RwLock::new(None));
        cloned
    }

    pub fn progress_ms(&mut self, ms: i32) -> Result<()> {
        if ms < 0 {
            return Ok(());
        }
        // Original `EmoteUpdate`: player->Progress(ms * 60 / 1000). Do not use
        // Eluna's RAF-capped helper here; Siglus does not clamp this delta.
        self.progress_and_publish(ms as f32 * 60.0 / 1000.0)
    }

    fn progress_and_publish(&mut self, ticks: f32) -> Result<()> {
        self.runtime
            .progress_ticks(ticks)
            .context("Eluna Emote Progress failed")?;
        let player = &self.runtime.inner;
        self.presented = Some(PresentedPose {
            scene: player.shared_scene(),
            coord: player.coord(),
            scale: player.scale(),
            player_rgb: self.player_rgb,
        });
        self.bump_version();
        Ok(())
    }

    pub fn set_face_talk(&mut self, value: f32) -> Result<()> {
        self.runtime
            .inner
            .set_variable_immediate("face_talk", value);
        self.runtime
            .rebuild_scene(0.0)
            .context("Eluna SetVariable(face_talk) failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn play_timeline(&mut self, name: &str, option: i64) -> Result<()> {
        self.runtime
            .play_timeline(name, TimelinePlayMode::from_flags(option as u32))
            .with_context(|| format!("Eluna PlayTimeline({name:?}, {option}) failed"))?;
        self.bump_version();
        Ok(())
    }

    /// Mirrors the no-argument IEmotePlayer::StopTimeline overload used by
    /// Siglus: Eluna represents it as an empty timeline name.
    pub fn stop_all_timelines(&mut self) -> Result<()> {
        self.runtime.inner.stop_timeline("");
        self.runtime
            .progress_ticks(0.0)
            .context("Eluna StopTimeline() failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn stop_timeline(&mut self, name: &str) -> Result<()> {
        self.runtime.inner.stop_timeline(name);
        self.runtime
            .progress_ticks(0.0)
            .with_context(|| format!("Eluna StopTimeline({name:?}) failed"))?;
        self.bump_version();
        Ok(())
    }

    pub(super) fn crossfade_timelines(&mut self, previous: Option<&str>, next: &str, ticks: f32, easing: f32) -> Result<()> {
        anyhow::ensure!(ticks.is_finite() && ticks >= 0. && easing.is_finite(), "invalid E-mote fade");
        if let Some(previous) = previous {
            self.runtime.inner.fade_out_timeline(previous, ticks, easing);
        }
        self.runtime.inner.fade_in_timeline(next, ticks, easing);
        Ok(())
    }

    pub fn is_animating(&self) -> bool {
        self.runtime.inner.is_animating()
    }

    /// See the inner player: true only for what will end by itself.
    pub fn is_settling(&self) -> bool {
        self.runtime.inner.is_settling()
    }

    pub fn pass(&mut self) -> Result<()> {
        self.runtime.inner.pass();
        self.runtime
            .rebuild_scene(0.0)
            .context("Eluna Pass failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn skip(&mut self) -> Result<()> {
        self.runtime.inner.skip();
        self.runtime
            .rebuild_scene(0.0)
            .context("Eluna scene rebuild after Skip failed")?;
        self.bump_version();
        Ok(())
    }

    pub fn packet(
        &self,
        width: i64,
        height: i64,
        rep_x: i64,
        rep_y: i64,
        alpha_readback: bool,
    ) -> Arc<EmoteRenderPacket> {
        Arc::new(EmoteRenderPacket {
            render_id: self.render_id,
            version: self.version,
            width: width.max(1).min(u32::MAX as i64) as u32,
            height: height.max(1).min(u32::MAX as i64) as u32,
            rep_x: rep_x as f32,
            rep_y: rep_y as f32,
            alpha_readback,
            scene: self.runtime.inner.shared_scene(),
            textures: self.decoded_textures.clone(),
            hit_surface: self.hit_surface.clone(),
        })
    }

    fn bump_version(&mut self) {
        self.version = self.version.wrapping_add(1).max(1);
    }
}

fn decode_texture_source(
    source: &EmoteTextureSource,
    bytes: &[u8],
    spec: Option<&str>,
) -> Result<EmoteDecodedTexture> {
    if source.format.as_deref().is_some_and(|format| format.eq_ignore_ascii_case("A8")) {
        // The native A8 shader takes RGB from the vertex and only samples
        // texture alpha. Encode the identity RGB multiplier for the shared
        // RGBA material; the D3D9 format's unused zero channels never enter it.
        anyhow::ensure!(source.compress.as_deref().is_none_or(str::is_empty), "unsupported compressed A8 texture");
        anyhow::ensure!(source.bit_count.unwrap_or(8) == 8, "invalid A8 bit depth");
        let len = crysirror_image::rgba_len(source.width, source.height)?;
        anyhow::ensure!(bytes.len() == len / 4, "A8 resource size differs from its dimensions");
        let mut rgba = vec![255; len];
        for (pixel, &alpha) in rgba.chunks_exact_mut(4).zip(bytes) {
            pixel[3] = alpha;
        }
        return Ok(EmoteDecodedTexture {
            width: source.width, height: source.height, rgba: Arc::new(rgba),
        });
    }
    if source.format.as_deref().is_some_and(|format| format.eq_ignore_ascii_case("DXT5"))
        && source.compress.as_deref().is_none_or(str::is_empty)
    {
        let image = crysirror_image::block_compressed::decode(
            crysirror_image::block_compressed::Block::Bc3, source.width, source.height, bytes,
        )?;
        return Ok(EmoteDecodedTexture {
            width: image.width, height: image.height, rgba: Arc::new(image.rgba),
        });
    }
    if source.format.as_deref().is_some_and(|format| format.eq_ignore_ascii_case("RGBA4444"))
        && source.compress.as_deref().is_none_or(str::is_empty)
    {
        // 16-bit little-endian A4R4G4B4 (the D3D9 layout behind the PSB name,
        // as RGBA8 is BGRA8 outside the big-endian specs); 4-bit channels
        // widen by ×17.
        let len = crysirror_image::rgba_len(source.width, source.height)?;
        anyhow::ensure!(bytes.len() == len / 2, "RGBA4444 resource size differs from its dimensions");
        let mut rgba = vec![0; len];
        for (pixel, word) in rgba.chunks_exact_mut(4).zip(bytes.chunks_exact(2)) {
            let v = u16::from_le_bytes([word[0], word[1]]);
            let ch = |shift: u16| ((v >> shift) & 0xf) as u8 * 17;
            pixel.copy_from_slice(&[ch(8), ch(4), ch(0), ch(12)]);
        }
        return Ok(EmoteDecodedTexture { width: source.width, height: source.height, rgba: Arc::new(rgba) });
    }
    let width = source.width.max(1);
    let height = source.height.max(1);
    let bit_count = source.bit_count.unwrap_or(32);
    if bit_count != 32 {
        bail!("unsupported Emote texture bit depth {bit_count}; expected 32-bit texture");
    }
    let expected = width as usize * height as usize * 4;

    let raw = if source
        .compress
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("RL"))
        .unwrap_or(false)
    {
        decode_rl(bytes, 4, expected)?
    } else if bytes.len() == expected {
        bytes.to_vec()
    } else {
        // Some PSB resources contain encoded PNG/BMP/DDS data rather than a
        // raw 32-bit plane. Reuse the project's mature image decoder.
        let image = crysirror_image::decode_standard(bytes)
            .context("Emote texture resource is neither raw RGBA/BGRA nor a decodable image")?;
        if image.width != width || image.height != height {
            bail!(
                "decoded Emote texture size {}x{} does not match metadata {}x{}",
                image.width,
                image.height,
                width,
                height
            );
        }
        return Ok(EmoteDecodedTexture {
            width,
            height,
            rgba: Arc::new(image.rgba),
        });
    };

    let format = source.format.as_deref().unwrap_or("");
    let spec_upper = spec.unwrap_or("").to_ascii_uppercase();
    let format_upper = format.to_ascii_uppercase();
    let big_rgba_spec = matches!(
        spec_upper.as_str(),
        "COMMON" | "EMS" | "VITA" | "PSP" | "PS3"
    );

    let mode = match format_upper.as_str() {
        "BERGBA8" => Raw32Mode::Rgba,
        "LERGBA8" | "BGRA8" | "ARGB8" | "A8R8G8B8" | "D3DFMTA8R8G8B8" => Raw32Mode::Bgra,
        "BGRX8" | "X8R8G8B8" | "D3DFMTX8R8G8B8" => Raw32Mode::Bgrx,
        "RGBX8" | "RGBX" => Raw32Mode::Rgbx,
        "RGBA" | "RGBA8" => {
            if big_rgba_spec {
                Raw32Mode::Rgba
            } else {
                Raw32Mode::Bgra
            }
        }
        _ => {
            if big_rgba_spec {
                Raw32Mode::Rgba
            } else {
                Raw32Mode::Bgra
            }
        }
    };

    let mut rgba = vec![0u8; expected];
    for (src, dst) in raw
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        match mode {
            Raw32Mode::Rgba => dst.copy_from_slice(src),
            Raw32Mode::Bgra => dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]),
            Raw32Mode::Bgrx => dst.copy_from_slice(&[src[2], src[1], src[0], 255]),
            Raw32Mode::Rgbx => dst.copy_from_slice(&[src[0], src[1], src[2], 255]),
        }
    }

    Ok(EmoteDecodedTexture {
        width,
        height,
        rgba: Arc::new(rgba),
    })
}

#[cfg(test)]
mod block_texture_tests {
    use super::*;
    #[test]
    fn a8_samples_preserve_alpha_and_reject_mismatched_payloads() {
        let source = EmoteTextureSource {
            name: "alpha plane".into(), resource_index: 0, width: 2, height: 2,
            format: Some("A8".into()), compress: None, bit_count: Some(8),
            icons: Default::default(),
        };
        let tex = decode_texture_source(&source, &[0, 17, 128, 255], Some("win")).unwrap();
        assert_eq!(tex.rgba.as_slice(), &[255,255,255,0, 255,255,255,17, 255,255,255,128, 255,255,255,255]);
        for len in [3, 5] {
            assert!(decode_texture_source(&source, &vec![0; len], Some("win")).is_err());
        }
    }
    #[test]
    fn dxt5_texture_uses_bc3_alpha_and_rejects_a_short_block() {
        let source = EmoteTextureSource {
            name: "test".into(), resource_index: 0, width: 4, height: 4,
            format: Some("DXT5".into()), compress: None, bit_count: None,
            icons: Default::default(),
        };
        let mut block = [0u8; 16];
        block[0] = 127;
        block[8..10].copy_from_slice(&0xf800_u16.to_le_bytes());
        let tex = decode_texture_source(&source, &block, Some("win")).unwrap();
        assert_eq!(&tex.rgba[..4], &[255, 0, 0, 127]);
        assert!(decode_texture_source(&source, &block[..15], Some("win")).is_err());
    }
}

#[derive(Clone, Copy)]
enum Raw32Mode {
    Rgba,
    Bgra,
    Bgrx,
    Rgbx,
}

fn decode_rl(bytes: &[u8], align: usize, expected: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    let mut pos = 0usize;
    while pos < bytes.len() && out.len() < expected {
        let cmd = bytes[pos];
        pos += 1;
        if cmd & 0x80 != 0 {
            let count = ((cmd ^ 0x80) as usize) + 3;
            if pos + align > bytes.len() {
                bail!("truncated Emote RL repeat command");
            }
            let unit = &bytes[pos..pos + align];
            pos += align;
            for _ in 0..count {
                out.extend_from_slice(unit);
            }
        } else {
            let count = (cmd as usize) + 1;
            let len = count
                .checked_mul(align)
                .ok_or_else(|| anyhow!("Emote RL literal length overflow"))?;
            if pos + len > bytes.len() {
                bail!("truncated Emote RL literal command");
            }
            out.extend_from_slice(&bytes[pos..pos + len]);
            pos += len;
        }
        if out.len() > expected {
            bail!("Emote RL output exceeds expected texture size");
        }
    }
    if out.len() != expected {
        bail!(
            "Emote RL output size mismatch: got {}, expected {}",
            out.len(),
            expected
        );
    }
    Ok(out)
}

#[cfg(test)]
mod resident_model_tests {
    use super::*;
    use crate::ElunaPuppet;

    #[test]
    #[ignore = "requires installed dynamic CG models in KIMATEN_CG_MODELS"]
    fn independent_players_share_decoded_textures_and_reset_all_playback_state() -> Result<()> {
        let directory = std::env::var_os("KIMATEN_CG_MODELS").context("local CG models")?;
        let bytes = std::fs::read(std::path::PathBuf::from(directory).join("HG010800_1.PSB"))?;
        let mut outgoing = ElunaPuppet::from_psb(&[&bytes], crate::emote_key_from_header(&bytes))?;
        let old_action = outgoing.crossfade_indexed_action(None, 1, 0., 0.)?;
        outgoing.set_windows_player_rgb([60, 90, 120]);
        outgoing.advance_windows_sdk_ms(917)?;
        let recipe = outgoing.model();
        let mut incoming = recipe.instantiate()?;
        assert!(Arc::ptr_eq(&outgoing.runtime.runtime.model, &incoming.runtime.runtime.model));
        assert!(Arc::ptr_eq(&outgoing.runtime.decoded_textures, &incoming.runtime.decoded_textures));
        assert!(!Arc::ptr_eq(&outgoing.runtime.hit_surface, &incoming.runtime.hit_surface));
        assert_ne!(outgoing.runtime.render_id, incoming.runtime.render_id);
        assert_eq!(incoming.runtime.player_rgb, [128; 3]);
        assert!(!incoming.is_sdk_timeline_playing(&old_action));
        let outgoing_frame = outgoing.frame_on_canvas([1280., 720.])?;
        incoming.crossfade_indexed_action(None, 0, 0., 0.)?;
        incoming.play_indexed_overlay(3)?;
        incoming.advance_windows_sdk_ms(0)?;
        incoming.advance_windows_sdk_ms(233)?;
        assert_eq!(outgoing.frame_on_canvas([1280., 720.])?, outgoing_frame);
        drop(outgoing);
        incoming.frame_on_canvas([1280., 720.])?.validate()?;
        Ok(())
    }
}
