//! The first room sequence uses one centred E-mote plane. Keep its two
//! character views client-owned and prepare models away from the VM thread.
use anyhow::{Context, Result};
use crysirror_core::{image_processing::RgbaImage, service::HostServices, state::ClientId};
use crysirror_puppet::PuppetSource;
use crysirror_puppet_eluna::{ElunaModel, ElunaPuppet, emote_key_from_header};
use crysirror_tasks::{Task, TaskPool};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

const LAYER: u32 = 90;

/// The host plane number only namespaces layer IDs and uploaded textures.
/// A message bank has a fixed window origin. CG players use their PSB bounds.
fn coordinates(
    fixed: Option<[f32; 2]>,
    scene: &super::story::Scene,
    viewer: Option<&super::viewer::Viewer>,
    cg_origin: impl FnOnce() -> Result<[f32; 2]>,
) -> Result<[f32; 2]> {
    if let Some(origin) = fixed { return Ok(origin); }
    if scene.cg_load_pc.is_some() { return cg_origin(); }
    let y = viewer.map_or_else(|| scene.model_origin_y(), |v| v.model_origin_y());
    Ok([scene.standing_x(), y - super::profile::CANVAS[1] as f32 * 0.5])
}

// Bound the native 1.1-tick procedural substeps in a single VM visit. A
// continuing model retains its playback cursor and consumes the rest later.
const MAX_PLAYBACK_STEP_MS: u64 = 10_000;

fn playback_sample(last_ms: u64, sampled_ms: u64, continuing: bool) -> (u64, u64) {
    if !continuing || sampled_ms < last_ms {
        return (sampled_ms, 0);
    }
    let elapsed = (sampled_ms - last_ms).min(MAX_PLAYBACK_STEP_MS);
    (last_ms + elapsed, elapsed)
}
struct Model {
    puppet: ElunaPuppet,
    textures: Vec<String>,
    images: Vec<Arc<RgbaImage>>,
}
pub(crate) struct ResidentModel {
    source: ElunaModel,
    images: Vec<Arc<RgbaImage>>,
}

struct Prepared {
    puppet: ElunaPuppet,
    textures: Vec<Arc<RgbaImage>>,
}

fn advance_pose(
    puppet: &mut ElunaPuppet,
    elapsed_ms: u64,
    main: &mut Option<String>,
    pending_idle: &mut Option<usize>,
) -> Result<()> {
    puppet.advance_windows_sdk_ms(elapsed_ms)?;
    // The native standing object queries its current track after Progress.
    // The new idle command takes effect on a subsequent pose publication.
    if let Some(idle) = *pending_idle
        && main.as_deref().is_none_or(|label| !puppet.is_sdk_timeline_playing(label))
    {
        *main = Some(puppet.crossfade_indexed_action(main.as_deref(), idle, 24., 1.)?);
        *pending_idle = None;
    }
    Ok(())
}
#[derive(Default)]
pub struct Portrait {
    plane: u8,
    pub(super) emote_task_due: Option<bool>,
    pub(super) layer_changed: bool,
    fixed_origin: Option<[f32; 2]>,
    // Message-window banks continue evaluating while only the selected bank draws.
    sample_only: bool,
    layer_present: bool,
    cache: BTreeMap<String, Model>,
    pending: Option<(String, Task<Prepared>)>,
    shown: Option<String>,
    last_mouth: f32,
    applied: (Option<usize>, Option<usize>),
    applied_pose_pc: Option<usize>,
    applied_idle: Option<(usize, Option<usize>)>,
    pending_idle: Option<usize>,
    action_label: Option<String>,
    face_label: Option<String>,
    last_ms: u64,
    last_view: Option<(u64, f32)>,
    applied_overlays: [Option<usize>; 2],
    overlays: [Option<String>; 2],
    animation: bool,
    cg_generation: Option<usize>,
    cg_face_pc: Option<usize>,
    player_gain: Option<u8>,
    applied_gain: Option<u8>,
}
impl Portrait {
    pub(crate) fn alternate_plane() -> Self {
        Self { plane: 1, ..Default::default() }
    }
    pub(crate) fn cg_plane(slot: usize) -> Self {
        Self { plane: 6 + slot as u8, ..Default::default() }
    }
    pub(crate) fn message_plane(slot: u8) -> Self {
        Self { plane: 2 + slot, fixed_origin: Some([-542., 400.]), ..Default::default() }
    }
    pub(crate) fn contains(&self, member: &str) -> bool {
        self.cache.contains_key(member)
    }
    pub(crate) fn resident_model(&self, member: &str) -> Option<ResidentModel> {
        let model = self.cache.get(member)?;
        Some(ResidentModel { source: model.puppet.model(), images: model.images.clone() })
    }

    pub(crate) fn prepare_instance(&mut self, member: String, model: ResidentModel, pool: &TaskPool) -> Result<()> {
        let worker = pool.spawn(move |cancel| {
            cancel.check()?;
            let puppet = model.source.instantiate()?;
            cancel.check()?;
            Ok(Prepared { puppet, textures: model.images })
        })?;
        self.pending = Some((member, worker));
        Ok(())
    }

    pub(crate) fn release(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.pending.take();
        self.cg_generation = None;
        self.shown = None;
        if self.layer_present {
            host.submit_engine(client, 1, &serde_json::to_vec(&json!({
                "layers":[{"op":"remove","id":self.layer()}]
            }))?)?;
        }
        self.layer_present = false;
        for model in std::mem::take(&mut self.cache).into_values() {
            for texture in model.textures { host.release_image_resource(client, &texture)?; }
        }
        self.action_label = None;
        self.face_label = None;
        self.overlays = [None, None];
        Ok(())
    }
    /// Group 40/31 drops the preload store. Live model references stay valid.
    pub(crate) fn clear_idle(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.pending.take();
        let retained = self.shown.as_ref().and_then(|name| self.cache.remove_entry(name));
        for model in std::mem::take(&mut self.cache).into_values() {
            for texture in model.textures { host.release_image_resource(client, &texture)?; }
        }
        self.cache.extend(retained);
        Ok(())
    }

    pub(crate) fn set_sampling_only(&mut self, hidden: bool) {
        self.sample_only = hidden;
    }
    pub(crate) fn message_composition(&self, host: &mut dyn HostServices, client: ClientId, previous: bool, alpha: u8) -> Result<()> {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":[
            {"op":"set_order","id":self.layer(),"order":[22,if previous {1} else {2}]},
            {"op":"set_opacity","id":self.layer(),"opacity":alpha}
        ]}))?)?;
        Ok(())
    }
    fn layer(&self) -> u32 {
        LAYER + u32::from(self.plane)
    }
    pub(crate) fn move_behind_incoming(&self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":[{
            "op":"set_order", "id":self.layer(), "order":[20,1]
        }]}))?)?;
        Ok(())
    }
    pub(crate) fn set_opacity(&self, host: &mut dyn HostServices, client: ClientId, opacity: u8) -> Result<()> {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":[{
            "op":"set_opacity", "id":self.layer(), "opacity":opacity
        }]}))?)?;
        Ok(())
    }
    pub fn active(&self) -> Option<&str> {
        self.shown.as_deref()
    }
    // The next action has not started while its speech resources load.
    // Keep the resident pose and do not charge the wait to the new action.
    pub(super) fn hold_for_voice(&mut self, now: u64) {
        self.last_ms = now;
        self.layer_changed = false;
    }
    pub(crate) fn set_player_gain(&mut self, gain: u8) {
        self.player_gain = (gain != 128).then_some(gain);
    }
    pub(crate) fn set_composition(&self, host: &mut dyn HostServices, client: ClientId, depth: i32, opacity: u8) -> Result<()> {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":[
            {"op":"set_order","id":self.layer(),"order":[20,depth]},
            {"op":"set_opacity","id":self.layer(),"opacity":opacity}
        ]}))?)?;
        Ok(())
    }
    fn publish_textures(
        &self,
        host: &mut dyn HostServices,
        client: ClientId,
        images: Vec<Arc<RgbaImage>>,
    ) -> Result<Vec<String>> {
        let mut paths = Vec::with_capacity(images.len());
        // Each publication mints a generation. Two live planes can resolve
        // their original pixels independently, including across a transition.
        let slot = 0x5200_0000 + u32::from(self.plane);
        for image in images {
            match host.publish_image_resource(client, slot, image) {
                Ok(upload) => paths.push(upload.path.relative().to_owned()),
                Err(error) => {
                    for path in &paths {
                        host.release_image_resource(client, path)?;
                    }
                    return Err(error.into());
                }
            }
        }
        Ok(paths)
    }

    pub fn sync(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
        scene: Option<&super::story::Scene>,
        page: Option<&super::story::Page>,
        viewer: Option<&super::viewer::Viewer>,
        animate: bool,
        prefetch: Option<&str>,
        continuing_speech: bool,
    ) -> Result<()> {
        self.layer_changed = false;
        let layer = self.layer();
        let wanted = scene.and_then(|scene| scene.portrait.as_deref());
        let cg_generation = scene.and_then(|scene| scene.cg_load_pc);
        let replacing_cg = self.cg_generation.is_some() && self.cg_generation != cg_generation;
        let rebind = self.shown.as_deref() != wanted || replacing_cg;
        // An in-place VO bank switch can overtake its asynchronous prefetch.
        // Retain the previous layer and its textures until we can replace it
        // in the same update. Explicit hides and CG changes remain immediate.
        let switching = rebind
            && !replacing_cg
            && !self.sample_only
            && self.layer_present
            && wanted.is_some()
            && wanted == prefetch;
        if self.layer_present && !switching && (rebind || self.sample_only) {
            host.submit_engine(
                client,
                1,
                &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":layer}]}))?,
            )?;
            self.layer_changed = true;
            self.layer_present = false;
        }
        if rebind && !switching {
            self.shown = None;
        }
        if replacing_cg {
            self.pending.take();
            for model in std::mem::take(&mut self.cache).into_values() {
                for texture in model.textures { host.release_image_resource(client, &texture)?; }
            }
            self.cg_face_pc = None;
        }
        self.cg_generation = cg_generation;
        if let Some((_, job)) = &mut self.pending
            && let Some(prepared) = job.try_take()?
        {
            let (path, _) = self.pending.take().unwrap();
            let textures = self.publish_textures(host, client, prepared.textures.clone())?;
            self.cache.insert(
                path,
                Model {
                    puppet: prepared.puppet,
                    images: prepared.textures,
                    textures,
                },
            );
        }
        let next = wanted
            .filter(|p| !self.cache.contains_key(*p))
            .or_else(|| prefetch.filter(|p| !self.cache.contains_key(*p)));
        if let Some(path) = next
            && self.pending.is_none()
        {
            // A cold VO crossfade has four message banks on a three-job pool.
            // Defer prefetch before eviction, storage access or decoding. The
            // owner keeps the wait live and polls again on the next update.
            let permit = match pool.reserve() {
                Ok(permit) => permit,
                Err(e)
                    if (switching || (wanted.is_none() && self.fixed_origin.is_some()))
                        && e.is::<crysirror_tasks::CapacityExceeded>() =>
                {
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            if self.cache.len() >= 2 {
                let victim = self
                    .cache
                    .keys()
                    .find(|key| Some(key.as_str()) != self.shown.as_deref())
                    .cloned()
                    .context("Silky portrait cache has no idle model")?;
                for tex in self.cache.remove(&victim).unwrap().textures {
                    host.release_image_resource(client, &tex)?;
                }
            }
            let storage = host.storage(client)?;
            let source = path.to_owned();
            let job = permit.spawn(move |cancel| {
                cancel.check()?;
                let bytes = super::profile::read(storage.as_ref(), &source, 32 << 20)?;
                let puppet = ElunaPuppet::from_psb(&[&bytes], emote_key_from_header(&bytes))
                    .with_context(|| format!("Silky portrait {source}"))?;
                cancel.check()?;
                let textures = (0..puppet.texture_names().len())
                    .map(|i| {
                        cancel.check()?;
                        let (width, height, pixels) = puppet.texture_rgba(i as u32)
                            .context("Silky puppet texture unavailable")?;
                        let image = RgbaImage::new(client, [width, height], pixels.into())?;
                        Ok(Arc::new(image))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Prepared { puppet, textures })
            })?;
            self.pending = Some((path.to_owned(), job));
        }
        let Some(path) = wanted else { return Ok(()) };
        let Some(model) = self.cache.get_mut(path) else {
            return Ok(());
        };
        let scene = scene.context("portrait scene missing")?;
        let changed = rebind || self.shown.is_none();
        let create_layer = !self.sample_only && !self.layer_present;
        let (now, elapsed) = playback_sample(
            self.last_ms,
            host.presentation_time_ms(),
            !changed && animate && self.animation,
        );
        let expression = (scene.pose, scene.face);
        let mouth = if continuing_speech
            && let Some(page) = page.filter(|p| !p.mouth.is_empty())
            && let Some(info) = host.audio_info(client, 1)?
            && info.source_playing
            && info.source_rate > 0
        {
            let tick = info.position_frames.saturating_mul(60) / u64::from(info.source_rate);
            usize::try_from(tick)
                .ok()
                .and_then(|i| page.mouth.get(i))
                .copied()
                .unwrap_or(0.)
        } else {
            0.
        };
        let view = viewer.map(|v| (v.revision, v.zoom));
        let [width, height] = super::profile::CANVAS;
        let scale = f32::from(scene.scale) / 100.;
        let coord = coordinates(self.fixed_origin, scene, viewer, || {
            super::dynamic_cg::initial_placement(&model.puppet)
        })?;
        let moved = model.puppet.set_placement(coord, scale)?;
        let view_changed = view != self.last_view;
        let replay = viewer.is_some() && view.map(|v| v.0) != self.last_view.map(|v| v.0);
        let new_main = changed
            || self.applied.0 != scene.pose
            || self.applied_pose_pc != scene.pose_pc
            || replay;
        let idle = scene.idle.map(|index| (index, scene.idle_pc));
        let updated = new_main || moved
            || self.applied.1 != scene.face || self.cg_face_pc != scene.cg_face_pc
            || self.applied_overlays != scene.overlays
            || self.applied_idle != idle
            || view_changed
            || animate != self.animation || self.player_gain != self.applied_gain;
        let mouth_changed = self.last_mouth != mouth;
        if changed {
            model.puppet.stop_sdk_timeline("")?;
            self.action_label = None;
            self.face_label = None;
            self.overlays = [None, None];
        }
        if new_main {
            if viewer.is_some()
                && (scene.pose.is_none()
                    || self.applied.0.is_some_and(super::viewer::Viewer::stops_before_switch))
                && let Some(previous) = self.action_label.take()
            {
                model.puppet.stop_sdk_timeline(&previous)?;
            }
            if let Some(index) = scene.pose {
                let label = model.puppet.crossfade_indexed_action(self.action_label.as_deref(), index, 24., 1.)?;
                self.action_label = Some(label);
            }
        }
        if new_main || self.applied_idle != idle {
            self.pending_idle = scene.idle;
        }
        self.applied_pose_pc = scene.pose_pc;
        self.applied_idle = idle;
        if changed || self.applied.1 != scene.face || self.cg_face_pc != scene.cg_face_pc {
            match scene.face {
                Some(index) => {
                    self.face_label = Some(model.puppet.replace_indexed_overlay(self.face_label.as_deref(), index)?);
                }
                None => {
                    if let Some(previous) = self.face_label.take() { model.puppet.stop_sdk_timeline(&previous)?; }
                }
            }
        }
        self.cg_face_pc = scene.cg_face_pc;
        for (slot, requested) in scene.overlays.into_iter().enumerate() {
            if changed || self.applied_overlays[slot] != requested {
                if let Some(label) = self.overlays[slot].take() {
                    model.puppet.stop_sdk_timeline(&label)?;
                }
                self.overlays[slot] = requested
                    .map(|index| model.puppet.play_indexed_overlay(index))
                    .transpose()?;
            }
        }
        self.applied_overlays = scene.overlays;
        self.applied = expression;
        // Eye and secondary-motion controllers keep ticking between MES messages,
        // including after a non-looping expression has settled.
        if !animate && !updated && !create_layer {
            self.last_ms = now;
            return Ok(());
        }
        if !updated && !create_layer && self.emote_task_due == Some(false) {
            return Ok(());
        }
        if !updated && !create_layer && now >= self.last_ms && elapsed < 16 {
            return Ok(());
        }
        if cg_generation.is_none() && (changed || mouth_changed) {
            model.puppet.set_sdk_variable("face_talk", mouth)?;
            self.last_mouth = mouth;
        }
        model.puppet.set_windows_player_rgb([self.player_gain.unwrap_or(128); 3]);
        self.applied_gain = self.player_gain;
        advance_pose(&mut model.puppet, elapsed, &mut self.action_label, &mut self.pending_idle)?;
        self.last_ms = now;
        self.last_view = view;
        self.animation = animate;
        self.shown = Some(path.to_owned());
        if self.sample_only { return Ok(()); }
        let mut frame = model.puppet.frame_on_canvas([width as f32, height as f32])?;
        frame.stored_rgb = true;
        frame.coverage_masks = true;
        frame.textures = model.textures.clone();
        if create_layer {
            let rect = [0, 0, width, height];
            host.submit_engine(client,1,&serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{
                "id":layer,"order":[20,if cg_generation.is_some() { 2 } else { 1 }],"rect":rect,"blend":{"stored_byte":{"mode":"alpha_over255"}},
                "paint":{"kind":"solid","color":[0,0,0,0]}}}]}))?)?;
        }
        host.present_puppet_frame(client, layer, &serde_json::to_vec(&frame)?)?;
        self.layer_changed = true;
        self.layer_present = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::playback_sample;

    #[test]
    fn main_and_recall_cg_planes_share_the_asset_origin_and_message_banks_keep_their_anchor() -> anyhow::Result<()> {
        let scene = crate::story::Scene { cg_load_pc: Some(42), ..Default::default() };
        for player in [super::Portrait::default(), super::Portrait::alternate_plane(),
            super::Portrait::cg_plane(0), super::Portrait::cg_plane(1)] {
            assert_eq!(super::coordinates(player.fixed_origin, &scene, None, || Ok([17., -23.]))?, [17., -23.]);
        }
        for slot in 0..4 {
            let message = super::Portrait::message_plane(slot);
            assert_eq!(super::coordinates(message.fixed_origin, &Default::default(), None,
                || panic!("a message bank must not query CG bounds"))?, [-542., 400.]);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires KIMATEN_PORTRAIT_MODELS with the original standing models"]
    fn corridor_main_keeps_its_idle_queued_while_the_sdk_reports_playing() -> anyhow::Result<()> {
        use super::{advance_pose, ElunaPuppet, emote_key_from_header};
        use anyhow::Context;
        let root = std::env::var_os("KIMATEN_PORTRAIT_MODELS").context("local standing models")?;
        let bytes = std::fs::read(std::path::Path::new(&root).join("TA00_H0007.PSB"))?;
        let mut puppet = ElunaPuppet::from_psb(&[&bytes], emote_key_from_header(&bytes))?;
        let mut main = Some(puppet.crossfade_indexed_action(None, 31, 24., 1.)?);
        let mut idle = Some(168);
        for _ in 0..150 {
            advance_pose(&mut puppet, 40, &mut main, &mut idle)?;
        }
        assert_eq!(main.as_deref(), Some("o2_001"));
        assert_eq!(idle, Some(168));
        puppet.stop_sdk_timeline("o2_001")?;
        advance_pose(&mut puppet, 0, &mut main, &mut idle)?;
        assert_eq!(main.as_deref(), Some("g4_000"));
        assert_eq!(idle, None);
        Ok(())
    }

    #[test]
    fn continuing_portrait_uses_the_whole_native_timer_interval() {
        assert_eq!(playback_sample(1_000, 1_016, true), (1_016, 16));
        assert_eq!(playback_sample(1_016, 1_266, true), (1_266, 250));
        assert_eq!(playback_sample(1_016, 1_841, true), (1_841, 825));
        assert_eq!(playback_sample(1_016, 1_841, false), (1_841, 0));
        assert_eq!(playback_sample(1_016, 1_000, true), (1_000, 0));
    }

    #[test]
    fn a_voice_load_does_not_age_the_next_action_or_remove_the_visible_player() {
        let mut portrait = super::Portrait {
            shown: Some("silky/data/LEFT.PSB".into()),
            layer_present: true,
            layer_changed: true,
            last_ms: 600,
            ..Default::default()
        };
        portrait.hold_for_voice(1144);
        assert_eq!(portrait.active(), Some("silky/data/LEFT.PSB"));
        assert!(portrait.layer_present && !portrait.layer_changed);
        assert_eq!(playback_sample(portrait.last_ms, 1144, true), (1144, 0));
        assert_eq!(playback_sample(portrait.last_ms, 1160, true), (1160, 16));
    }

    #[test]
    fn a_continuing_model_drains_a_large_interval_without_losing_time() {
        let target = 66_001;
        let mut cursor = 1_000;
        for _ in 0..6 {
            let (next, elapsed) = playback_sample(cursor, target, true);
            assert_eq!((next, elapsed), (cursor + 10_000, 10_000));
            cursor = next;
        }
        assert_eq!(playback_sample(cursor, target, true), (target, 5_001));
        assert_eq!(playback_sample(target, target, true), (target, 0));
        // A new model or restarted animation starts at the observed time.
        assert_eq!(playback_sample(cursor, target, false), (target, 0));
    }
}

#[cfg(test)]
mod texture_publication_tests {
    use super::{Arc, ClientId, HostServices, Portrait, RgbaImage};
    use crysirror_core::{
        Error, Result,
        image_processing::ImageResource,
        path::VfsPath,
        service::{FileSystem, UploadedImage},
        state::Command,
    };
    use crysirror_runtime::published_images::PublishedImages;

    #[derive(Default)]
    struct TextureHost {
        catalog: PublishedImages,
        published: Vec<(String, Arc<[u8]>)>,
        retired: Vec<String>,
        fail_at: Option<usize>,
    }

    impl FileSystem for TextureHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
            unreachable!()
        }
    }

    impl HostServices for TextureHost {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> Result<()> {
            unreachable!()
        }
        fn publish_image_resource(
            &mut self,
            owner: ClientId,
            id: u32,
            image: Arc<dyn ImageResource>,
        ) -> Result<UploadedImage> {
            if self.fail_at == Some(self.published.len()) {
                return Err(Error::Limit("test image budget"));
            }
            let pixels = image.rgba();
            let uploaded = self.catalog.publish(owner, id, image)?;
            self.published
                .push((uploaded.path.relative().to_owned(), pixels));
            Ok(uploaded)
        }
        fn release_image_resource(&mut self, owner: ClientId, path: &str) -> Result<()> {
            self.catalog.release(owner, path)?;
            self.retired.push(path.to_owned());
            Ok(())
        }
    }

    #[test]
    fn voice_bank_miss_keeps_the_visible_layer_until_the_replacement_is_ready() -> anyhow::Result<()>
    {
        let pool = crysirror_tasks::TaskPool::new("voice-bank", 1, 1)?;
        let _held = pool.reserve()?;
        let mut host = TextureHost::default();
        let mut plane = Portrait {
            shown: Some("silky/data/A.PSB".into()),
            layer_present: true,
            ..Default::default()
        };
        let scene = crate::story::Scene {
            portrait: Some("silky/data/B.PSB".into()),
            ..Default::default()
        };
        plane.sync(
            &mut host,
            ClientId(1),
            &pool,
            Some(&scene),
            None,
            None,
            true,
            Some("silky/data/B.PSB"),
            true,
        )?;
        assert_eq!(plane.active(), Some("silky/data/A.PSB"));
        assert!(plane.layer_present && !plane.layer_changed);
        assert!(plane.pending.is_none());
        Ok(())
    }

    #[test]
    fn model_textures_publish_distinct_owned_generations_and_roll_back_a_partial_batch()
    -> anyhow::Result<()> {
        let owner = ClientId(1);
        let pixels: Arc<[u8]> = Arc::from([12, 34, 56, 127]);
        let image = Arc::new(RgbaImage::new(owner, [1, 1], Arc::clone(&pixels))?);
        let plane = Portrait::cg_plane(1);
        let mut host = TextureHost::default();
        let paths = plane.publish_textures(
            &mut host,
            owner,
            vec![Arc::clone(&image), Arc::clone(&image)],
        )?;
        assert_ne!(paths[0], paths[1]);
        assert!(
            host.published
                .iter()
                .all(|(_, data)| Arc::ptr_eq(data, &pixels))
        );
        host.fail_at = Some(3);
        assert!(
            plane
                .publish_textures(&mut host, owner, vec![Arc::clone(&image), image])
                .is_err()
        );
        assert_eq!(host.retired, [host.published[2].0.clone()]);
        for path in paths {
            host.release_image_resource(owner, &path)?;
        }
        assert_eq!(host.retired.len(), 3);
        Ok(())
    }
}
