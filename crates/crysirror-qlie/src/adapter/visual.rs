use super::*;
use crysirror_core::{
    image_processing::ImageProcessState,
    service::{EngineQuery, MediaPhase, MediaRequest},
};
pub(super) fn is_movie_path(path: &str) -> bool {
    [
        ".ogv", ".ogm", ".avi", ".mp4", ".webm", ".mpg", ".mpeg", ".wmv",
    ]
    .iter()
    .any(|ext| path.to_ascii_lowercase().ends_with(ext))
}
pub(super) fn is_bundle_path(path: &str) -> bool {
    !path.starts_with("$$$") && path.to_ascii_lowercase().ends_with(".b")
}
pub(super) fn is_game_thread_image_path(path: &str) -> bool {
    const PREFIX: &str = "$$$gamethreadimage";
    path.get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
}
fn parse_game_thread_image_priority(name: &str) -> Result<i32> {
    let native = name.to_ascii_lowercase();
    let (kind, arg) = native
        .rsplit_once([',', ':'])
        .context("QLIE game-thread capture priority")?;
    let arg = arg
        .strip_suffix(".bmp")
        .context("QLIE game-thread capture extension")?;
    match kind {
        // Without `z`, the numeric argument is a redraw/effect flag rather
        // than a Z ceiling; native capture renders through priority 0x20000.
        "$$$gamethreadimage" => {
            if !arg.is_empty() {
                let _ = crate::expression::parse_integer(arg)
                    .context("QLIE game-thread capture flag")?;
            }
            Ok(0x20000)
        }
        "$$$gamethreadimagez" => {
            if arg.is_empty() {
                Ok(0xffff)
            } else {
                crate::expression::parse_integer(arg)
                    .context("QLIE game-thread capture priority")
            }
        }
        _ => bail!("unsupported QLIE game-thread capture {name}"),
    }
}
const BUNDLE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const BLOB_CACHE_BYTES: usize = 32 * 1024 * 1024;
const IMAGE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const IMAGE_CACHE_MAX_ENTRIES: usize = 512;
pub(super) const HIT_MASK_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// Full-screen art and movies stay transient; the cache is for the many
/// small UI/animation members that repeat across objects.
const IMAGE_CACHE_ENTRY_BYTES: usize = 4 * 1024 * 1024;
pub(super) struct CachedImage {
    pub uploaded: UploadedImage,
    pub bytes: usize,
}
/// Decode image members concurrently instead of one member per rendered frame.
/// The shared image pool has at most six workers, so more requests only queue.
const MAX_IMAGE_DECODE_JOBS: usize = 6;
/// One worker decode started while an object's ABMP members are installed.
enum DecodeSlot {
    End,
    Empty,
    Decode,
}
pub(super) struct ImageBatchJob {
    object: String,
    /// Index into the object's image list (`member.slot`).
    slot: usize,
    /// Decoded-image cache key; `usize::MAX` marks a standalone image blob.
    cache_slot: usize,
    job: crysirror_core::image_processing::ImageJob,
}
enum SlotOverrideState {
    Loading(Task<resources::Loaded>),
    Decoding {
        cache_path: String,
        job: crysirror_core::image_processing::ImageJob,
    },
}
pub(super) struct SlotOverrideJob {
    pub(super) object: String,
    requested: usize,
    physical: usize,
    path: String,
    state: SlotOverrideState,
}
/// Staged nested `.b` slot replacement (`\li,slot,"child.b"`). Decoded member
/// images stay isolated until every member is ready so cancellation or failure
/// neither leaks published image refs nor partially mutates the target bundle.
pub(super) struct PendingNestedReplace {
    key: String,
    bundle: resources::Bundle,
    queue: std::collections::VecDeque<(usize, String, Arc<[u8]>)>,
    active: Vec<(usize, crysirror_core::image_processing::ImageJob)>,
    ready: BTreeMap<usize, UploadedImage>,
}
fn parse_save_image_slot(path: &str) -> Result<Option<String>> {
    let lower = path.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("$$$saveimage,")
        .or_else(|| lower.strip_prefix("$$$saveimage:"))
    else {
        return Ok(None);
    };
    let slot = rest
        .strip_suffix(".bmp")
        .context("QLIE save thumbnail resource name")?;
    Ok(Some(crate::program::canonical(
        &path[13..13 + slot.len()],
    )?))
}
fn encoded_decode_name(path: &str, save_slot: Option<&str>) -> String {
    if let Some(slot) = save_slot {
        format!("$$$saveimage,{slot}.bmp")
    } else {
        path.to_owned()
    }
}
fn bundle_bytes(bundle: &resources::Bundle) -> usize {
    bundle
        .images
        .iter()
        .chain(bundle.sounds.iter())
        .map(|member| {
            member.bytes.len() + member.nested.as_deref().map_or(0, bundle_bytes)
        })
        .sum()
}
impl QlieVm {
    fn remember_bundle(&mut self, path: &str, bundle: &resources::Bundle) {
        let bytes = bundle_bytes(bundle);
        if bytes > BUNDLE_CACHE_BYTES / 4 {
            return;
        }
        if let Some(old) = self.bundle_cache.remove(path) {
            self.bundle_cache_bytes = self.bundle_cache_bytes.saturating_sub(bundle_bytes(&old));
        }
        self.bundle_cache
            .insert(path.into(), Arc::new(bundle.clone()));
        self.bundle_cache_bytes += bytes;
        while self.bundle_cache_bytes > BUNDLE_CACHE_BYTES {
            let Some(key) = self.bundle_cache.keys().next().cloned() else {
                break;
            };
            if let Some(old) = self.bundle_cache.remove(&key) {
                self.bundle_cache_bytes = self.bundle_cache_bytes.saturating_sub(bundle_bytes(&old));
            }
        }
    }
    pub(super) fn remember_blob(&mut self, path: &str, bytes: &Arc<[u8]>) {
        if bytes.len() > BLOB_CACHE_BYTES / 4 {
            return;
        }
        if let Some(old) = self.blob_cache.remove(path) {
            self.blob_cache_bytes = self.blob_cache_bytes.saturating_sub(old.len());
        }
        self.blob_cache.insert(path.into(), bytes.clone());
        self.blob_cache_bytes += bytes.len();
        while self.blob_cache_bytes > BLOB_CACHE_BYTES {
            let Some(key) = self.blob_cache.keys().next().cloned() else {
                break;
            };
            if let Some(old) = self.blob_cache.remove(&key) {
                self.blob_cache_bytes = self.blob_cache_bytes.saturating_sub(old.len());
            }
        }
    }
    pub(super) fn evict_hit_mask_plane(&mut self, path: &str) {
        if let Some(plane) = self.hit_mask_plane_cache.remove(path) {
            self.hit_mask_plane_bytes = self
                .hit_mask_plane_bytes
                .saturating_sub(plane.coverage.len());
            self.hit_mask_plane_order.retain(|existing| existing != path);
            super::render::release_hit_coverage(plane.coverage.len());
        }
    }
    pub(super) fn retain_published_image(&mut self, path: &str) {
        *self.published_image_refs.entry(path.to_owned()).or_insert(0) += 1;
    }
    pub(super) fn publish_owned_image(
        &mut self,
        h: &mut dyn HostServices,
        image: Arc<dyn crysirror_core::image_processing::ImageResource>,
    ) -> Result<UploadedImage> {
        self.next_image = self
            .next_image
            .checked_add(1)
            .context("QLIE image id exhausted")?;
        let uploaded = h.publish_image_resource(self.client, self.next_image, image)?;
        self.published_image_refs
            .insert(uploaded.path.relative().to_owned(), 1);
        Ok(uploaded)
    }
    pub(super) fn release_published_image(
        &mut self,
        h: &mut dyn HostServices,
        path: &str,
    ) -> Result<()> {
        let release = match self.published_image_refs.get_mut(path) {
            Some(count) if *count > 1 => {
                *count -= 1;
                false
            }
            Some(_) => {
                self.published_image_refs.remove(path);
                true
            }
            None => true,
        };
        if release {
            h.release_image_resource(self.client, path)?;
            self.evict_hit_mask_plane(path);
        }
        Ok(())
    }
    pub(super) fn acquire_cached_image(
        &mut self,
        path: &str,
        slot: usize,
    ) -> Option<UploadedImage> {
        let key = (path.to_owned(), slot);
        let uploaded = self.image_cache.get(&key)?.uploaded.clone();
        self.image_cache_order.retain(|existing| existing != &key);
        self.image_cache_order.push_back(key);
        self.retain_published_image(uploaded.path.relative());
        Some(uploaded)
    }
    pub(super) fn publish_and_cache_image(
        &mut self,
        h: &mut dyn HostServices,
        path: &str,
        slot: usize,
        image: Arc<dyn crysirror_core::image_processing::ImageResource>,
    ) -> Result<UploadedImage> {
        let bytes = image.size()[0] as usize * image.size()[1] as usize * 4;
        let uploaded = self.publish_owned_image(h, image)?;
        if bytes > IMAGE_CACHE_ENTRY_BYTES {
            return Ok(uploaded);
        }
        let key = (path.to_owned(), slot);
        if let Some(old) = self.image_cache.remove(&key) {
            self.image_cache_bytes = self.image_cache_bytes.saturating_sub(old.bytes);
            self.release_published_image(h, old.uploaded.path.relative())?;
        }
        self.retain_published_image(uploaded.path.relative());
        self.image_cache.insert(
            key.clone(),
            CachedImage {
                uploaded: uploaded.clone(),
                bytes,
            },
        );
        self.image_cache_bytes += bytes;
        // Refresh the eviction order without leaving stale duplicate entries.
        self.image_cache_order.retain(|existing| existing != &key);
        self.image_cache_order.push_back(key);
        while self.image_cache_bytes > IMAGE_CACHE_BYTES
            || self.image_cache.len() > IMAGE_CACHE_MAX_ENTRIES
        {
            let Some(oldest) = self.image_cache_order.pop_front() else {
                break;
            };
            if let Some(old) = self.image_cache.remove(&oldest) {
                self.image_cache_bytes = self.image_cache_bytes.saturating_sub(old.bytes);
                self.release_published_image(h, old.uploaded.path.relative())?;
            }
        }
        Ok(uploaded)
    }
    pub(super) fn clear_visual_caches(&mut self, h: &mut dyn HostServices) -> Result<()> {
        // Drop the cache's ownership only. In-flight decodes and live slots
        // have independent owners and must survive a cache flush.
        while let Some(key) = self.image_cache_order.front().cloned() {
            if let Some(entry) = self.image_cache.get(&key) {
                let uploaded = entry.uploaded.clone();
                self.release_published_image(h, uploaded.path.relative())?;
                let entry = self.image_cache.remove(&key).unwrap();
                self.image_cache_bytes -= entry.bytes;
            }
            self.image_cache_order.pop_front();
        }
        self.bundle_cache.clear();
        self.bundle_cache_bytes = 0;
        self.blob_cache.clear();
        self.blob_cache_bytes = 0;
        self.hit_mask_plane_cache.clear();
        self.hit_mask_plane_order.clear();
        self.hit_mask_plane_bytes = 0;
        Ok(())
    }
    pub(super) fn invalidate_cached_image(
        &mut self,
        h: &mut dyn HostServices,
        path: &str,
        slot: usize,
    ) -> Result<()> {
        let key = (path.to_owned(), slot);
        if let Some(old) = self.image_cache.remove(&key) {
            self.image_cache_bytes = self.image_cache_bytes.saturating_sub(old.bytes);
            self.image_cache_order.retain(|existing| existing != &key);
            self.release_published_image(h, old.uploaded.path.relative())?;
        }
        Ok(())
    }
    pub(super) fn property_easing(
        &self,
        id: &str,
        key: &str,
    ) -> Result<crysirror_scene::layer::Easing> {
        let values = self.objects[id].properties.get(key);
        let mut mode = values
            .and_then(|v| v.first())
            .map(Value::integer)
            .transpose()?
            .unwrap_or(
                if matches!(self.objects[id].kind.as_str(), "cam" | "camex") {
                    1
                } else {
                    3
                },
            );
        let strength = values
            .and_then(|v| v.get(1))
            .map(Value::integer)
            .transpose()?
            .unwrap_or(100)
            .clamp(0, 200);
        if key == "fdm" {
            //6B89A0 stores a byte selector. Unsupported native fade modes,
            //including noisy6, normalize to Linear rather than failing.
            mode = i32::from(mode as u8);
            if !matches!(mode,1..=4|7..=8|12..=20) {
                mode = 1;
            }
        } else if matches!(self.objects[id].kind.as_str(), "cam" | "camex") {
            //6A7884 maps public script modes to camera6A6AD0's private
            //selector space. Modes with no mapping (including6) are Linear.
            //The remaining public names call the same shared curve kernels.
            if !matches!(mode, 0 | 1 | 3 | 4 | 7 | 8 | 12..=20) {
                mode = 1;
            }
        }
        animation::easing_with_strength(mode, strength)
    }
    /// Native synthetic GameThreadImage resources freeze the original game
    /// graphic into an engine Canvas; the presenter owns rasterization and
    /// asynchronous readback, just like any reusable engine image operation.
    pub(super) fn cancel_thread_image(&mut self, h: &mut dyn HostServices) -> Result<()> {
        if let Some((old_owner, old_canvas, _)) = self.thread_image.take() {
            if let Some(o) = self.objects.get_mut(&old_owner) {
                o.preparing = false;
            }
            self.submit(h, json!({"canvases":[{"op":"destroy","id":old_canvas}]}))?;
        }
        Ok(())
    }
    fn poll_game_thread_image_capture(
        &mut self,
        h: &mut dyn HostServices,
        owner_key: &str,
        layer: u32,
        priority: i32,
    ) -> Result<Option<UploadedImage>> {
        if self.thread_image.is_none() {
            let canvas = 0x12000000u32
                .checked_add(layer)
                .context("QLIE snapshot canvas ID")?;
            let mut commands = vec![
                json!({"op":"create","id":canvas,"width":self.config.canvas[0],"height":self.config.canvas[1]}),
                json!({"op":"clear","id":canvas,"color":[0,0,0,255]}),
            ];
            // The pause root itself may be hidden. CopySubtree intentionally
            // excludes source-root visibility/placement while retaining all
            // child transforms, image leases and compositor state.
            commands.push(json!({"op":"copy_subtree","source":self.root_layer_for(ThreadKind::Game),"destination":canvas,"rect":[0,0,self.config.canvas[0],self.config.canvas[1]],"position":[0,0]}));
            let old_thread = self.host_thread;
            self.host_thread = ThreadKind::Game;
            let ready = self.capture_scene(
                h,
                commands,
                priority,
                capture::single_thread_capture(ThreadKind::Game),
            );
            self.host_thread = old_thread;
            if !ready? {
                return Ok(None);
            }
            self.thread_image = Some((
                owner_key.into(),
                canvas,
                h.begin_canvas_image(self.client, canvas)?,
            ));
        }
        let (owner, canvas, job) = self.thread_image.as_mut().unwrap();
        ensure!(owner == owner_key, "QLIE game-thread image continuation identity");
        let canvas = *canvas;
        match job.poll()? {
            ImageProcessState::Pending => Ok(None),
            ImageProcessState::Failed(error) => {
                self.thread_image = None;
                let _ = self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]}));
                bail!("QLIE game-thread image capture: {error}");
            }
            ImageProcessState::Ready(image) => {
                let image = self.publish_owned_image(h, image)?;
                self.thread_image = None;
                self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]}))?;
                Ok(Some(image))
            }
        }
    }
    pub(super) fn load_game_thread_image(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        name: &str,
    ) -> Result<bool> {
        let priority = parse_game_thread_image_priority(name)?;
        if self
            .thread_image
            .as_ref()
            .is_some_and(|(owner, _, _)| owner != id)
        {
            self.cancel_thread_image(h)?;
        }
        let layer = if self.thread_image.is_none() {
            self.slot_override_batch.retain(|job| job.object != id);
            let mut object = self
                .objects
                .remove(id)
                .context("QLIE game-thread image target absent")?;
            let layer = object.layer;
            let mut generator = object.generator.take();
            if let Some(group) = &mut generator {
                group.retire_registration();
            }
            let mut message = object.message.take();
            if let Some(message) = &mut message {
                message.created = false;
                message.bound_parent = None;
            }
            self.free_visual(h, &object)?;
            object = Object {
                thread: object.thread,
                kind: object.kind,
                layer,
                position: object.position,
                gain: object.gain,
                properties: object.properties,
                generator,
                message,
                ..Default::default()
            };
            object.asset = Some(name.into());
            object.preparing = true;
            self.objects.insert(id.into(), object);
            layer
        } else {
            self.objects
                .get(id)
                .context("QLIE game-thread image target absent")?
                .layer
        };
        let Some(image) = self.poll_game_thread_image_capture(h, id, layer, priority)? else {
            return Ok(false);
        };
        let object = self.objects.get_mut(id).unwrap();
        object.images.push(Some(image));
        object.preparing = false;
        object.started = h.now_ms();
        Ok(true)
    }
    fn replace_game_thread_image(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        requested: usize,
        index: usize,
        path: &str,
        job_key: &str,
    ) -> Result<bool> {
        let priority = parse_game_thread_image_priority(path)?;
        self.cancel_pending_nested_replace(h)?;
        self.image_job = None;
        if self
            .thread_image
            .as_ref()
            .is_some_and(|(owner, _, _)| owner != job_key)
        {
            self.cancel_thread_image(h)?;
        }
        let layer = self
            .objects
            .get(id)
            .context("QLIE game-thread image target absent")?
            .layer;
        let Some(published) = self.poll_game_thread_image_capture(h, job_key, layer, priority)?
        else {
            return Ok(false);
        };
        if !self.objects.contains_key(id) {
            let _ = h.release_image_resource(self.client, published.path.relative());
            return Ok(true);
        }
        self.install_replaced_image(h, id, requested, index, path, published)?;
        Ok(true)
    }
    pub(super) fn load_image(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        path: &str,
    ) -> Result<bool> {
        if is_movie_path(path) {
            return self.load_video_image(h, id, path);
        }
        let continuing = self.objects[id].preparing
            && self.objects[id].asset.as_deref() == Some(path)
            && self.objects[id].media.is_none()
            && (self
                .load
                .as_ref()
                .is_some_and(|(expected, _)| expected == path)
                || self.image_batch.iter().any(|job| job.object == id));
        if !continuing {
            self.load = None;
            self.image_job = None;
            self.cancel_pending_nested_replace(h)?;
            self.image_batch.clear();
            self.image_batch_cursor = 0;
            self.image_batch_owner = Some(id.into());
            self.image_batch_started = Some(h.now_ms());
            self.slot_override_batch.retain(|job| job.object != id);
            let mut old = self.objects.remove(id).unwrap();
            let mut generator = old.generator.take();
            if let Some(group) = &mut generator {
                group.retire_registration();
            }
            let layer = old.layer;
            let kind = old.kind.clone();
            let thread = old.thread;
            let position = old.position;
            let gain = old.gain;
            let props = old.properties.clone();
            let mut message = old.message.take();
            if let Some(message) = &mut message {
                message.created = false;
                message.bound_parent = None;
            }
            self.free_visual(h, &old)?;
            self.objects.insert(
                id.into(),
                Object {
                    thread,
                    kind,
                    layer,
                    position,
                    gain,
                    properties: props,
                    message,
                    generator,
                    preparing: true,
                    asset: Some(path.into()),
                    ..Default::default()
                },
            );
            // Reuse an already decoded archive or blob before touching storage:
            // a load reinstates objects that share one ABMP or image file.
            let cached = !path.starts_with("$$$");
            if cached && path.to_ascii_lowercase().ends_with(".b") {
                if let Some(bundle) = self.bundle_cache.get(path) {
                    self.objects.get_mut(id).unwrap().bundle = Some((**bundle).clone());
                }
            } else if cached {
                if let Some(bytes) = self.blob_cache.get(path) {
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .pending_blob = Some((path.into(), bytes.clone()));
                }
            }
            if self.objects[id].bundle.is_none() && self.objects[id].pending_blob.is_none() {
                let storage = h.storage(self.client)?;
                let source = path.to_owned();
                let client = self.client;
                self.load = Some((
                    path.into(),
                    self.pool
                        .spawn(move |cancel| resources::load(storage, client, &source, &cancel))?,
                ));
            }
        }
        ensure!(
            self.objects[id].asset.as_deref() == Some(path),
            "QLIE image continuation owner"
        );
        if let Some((expected, job)) = &mut self.load {
            ensure!(expected == path, "QLIE resource completion identity");
            let loaded = match job.try_take() {
                Ok(Some(loaded)) => {
                    self.load = None;
                    Some(loaded)
                }
                Ok(None) => return Ok(false),
                Err(error) => {
                    self.load = None;
                    self.degrade_asset("image", path, format!("{error:#}"));
                    None
                }
            };
            let Some(loaded) = loaded else {
                let o = self.objects.get_mut(id).unwrap();
                o.preparing = false;
                o.started = h.now_ms();
                self.apply_alignment(h, id)?;
                return Ok(true);
            };
            match loaded {
                resources::Loaded::Blob(bytes) => {
                    if !path.starts_with("$$$") {
                        self.remember_blob(path, &bytes);
                    }
                    self.objects.get_mut(id).unwrap().pending_blob = Some((path.into(), bytes));
                }
                resources::Loaded::Bundle(bundle) => {
                    self.remember_bundle(path, &bundle);
                    self.objects.get_mut(id).unwrap().bundle = Some(bundle);
                }
                resources::Loaded::SaveSlot { .. } => {
                    bail!("unexpected save-slot payload during asset load {path}");
                }
            }
        }
        if self.image_batch_owner.as_deref() != Some(id) {
            // A batch that belongs to this object keeps its cursor; one left
            // by a superseded owner is already discarded by the restart above.
            if self.image_batch.is_empty() {
                self.image_batch_cursor = 0;
                self.image_batch_started = Some(h.now_ms());
            }
            self.image_batch_owner = Some(id.into());
        }
        let bundle_slots = self.objects[id].bundle.is_some();
        loop {
            // Publish every completed member before starting more work.
            let mut pending = Vec::new();
            for entry in std::mem::take(&mut self.image_batch) {
                let mut job = entry.job;
                match job.poll()? {
                    ImageProcessState::Pending => pending.push(ImageBatchJob {
                        object: entry.object,
                        slot: entry.slot,
                        cache_slot: entry.cache_slot,
                        job,
                    }),
                    ImageProcessState::Failed(error) => {
                        if !self.objects.contains_key(id) {
                            continue;
                        }
                        let owner = self.objects[id]
                            .asset
                            .clone()
                            .unwrap_or_else(|| path.to_owned());
                        self.degrade_asset("image", &format!("{owner}#{}", entry.slot), error);
                        let o = self.objects.get_mut(id).unwrap();
                        if o.images.len() <= entry.slot {
                            o.images.resize(entry.slot + 1, None);
                        }
                        o.images[entry.slot] = None;
                        if let Some(bundle) = &mut o.bundle {
                            if let Some(member) = bundle.slot_mut(entry.slot) {
                                member.bytes = Arc::from([]);
                            }
                        } else {
                            o.pending_blob = None;
                        }
                    }
                    ImageProcessState::Ready(image) => {
                        if !self.objects.contains_key(id) {
                            continue;
                        }
                        let published = self.publish_and_cache_image(
                            h,
                            path,
                            entry.cache_slot,
                            image,
                        )?;
                        let o = self.objects.get_mut(id).unwrap();
                        if o.images.len() <= entry.slot {
                            o.images.resize(entry.slot + 1, None);
                        }
                        o.images[entry.slot] = Some(published);
                        if let Some(bundle) = &mut o.bundle {
                            bundle
                                .slot_mut(entry.slot)
                                .context("QLIE decoded image slot")?
                                .bytes = Arc::from([]);
                        } else {
                            o.pending_blob = None;
                        }
                    }
                }
            }
            self.image_batch = pending;
            // Fill up to the worker count with cache hits, empties or decodes.
            let mut opened = false;
            while self.image_batch.len() < MAX_IMAGE_DECODE_JOBS {
                let cursor = self.image_batch_cursor;
                let (kind, member) = {
                    let o = &self.objects[id];
                    match &o.bundle {
                        Some(bundle) => match bundle.slot(cursor) {
                            None => (DecodeSlot::End, None),
                            Some(member)
                                if member.nested.is_some()
                                    || member.model.is_some()
                                    || member.is_video() =>
                            {
                                (DecodeSlot::Empty, None)
                            }
                            Some(member) => (
                                DecodeSlot::Decode,
                                Some((member.name.clone(), member.bytes.clone())),
                            ),
                        },
                        None => match &o.pending_blob {
                            Some((_, bytes)) if cursor == 0 => {
                                (DecodeSlot::Decode, Some((path.to_owned(), bytes.clone())))
                            }
                            _ => (DecodeSlot::End, None),
                        },
                    }
                };
                match kind {
                    DecodeSlot::End => break,
                    DecodeSlot::Empty => {
                        let slot = self.image_batch_cursor;
                        let o = self.objects.get_mut(id).unwrap();
                        if o.images.len() <= slot {
                            o.images.resize(slot + 1, None);
                        }
                        o.images[slot] = None;
                        // Embedded movies/models/nested bundles are not image
                        // members: their payload stays on the bundle for the
                        // media/model paths. Zeroing it here made embedded
                        // title movies open as an empty encoded stream.
                        self.image_batch_cursor += 1;
                    }
                    DecodeSlot::Decode => {
                        let (name, bytes) = member.unwrap();
                        let slot = self.image_batch_cursor;
                        let cache_slot = if bundle_slots { slot } else { usize::MAX };
                        self.image_batch_cursor += 1;
                        if let Some(published) = self.acquire_cached_image(path, cache_slot) {
                            let o = self.objects.get_mut(id).unwrap();
                            if o.images.len() <= slot {
                                o.images.resize(slot + 1, None);
                            }
                            o.images[slot] = Some(published);
                            if let Some(bundle) = &mut o.bundle {
                                if let Some(member) = bundle.slot_mut(slot) {
                                    member.bytes = Arc::from([]);
                                }
                            } else {
                                o.pending_blob = None;
                            }
                            continue;
                        }
                        if bytes.is_empty() {
                            let o = self.objects.get_mut(id).unwrap();
                            if o.images.len() <= slot {
                                o.images.resize(slot + 1, None);
                            }
                            o.images[slot] = None;
                            if let Some(bundle) = &mut o.bundle {
                                if let Some(member) = bundle.slot_mut(slot) {
                                    member.bytes = Arc::from([]);
                                }
                            } else {
                                o.pending_blob = None;
                            }
                            continue;
                        }
                        let begun = h.image_metadata(self.client)?.begin_encoded(&name, bytes);
                        match begun {
                            Ok(job) => {
                                self.image_batch.push(ImageBatchJob {
                                    object: id.into(),
                                    slot,
                                    cache_slot,
                                    job,
                                });
                                opened = true;
                            }
                            Err(error) => {
                                let owner = self.objects[id]
                                    .asset
                                    .clone()
                                    .unwrap_or_else(|| path.to_owned());
                                self.degrade_asset(
                                    "image",
                                    &format!("{owner}#{slot}"),
                                    format!("{error:#}"),
                                );
                                let o = self.objects.get_mut(id).unwrap();
                                if o.images.len() <= slot {
                                    o.images.resize(slot + 1, None);
                                }
                                o.images[slot] = None;
                                if let Some(bundle) = &mut o.bundle {
                                    if let Some(member) = bundle.slot_mut(slot) {
                                        member.bytes = Arc::from([]);
                                    }
                                } else {
                                    o.pending_blob = None;
                                }
                            }
                        }
                    }
                }
            }
            // Nothing decodes and nothing is queued: every member is installed.
            if self.image_batch.is_empty() && !opened {
                let end = match &self.objects[id].bundle {
                    Some(bundle) => bundle.slot(self.image_batch_cursor).is_none(),
                    None => self.image_batch_cursor >= 1,
                };
                if end {
                    let now = h.now_ms();
                    if let Some(started) = self.image_batch_started.take() {
                        log::info!(
                            target: "crysirror_qlie::load_window",
                            "qlie-image-done id={id} path={path} slots={} ms={}",
                            self.image_batch_cursor,
                            now.saturating_sub(started)
                        );
                    }
                    let o = self.objects.get_mut(id).unwrap();
                    o.preparing = false;
                    o.started = now;
                    self.image_batch_owner = None;
                    self.image_batch_cursor = 0;
                    // `\l,""` retires the layer but keeps the stored alignment;
                    // the native percentage applies to the newly loaded extent.
                    self.apply_alignment(h, id)?;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
    }
    fn load_video_image(&mut self, h: &mut dyn HostServices, id: &str, path: &str) -> Result<bool> {
        let continuing = self.objects[id].preparing
            && self.objects[id].asset.as_deref() == Some(path)
            && self.objects[id].media.is_some();
        if !continuing {
            self.load = None;
            self.image_job = None;
            self.cancel_pending_nested_replace(h)?;
            self.slot_override_batch.retain(|job| job.object != id);
            let mut old = self.objects.remove(id).unwrap();
            let mut generator = old.generator.take();
            if let Some(group) = &mut generator {
                group.retire_registration();
            }
            let mut message = old.message.take();
            if let Some(message) = &mut message {
                message.created = false;
                message.bound_parent = None;
            }
            self.free_visual(h, &old)?;
            let media = (0..1024)
                .find(|n| !self.media_ids.contains(n))
                .context("QLIE media IDs exhausted")?;
            let play = h.media_request(
                self.client,
                MediaRequest::Play {
                    id: media,
                    asset: path.to_owned(),
                    looping: true,
                    audio: false,
                    gain: 1.,
                },
            );
            let (media, image) = match play {
                Ok(image) => {
                    self.media_ids.insert(media);
                    h.media_request(
                        self.client,
                        MediaRequest::SetClock {
                            id: media,
                            now_ms: 0,
                        },
                    )?;
                    (Some(media), Some(image))
                }
                Err(error) => {
                    self.degrade_asset("movie", path, format!("{error:#}"));
                    (None, None)
                }
            };
            let mut properties = old.properties;
            if let Some(image) = &image {
                properties.insert(
                    "media_image".into(),
                    vec![Value::Text(image.relative().into())],
                );
            }
            self.objects.insert(
                id.into(),
                Object {
                    thread: old.thread,
                    kind: old.kind,
                    layer: old.layer,
                    position: old.position,
                    properties,
                    message,
                    generator,
                    asset: Some(path.into()),
                    media,
                    preparing: media.is_some(),
                    gain: old.gain,
                    ..Default::default()
                },
            );
            if media.is_none() {
                self.objects.get_mut(id).unwrap().started = h.now_ms();
                return Ok(true);
            }
        }
        ensure!(
            self.objects[id].asset.as_deref() == Some(path),
            "QLIE video-image continuation owner"
        );
        let media = self.objects[id]
            .media
            .context("QLIE video image media handle")?;
        let info = h.media_info(self.client, media)?;
        if info.phase == MediaPhase::Failed {
            self.degrade_asset("movie", path, "video decoder failed");
            if let Some(o) = self.objects.get_mut(id) {
                o.media = None;
                o.preparing = false;
                o.started = h.now_ms();
            }
            self.media_ids.remove(&media);
            h.media_request(self.client, MediaRequest::Remove { id: media })?;
            return Ok(true);
        }
        if info.size.is_none() || info.published_frames == 0 {
            return Ok(false);
        }
        let o = self.objects.get_mut(id).unwrap();
        o.preparing = false;
        o.started = h.now_ms();
        Ok(true)
    }
    /// A restore/rollback can retire a scene subtree while an object still
    /// reports `created`; deleting that object must not turn an already
    /// completed removal into a failed script instruction.
    pub(super) fn remove_layer_if_present(
        &mut self,
        h: &mut dyn HostServices,
        id: u32,
    ) -> Result<()> {
        let present = match h.query_engine(
            self.client,
            crysirror_core::service::EngineQuery::Layer(id),
        ) {
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .is_none_or(|spec| !spec.is_null()),
            Err(_) => true,
        };
        if present {
            self.submit(h, json!({"layers":[{"op":"remove","id":id}]}))?;
        }
        Ok(())
    }
    pub(super) fn free_visual(&mut self, h: &mut dyn HostServices, o: &Object) -> Result<()> {
        super::render::release_draw_images(h, self.client, o)?;
        if o.created {
            self.remove_layer_if_present(h, o.layer)?;
            if o.ui_registered {
                self.submit(h, json!({"ui":[{"op":"remove","id":o.layer}]}))?;
            }
        }
        if let Some(id) = o.media {
            // Standalone movie images own a decoder just like ABMP members.
            // A replacement retains frozen Canvas frame leases, not this live
            // decoder/queue. Retiring only embedded_media leaks each old movie.
            h.media_request(self.client, MediaRequest::Remove { id })?;
            self.media_ids.remove(&id);
        }
        for media in o.embedded_media.values() {
            h.media_request(self.client, MediaRequest::Remove { id: media.id })?;
            self.media_ids.remove(&media.id);
        }
        for ticket in o.audio_tickets.keys() {
            h.release_audio(self.client, *ticket)?;
        }
        for channel in &o.audio_channels {
            h.submit_audio(
                self.client,
                crysirror_core::service::AudioRequest::Stop {
                    channel: *channel,
                    fade_ms: 0.,
                },
            )?;
        }
        for image in o.images.iter().flatten().chain(o.originals.values()) {
            self.release_published_image(h, image.path.relative())?;
        }
        Ok(())
    }
    fn physical_slot(&self, id: &str, requested: usize) -> usize {
        if let Some(bundle) = &self.objects[id].bundle {
            match bundle.images.get(requested) {
                Some(member) => member.slot,
                None => requested,
            }
        } else {
            requested
        }
    }
    fn release_uploaded_map(
        &mut self,
        h: &mut dyn HostServices,
        images: BTreeMap<usize, UploadedImage>,
    ) -> Result<()> {
        let mut first_err = None;
        for image in images.into_values() {
            if let Err(err) = self.release_published_image(h, image.path.relative()) {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
    pub(super) fn cancel_pending_nested_replace(&mut self, h: &mut dyn HostServices) -> Result<()> {
        if let Some(pending) = self.pending_nested_replace.take() {
            self.release_uploaded_map(h, pending.ready)?;
        }
        Ok(())
    }
    fn retire_slot_contents(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        index: usize,
        clear_nested: bool,
    ) -> Result<()> {
        let mut slots = vec![index];
        let mut bundle_ids = vec![index];
        let mut retired_images = Vec::new();
        let mut retired_media = Vec::new();
        let o = self.objects.get_mut(id).unwrap();
        if clear_nested {
            if let Some(member) = o.bundle.as_mut().and_then(|b| b.slot_mut(index)) {
                if let Some(old_child) = member.nested.take() {
                    old_child.collect_slots(&mut slots, &mut bundle_ids);
                }
                member.model = None;
                member.scene_model = None;
                member.bytes = Arc::from([]);
                if matches!(member.metadata["kind"].as_i64(), Some(6..=8)) {
                    member.metadata["kind"] = json!(3);
                }
            }
        }
        for slot in slots {
            if let Some(image) = o.images.get_mut(slot).and_then(Option::take) {
                retired_images.push(image.path.relative().to_owned());
            }
            if let Some(image) = o.originals.remove(&slot) {
                retired_images.push(image.path.relative().to_owned());
            }
            if let Some(media) = o.embedded_media.remove(&slot) {
                retired_media.push(media.id);
            }
            if slot != index {
                o.properties.remove(&format!("empty_slot/{slot}"));
            }
        }
        for bid in bundle_ids {
            o.animation_clocks.remove(&bid);
            o.events.retain(|(scope, _, _), _| *scope != bid);
        }
        for media_id in retired_media {
            h.media_request(self.client, MediaRequest::Remove { id: media_id })?;
            self.media_ids.remove(&media_id);
        }
        for path in retired_images {
            self.release_published_image(h, &path)?;
        }
        Ok(())
    }
    fn clear_replaced_slot(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        requested: usize,
        index: usize,
    ) -> Result<()> {
        self.retire_slot_contents(h, id, index, true)?;
        let o = self.objects.get_mut(id).unwrap();
        o.properties
            .insert(format!("empty_slot/{index}"), vec![Value::Int(1)]);
        o.properties.remove(&format!("save/replace/{requested}"));
        Ok(())
    }
    fn install_replaced_image(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        requested: usize,
        index: usize,
        path: &str,
        published: UploadedImage,
    ) -> Result<()> {
        self.retire_slot_contents(h, id, index, true)?;
        let o = self.objects.get_mut(id).unwrap();
        o.properties.remove(&format!("empty_slot/{index}"));
        o.properties.insert(
            format!("save/replace/{requested}"),
            vec![Value::Text(path.to_owned())],
        );
        if o.images.len() <= index {
            o.images.resize(index + 1, None);
        }
        o.images[index] = Some(published);
        Ok(())
    }
    fn install_replaced_bundle(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        requested: usize,
        path: &str,
        mut child: resources::Bundle,
        mut ready: BTreeMap<usize, UploadedImage>,
    ) -> Result<()> {
        const MAX_OBJECT_SLOTS: usize = 2048;
        if child.max_depth() >= 8 {
            let _ = self.release_uploaded_map(h, ready);
            bail!("QLIE nested animation depth");
        }
        let target_slot = {
            let Some(o) = self.objects.get_mut(id) else {
                self.release_uploaded_map(h, ready)?;
                return Ok(());
            };
            let Some(bundle) = o.bundle.as_mut() else {
                let _ = self.release_uploaded_map(h, ready);
                bail!("QLIE nested animation replacement requires an animation slot");
            };
            if requested >= bundle.images.len() {
                let mut existing = Vec::new();
                let mut ids = Vec::new();
                bundle.collect_slots(&mut existing, &mut ids);
                let mut used: BTreeSet<usize> = existing.into_iter().collect();
                for (slot, img) in o.images.iter().enumerate() {
                    if img.is_some() {
                        used.insert(slot);
                    }
                }
                while bundle.images.len() <= requested {
                    let preferred = bundle.images.len();
                    let slot = if !used.contains(&preferred) && preferred < MAX_OBJECT_SLOTS {
                        preferred
                    } else {
                        match (0..MAX_OBJECT_SLOTS).find(|s| !used.contains(s)) {
                            Some(s) => s,
                            None => {
                                let _ = self.release_uploaded_map(h, ready);
                                bail!("QLIE embedded image slot limit");
                            }
                        }
                    };
                    used.insert(slot);
                    bundle.images.push(resources::Member {
                        name: String::new(),
                        bytes: Arc::from([]),
                        metadata: json!({"section": "image", "kind": 3}),
                        slot,
                        nested: None,
                        model: None,
                        scene_model: None,
                    });
                }
            }
            bundle.images[requested].slot
        };
        if let Err(err) = self.retire_slot_contents(h, id, target_slot, true) {
            let _ = self.release_uploaded_map(h, ready);
            return Err(err);
        }
        let mut mapping = Vec::new();
        {
            let o = self.objects.get_mut(id).unwrap();
            let bundle = o.bundle.as_ref().unwrap();
            let mut existing = Vec::new();
            let mut ids = Vec::new();
            bundle.collect_slots(&mut existing, &mut ids);
            let mut used: BTreeSet<usize> = existing.into_iter().collect();
            for (slot, img) in o.images.iter().enumerate() {
                if img.is_some() {
                    used.insert(slot);
                }
            }
            let mut cursor = 0usize;
            let mut alloc_slot = || -> Result<usize> {
                while cursor < MAX_OBJECT_SLOTS && used.contains(&cursor) {
                    cursor += 1;
                }
                ensure!(cursor < MAX_OBJECT_SLOTS, "QLIE embedded image slot limit");
                let slot = cursor;
                used.insert(slot);
                cursor += 1;
                Ok(slot)
            };
            if let Err(err) = child.remap_slots(target_slot, &mut alloc_slot, &mut mapping) {
                let _ = self.release_uploaded_map(h, ready);
                return Err(err);
            }
        }
        let o = self.objects.get_mut(id).unwrap();
        let max_slot = mapping
            .iter()
            .map(|(assigned, _)| *assigned)
            .max()
            .unwrap_or(target_slot)
            .max(target_slot);
        if o.images.len() <= max_slot {
            o.images.resize(max_slot + 1, None);
        }
        o.images[target_slot] = None;
        o.properties.remove(&format!("empty_slot/{target_slot}"));
        for (assigned, orig_slot) in mapping {
            o.properties.remove(&format!("empty_slot/{assigned}"));
            o.images[assigned] = ready.remove(&orig_slot);
        }
        let member = &mut o.bundle.as_mut().unwrap().images[requested];
        member.metadata["kind"] = json!(6);
        member.bytes = Arc::from([]);
        member.model = None;
        member.scene_model = None;
        member.nested = Some(Box::new(child));
        o.properties.insert(
            format!("save/replace/{requested}"),
            vec![Value::Text(path.to_owned())],
        );
        self.release_uploaded_map(h, ready)?;
        Ok(())
    }
    fn replace_nested_bundle(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        requested: usize,
        path: &str,
        job_key: &str,
    ) -> Result<bool> {
        ensure!(
            self.objects[id].bundle.is_some(),
            "QLIE nested animation replacement requires an animation slot"
        );
        self.image_job = None;
        if self
            .pending_nested_replace
            .as_ref()
            .is_some_and(|pending| pending.key != job_key)
        {
            self.cancel_pending_nested_replace(h)?;
        }
        if self.pending_nested_replace.is_none() {
            let bundle = if let Some(cached) = self.bundle_cache.get(path) {
                (**cached).clone()
            } else {
                if self
                    .load
                    .as_ref()
                    .is_some_and(|(expected, _)| expected != path)
                {
                    self.load = None;
                }
                if self.load.is_none() {
                    let task = self.spawn_replacement_load(h, path, None)?;
                    self.load = Some((path.into(), task));
                }
                let (expected, job) = self.load.as_mut().unwrap();
                ensure!(expected == path, "QLIE replacement resource ownership");
                let Some(loaded) = job.try_take()? else {
                    return Ok(false);
                };
                self.load = None;
                match loaded {
                    resources::Loaded::Bundle(bundle) => {
                        self.remember_bundle(path, &bundle);
                        bundle
                    }
                    resources::Loaded::Blob(_) | resources::Loaded::SaveSlot { .. } => {
                        bail!("QLIE nested animation resource mismatch: {path}")
                    }
                }
            };
            let mut queue = std::collections::VecDeque::new();
            bundle.collect_decodable_images(&mut queue);
            self.pending_nested_replace = Some(PendingNestedReplace {
                key: job_key.to_owned(),
                bundle,
                queue,
                active: Vec::new(),
                ready: BTreeMap::new(),
            });
        }
        let mut pending = self.pending_nested_replace.take().unwrap();
        let mut still_active = Vec::new();
        for (orig_slot, mut job) in pending.active {
            match job.poll() {
                Ok(ImageProcessState::Pending) => still_active.push((orig_slot, job)),
                Ok(ImageProcessState::Failed(e)) => {
                    let _ = self.release_uploaded_map(h, pending.ready);
                    bail!("QLIE nested replacement image: {e}");
                }
                Ok(ImageProcessState::Ready(image)) => {
                    match self.publish_and_cache_image(h, path, orig_slot, image) {
                        Ok(published) => {
                            if let Some(old) = pending.ready.insert(orig_slot, published) {
                                let _ = self.release_published_image(h, old.path.relative());
                            }
                        }
                        Err(err) => {
                            let _ = self.release_uploaded_map(h, pending.ready);
                            return Err(err);
                        }
                    }
                }
                Err(err) => {
                    let _ = self.release_uploaded_map(h, pending.ready);
                    return Err(err.into());
                }
            }
        }
        while still_active.len() < MAX_IMAGE_DECODE_JOBS {
            let Some((orig_slot, name, bytes)) = pending.queue.pop_front() else {
                break;
            };
            if let Some(published) = self.acquire_cached_image(path, orig_slot) {
                if let Some(old) = pending.ready.insert(orig_slot, published) {
                    let _ = self.release_published_image(h, old.path.relative());
                }
                continue;
            }
            let started = h
                .image_metadata(self.client)
                .and_then(|meta| meta.begin_encoded(&name, bytes));
            match started {
                Ok(job) => still_active.push((orig_slot, job)),
                Err(err) => {
                    let _ = self.release_uploaded_map(h, pending.ready);
                    return Err(err.into());
                }
            }
        }
        if !still_active.is_empty() || !pending.queue.is_empty() {
            pending.active = still_active;
            self.pending_nested_replace = Some(pending);
            return Ok(false);
        }
        self.install_replaced_bundle(h, id, requested, path, pending.bundle, pending.ready)?;
        Ok(true)
    }
    fn spawn_replacement_load(
        &mut self,
        h: &mut dyn HostServices,
        path: &str,
        save_slot: Option<&str>,
    ) -> Result<Task<resources::Loaded>> {
        let storage = h.storage(self.client)?;
        let client = self.client;
        if let Some(slot) = save_slot {
            let (dir, _) = save_metadata::split_save_dir(slot);
            let want_dir_list = !self.save_dir_cache.contains_key(dir);
            let slot_owned = slot.to_owned();
            let key = self.save_key();
            self.pool.spawn(move |cancel| {
                let outcome =
                    save_metadata::read(storage, &slot_owned, key, want_dir_list, &cancel)?;
                Ok(resources::Loaded::SaveSlot {
                    slot: slot_owned,
                    outcome: Box::new(outcome),
                })
            })
        } else {
            ensure!(!path.starts_with("$$$"), "unsupported QLIE virtual image {path}");
            let source = path.to_owned();
            self.pool
                .spawn(move |cancel| resources::load(storage, client, &source, &cancel))
        }
    }
    fn resolve_loaded_replacement(
        &mut self,
        path: &str,
        loaded: resources::Loaded,
    ) -> Result<Arc<[u8]>> {
        match loaded {
            resources::Loaded::Blob(bytes) => {
                if !path.starts_with("$$$") {
                    self.remember_blob(path, &bytes);
                }
                Ok(bytes)
            }
            resources::Loaded::SaveSlot { slot, outcome } => {
                self.store_read_outcome(&slot, &outcome);
                Ok(match outcome.result {
                    save_metadata::ReadResult::Ready { thumbnail, .. } => thumbnail,
                    save_metadata::ReadResult::Missing
                    | save_metadata::ReadResult::Invalid(_) => Arc::from([]),
                    save_metadata::ReadResult::Mutated(_) => {
                        bail!("QLIE save thumbnail/mutation completion mismatch")
                    }
                })
            }
            resources::Loaded::Bundle(_) => {
                bail!("QLIE nested animation replacement is not implemented")
            }
        }
    }
    pub(super) fn replace_image(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        index: usize,
        path: &str,
    ) -> Result<bool> {
        ensure!(index < 256, "QLIE image replacement index");
        let requested = index;
        // `n` in `\li,n,path` is the slot number and may exceed the animation
        // bundle: the save screen binds four cop states to Button_Move.b, whose
        // bundle holds three. The object keeps one image per slot and grows the
        // array on demand below, so a member only decides what already exists.
        let index = self.physical_slot(id, index);
        if path.is_empty() {
            self.cancel_pending_nested_replace(h)?;
            self.clear_replaced_slot(h, id, requested, index)?;
            return Ok(true);
        }
        // The caller tracks the requested slot (`\li,n` or `\l,...,slot`);
        // the bundle's physical member slot can differ from it.
        let job_key = format!("replace:{id}:{requested}:{path}");
        if is_game_thread_image_path(path) {
            return self.replace_game_thread_image(h, id, requested, index, path, &job_key);
        }
        if is_bundle_path(path) {
            return self.replace_nested_bundle(h, id, requested, path, &job_key);
        }
        self.cancel_pending_nested_replace(h)?;
        if self
            .image_job
            .as_ref()
            .is_some_and(|(k, _)| k != &job_key)
        {
            self.image_job = None;
        }
        let save_slot = parse_save_image_slot(path)?;
        let cache_path = match &save_slot {
            Some(slot) => format!("$$$saveimage,{slot}"),
            None => path.to_owned(),
        };
        if self.image_job.is_none() {
            if !is_movie_path(path) {
                if let Some(published) = self.acquire_cached_image(&cache_path, usize::MAX) {
                    self.install_replaced_image(h, id, requested, index, path, published)?;
                    return Ok(true);
                }
            }
            let mut cached_bytes: Option<Arc<[u8]>> = None;
            if let Some(slot) = &save_slot {
                if let Some(entry) = self.save_slot_cache.get(slot).cloned() {
                    match entry {
                        save_metadata::SlotCacheEntry::Missing
                        | save_metadata::SlotCacheEntry::Invalid(_) => {
                            self.clear_replaced_slot(h, id, requested, index)?;
                            return Ok(true);
                        }
                        save_metadata::SlotCacheEntry::Present { thumbnail, .. } => {
                            if thumbnail.is_empty() {
                                self.clear_replaced_slot(h, id, requested, index)?;
                                return Ok(true);
                            }
                            cached_bytes = Some(thumbnail);
                        }
                    }
                } else {
                    let (dir, leaf) = save_metadata::split_save_dir(slot);
                    if self
                        .save_dir_cache
                        .get(dir)
                        .is_some_and(|names| !names.contains(leaf))
                    {
                        self.remember_save_slot(slot, save_metadata::SlotCacheEntry::Missing);
                        self.clear_replaced_slot(h, id, requested, index)?;
                        return Ok(true);
                    }
                }
            } else if !path.starts_with("$$$") {
                if let Some(bytes) = self.blob_cache.get(path) {
                    cached_bytes = Some(bytes.clone());
                }
            }
            let bytes = match cached_bytes {
                Some(bytes) => bytes,
                None => {
                    if self
                        .load
                        .as_ref()
                        .is_some_and(|(expected, _)| expected != path)
                    {
                        self.load = None;
                    }
                    if self.load.is_none() {
                        let task = self.spawn_replacement_load(h, path, save_slot.as_deref())?;
                        self.load = Some((path.into(), task));
                    }
                    let (expected, job) = self.load.as_mut().unwrap();
                    ensure!(expected == path, "QLIE replacement resource ownership");
                    let loaded = match job.try_take() {
                        Ok(Some(loaded)) => {
                            self.load = None;
                            loaded
                        }
                        Ok(None) => return Ok(false),
                        Err(error) => {
                            self.load = None;
                            self.degrade_asset("image", path, format!("{error:#}"));
                            self.clear_replaced_slot(h, id, requested, index)?;
                            return Ok(true);
                        }
                    };
                    match self.resolve_loaded_replacement(path, loaded) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            self.degrade_asset("image", path, format!("{error:#}"));
                            self.clear_replaced_slot(h, id, requested, index)?;
                            return Ok(true);
                        }
                    }
                }
            };
            if bytes.is_empty() {
                self.clear_replaced_slot(h, id, requested, index)?;
                return Ok(true);
            }
            if is_movie_path(path) {
                // A movie in an ABMP slot is a kind-7 member: the shared media
                // decoder follows the slot's animation seek clock (render).
                ensure!(
                    self.objects[id]
                        .bundle
                        .as_ref()
                        .context("QLIE movie replacement requires an animation slot")?
                        .slot(index)
                        .is_some(),
                    "QLIE movie replacement slot"
                );
                self.retire_slot_contents(h, id, index, true)?;
                let o = self.objects.get_mut(id).unwrap();
                let member = o
                    .bundle
                    .as_mut()
                    .unwrap()
                    .slot_mut(index)
                    .context("QLIE movie replacement slot")?;
                member.metadata["kind"] = json!(7);
                member.bytes = bytes;
                o.properties.remove(&format!("empty_slot/{index}"));
                o.properties.insert(
                    format!("save/replace/{requested}"),
                    vec![Value::Text(path.to_owned())],
                );
                return Ok(true);
            }
            let decode_name = encoded_decode_name(path, save_slot.as_deref());
            match h.image_metadata(self.client)?.begin_encoded(&decode_name, bytes) {
                Ok(job) => self.image_job = Some((job_key, job)),
                Err(error) => {
                    self.degrade_asset("image", path, format!("{error:#}"));
                    self.clear_replaced_slot(h, id, requested, index)?;
                    return Ok(true);
                }
            }
        }
        match self.image_job.as_mut().unwrap().1.poll()? {
            ImageProcessState::Pending => Ok(false),
            ImageProcessState::Failed(error) => {
                self.image_job = None;
                self.degrade_asset("image", path, error);
                self.replace_image(h, id, requested, "")
            }
            ImageProcessState::Ready(image) => {
                let published =
                    self.publish_and_cache_image(h, &cache_path, usize::MAX, image)?;
                self.install_replaced_image(h, id, requested, index, path, published)?;
                self.image_job = None;
                Ok(true)
            }
        }
    }
    pub(super) fn put_parent(&mut self, h: &mut dyn HostServices, id: &str) -> Result<()> {
        let anchor = self.objects[id]
            .properties
            .get("anc")
            .and_then(|v| v.first())
            .map(Value::text)
            .filter(|a| a != id && self.objects.contains_key(a));
        let anchored = match anchor {
            Some(anchor) => Some(self.anchor_proxy(h, &anchor)?),
            None => None,
        };
        let o = &self.objects[id];
        let visible = self.is_object_visible(o);
        let parent = if let Some(proxy) = anchored {
            proxy
        } else if o.kind == "eff" {
            self.root_layer_for(o.thread)
        } else {
            self.camera_parent(o.thread, o.position[2])
        };
        let layers = if o.created {
            let mut layers = vec![json!({"op":"set_parent","id":o.layer,"parent":parent}),json!({"op":"set_visible","id":o.layer,"visible":visible}),
                json!({"op":"set_order","id":o.layer,"order":[o.position[2],0]}),
                json!({"op":"set_paint","id":o.layer,"paint":{"kind":"group"}}),
                json!({"op":"set_depth","id":o.layer,"depth":null})];
            // Layer order is global: the message glyph run carries the
            // object priority it was created with, so follow later changes.
            if let Some(message) = o.message.as_ref().filter(|m| m.created) {
                layers.push(json!({"op":"set_order","id":message.layer,"order":[o.position[2],0]}));
            }
            json!(layers)
        } else {
            // Native leaf priorities add object/key values before global
            // queue sorting. This root owns geometry, never a painter fence.
            json!([{"op":"put","layer":{"id":o.layer,"parent":parent,"rect":[o.position[0],o.position[1],self.config.canvas[0],self.config.canvas[1]],"order":[o.position[2],0],"visible":visible,"paint":{"kind":"group"}}},{"op":"set_depth","id":o.layer,"depth":null}])
        };
        let ds_suppressed = self.display_space.suppress_left_until_release
            && Self::object_display_space_rect(o).is_some();
        let enabled = o.thread == self.input_thread()
            && !o.locked
            && !ds_suppressed
            && self.input_mask_allows(o);
        let ui_registered = o.ui_registered;
        let widget_visible = visible && (o.kind == "bar" || o.hit_bounds.is_some());
        let mut ui = Vec::new();
        if ui_registered {
            if o.ui_visible != Some(widget_visible) {
                ui.push(json!({"op":"set_visible","id":o.layer,"visible":widget_visible}));
            }
            if o.ui_enabled != Some(enabled) {
                ui.push(json!({"op":"set_enabled","id":o.layer,"enabled":enabled}));
            }
        }
        let fresh = !o.created;
        let batch = json!({"layers":layers,"ui":ui});
        self.submit(h, batch)?;
        let o = self.objects.get_mut(id).unwrap();
        o.created = true;
        o.layer_visible = Some(visible);
        if ui_registered {
            o.ui_visible = Some(widget_visible);
            o.ui_enabled = Some(enabled);
        }
        if fresh {
            self.apply_alignment(h, id)?;
        }
        Ok(())
    }
    /// Stored `alg`/`alg2` percentages (+50 per alg unit) place the image's
    /// extent at the object position. Re-applied after every image load so a
    /// recreated layer keeps the alignment (BIMAN1 templates set
    /// `\alg,1,1` before the first background exists).
    pub(super) fn apply_alignment(&mut self, h: &mut dyn HostServices, id: &str) -> Result<()> {
        let o = &self.objects[id];
        let Some(alg) = o.properties.get("alg") else {
            return Ok(());
        };
        if !o.created {
            return Ok(());
        }
        let get = |i: usize| alg.get(i).and_then(|v| v.integer().ok()).unwrap_or(0) as f32;
        let (px, py) = (get(0), get(1));
        let size = o
            .bundle
            .as_ref()
            .map(|b| b.animation.size)
            .or_else(|| o.images.first().and_then(|v| v.as_ref()).map(|v| v.size))
            .unwrap_or(self.config.canvas);
        let layer: serde_json::Value =
            serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(o.layer))?)?;
        let mut transform = layer["transform"].clone();
        if !transform.is_object() {
            transform = json!({});
        }
        transform["object_anchor"] = json!(true);
        transform["texture_center_x"] = json!(size[0] as f32 * px / 100.);
        transform["texture_center_y"] = json!(size[1] as f32 * py / 100.);
        self.submit(h, json!({"layers":[{"op":"set_transform","id":o.layer,"transform":transform}]}))
    }
    /// 5D1644 multiplies an anchored object's matrix by its anchor's. A
    /// group proxy beside the anchor mirrors only that geometry, so the
    /// anchor's own visibility/opacity/paint are not inherited.
    pub(super) fn anchor_proxy(&mut self, h: &mut dyn HostServices, anchor: &str) -> Result<u32> {
        if let Some(proxy) = self.anchor_proxies.get(anchor) {
            return Ok(*proxy);
        }
        if !self.objects[anchor].created {
            self.put_parent(h, anchor)?;
        }
        let a = &self.objects[anchor];
        let proxy = 0x30000000u32
            .checked_add(a.layer)
            .context("QLIE anchor proxy identity")?;
        let parent = self.camera_parent(a.thread, a.position[2]);
        let [w, height] = self.config.canvas;
        self.submit(h, json!({"layers":[{"op":"put","layer":{"id":proxy,"parent":parent,"rect":[a.position[0],a.position[1],w,height],"order":[a.position[2],0],"paint":{"kind":"group"}}},{"op":"set_depth","id":proxy,"depth":null}]}))?;
        self.objects.get_mut(anchor).unwrap().anchor_parent = Some(parent);
        self.anchor_proxies.insert(anchor.into(), proxy);
        Ok(proxy)
    }
    /// Copy each anchor's sampled rect/transform to its proxy this frame.
    /// The parent edge is re-issued when the anchor's current camera differs
    /// from the one the proxy already sits in (single-valued camera
    /// authority, C30): a priority migration cannot leave it on a stale group.
    pub(super) fn update_anchor_proxies(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let mut commands = Vec::new();
        for (anchor, proxy) in &self.anchor_proxies {
            // A retired anchor's proxy keeps its last sampled geometry.
            let Some(a) = self.objects.get(anchor).filter(|a| a.created) else {
                continue;
            };
            let (layer, thread, priority) = (a.layer, a.thread, a.position[2]);
            let Ok(bytes) = h.query_engine(self.client, EngineQuery::Layer(layer)) else {
                continue;
            };
            let spec: serde_json::Value = serde_json::from_slice(&bytes)?;
            if spec.is_null() {
                continue;
            }
            // Reattach to the anchor's current camera so a priority migration
            // cannot leave the proxy on a stale camera group (audit E3).
            let parent = self.camera_parent(thread, priority);
            let stored = self.objects.get(anchor).and_then(|o| o.anchor_parent);
            if super::save_state::anchor_needs_reattach(stored, parent) {
                commands.push(json!({"op":"set_parent","id":proxy,"parent":parent}));
                if let Some(o) = self.objects.get_mut(anchor) {
                    o.anchor_parent = Some(parent);
                }
            }
            commands.push(json!({"op":"set_rect","id":proxy,"rect":spec["rect"]}));
            if !spec["transform"].is_null() {
                commands.push(json!({"op":"set_transform","id":proxy,"transform":spec["transform"]}));
            }
        }
        if !commands.is_empty() {
            self.submit(h, json!({"layers":commands}))?;
        }
        Ok(())
    }
    pub(super) fn position(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        duration: u64,
    ) -> Result<()> {
        self.position_repeated(h, id, duration, 0)
    }
    pub(super) fn position_repeated(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        duration: u64,
        repeat: i32,
    ) -> Result<()> {
        if !self.objects[id].created {
            return self.put_parent(h, id);
        }
        self.put_parent(h, id)?;
        let o = &self.objects[id];
        let layer = o.layer;
        let [x, y, z] = o.position;
        if duration == 0 {
            self.cancel_native_position(h, id)?;
            self.submit(h,json!({"layers":[{"op":"set_rect","id":layer,"rect":[x,y,self.config.canvas[0],self.config.canvas[1]]},{"op":"set_order","id":layer,"order":[z,0]}]}))?;
        } else {
            let mode = self.objects[id]
                .properties
                .get("mm")
                .and_then(|v| v.first())
                .map(Value::integer)
                .transpose()?
                .unwrap_or(3);
            if mode == 6 {
                return self.begin_jitter_position(h, id, duration, repeat);
            }
            self.cancel_native_position(h, id)?;
            let easing = self.property_easing(id, "mm")?;
            self.submit(h,json!({"layers":[{"op":"begin_motion","id":layer,"track":{"property":"x","to":x,"duration":duration,"repeat":repeat,"easing":easing}},{"op":"begin_motion","id":layer,"track":{"property":"y","to":y,"duration":duration,"repeat":repeat,"easing":easing}}]}))?;
        }
        Ok(())
    }
    /// eff\\i: end every screen effect and hide the captured buffer.
    pub(super) fn effect_reset(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let capture = self.capture_id(0);
        self.end_screen_effects(h)?;
        self.cancel_animated_transition(h)?;
        self.rule_fade = None;
        self.capture_waiting = false;
        self.effect_priority = 65535;
        if self.capture {
            self.submit(
                h,
                json!({"canvases":[{"op":"clear","id":capture,"color":[0,0,0,255]}],"layers":[{"op":"end_motion","id":capture},{"op":"set_filter","id":capture,"filter":null},{"op":"set_visible","id":capture,"visible":false}]}),
            )?;
        }
        Ok(())
    }
    pub(super) fn effect(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        let target = self
            .objects
            .get(&m.scope)
            .context("QLIE effect target absent")?
            .thread;
        if target != self.host_thread {
            ensure!(
                target == ThreadKind::Game && self.host_thread == ThreadKind::System,
                "QLIE effect source-thread context"
            );
            let mut game = self
                .suspended_host
                .take()
                .context("QLIE paused game graphic absent")?;
            game.exchange_graphic(self);
            self.host_thread = ThreadKind::Game;
            let result = self.effect_current(h, m, op, a);
            self.host_thread = ThreadKind::System;
            game.exchange_graphic(self);
            self.suspended_host = Some(game);
            return result;
        }
        self.effect_current(h, m, op, a)
    }
    fn effect_current(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        op: &str,
        a: &[Value],
    ) -> Result<bool> {
        let capture = self.capture_id(0);
        let eff = Self::builtin("eff", self.host_thread);
        let root = self.root_layer_for(self.host_thread);
        let [w, height] = self.config.canvas;
        match op {
            "?c" => {
                ensure!(a.is_empty(), "QLIE capture-state query ABI");
                // Native 6DCBE8 ('?c'): ResultInt[0] is (+77 == 1),
                // ResultInt[1] is the retained capture/fade priority (+97).
                // A running fade is not an awaiting-capture state.
                m.result(0, Value::Int(i32::from(self.capture_waiting)));
                m.result(1, Value::Int(self.effect_priority));
            }
            "fdm" => {
                ensure!((1..=2).contains(&a.len()), "QLIE fade mode ABI");
                let mut mode = i32::from(a[0].integer()? as u8);
                if !matches!(mode,1..=4|7..=8|12..=20) {
                    mode = 1;
                }
                let strength = a
                    .get(1)
                    .map(Value::integer)
                    .transpose()?
                    .unwrap_or(100)
                    .clamp(0, 200);
                self.objects
                    .get_mut(&eff)
                    .context("QLIE effect state")?
                    .properties
                    .insert(op.into(), vec![Value::Int(mode), Value::Int(strength)]);
            }
            // mb (6BA0F4 +4C) makes 6B9010 request a full presenter redraw
            // each frame (568D70); vtn (+71) selects the effect sounds'
            // volume track. Both are kept; the engine always redraws.
            "dc" | "sc" | "v" | "fdp" | "pri" | "mb" | "vtn" => {
                // ImoGraphic keeps sound routing and the fade transform until
                // the next transition; setting these does not draw or play.
                self.objects
                    .get_mut(&eff)
                    .context("QLIE effect state")?
                    .properties
                    .insert(op.into(), a.to_vec());
            }
            // Queries of the stored effect state (6DCBE8): ?v +6D, ?dc +60,
            // ?sc, ?vtn +71, ?mb (1 when set, else 0), ?fdm mode/strength,
            // ?bg the background colour.
            "?v" | "?dc" | "?sc" | "?vtn" | "?mb" | "?bg" => {
                let key = &op[1..];
                let value = self
                    .objects
                    .get(&eff)
                    .and_then(|o| o.properties.get(key))
                    .and_then(|v| v.first())
                    .cloned();
                let value = match op {
                    "?mb" => Value::Int(i32::from(value.map(|v| v.integer()).transpose()?.unwrap_or(0) == 1)),
                    _ => value.unwrap_or(Value::Int(0)),
                };
                m.result(0, value);
            }
            "?fdm" => {
                let values = self.objects.get(&eff).and_then(|o| o.properties.get("fdm")).cloned().unwrap_or_default();
                m.result(0, values.first().cloned().unwrap_or(Value::Int(1)));
                m.result(1, values.get(1).cloned().unwrap_or(Value::Int(100)));
            }
            "bg" => {
                let c = a.first().context("QLIE background colour")?.integer()? as u32;
                if let Some(o) = self.objects.get_mut(&eff) {
                    o.properties.insert("bg".into(), vec![Value::Int(c as i32)]);
                }
                self.submit(h,json!({"layers":[{"op":"set_solid_color","id":root,"color":[(c>>16)&255,(c>>8)&255,c&255,255]}]}))?;
            }
            "c" => {
                ensure!(a.len() <= 1, "QLIE capture ABI");
                // BufferCapture (6B9DCC) retains the first pending capture.
                // Recapturing here loses the old scene before a deferred fade.
                if self.capture_waiting {
                    return Ok(true);
                }
                self.end_screen_effects(h)?;
                self.cancel_animated_transition(h)?;
                self.rule_fade = None;
                let create = if !self.capture {
                    vec![json!({"op":"create","id":capture,"width":w,"height":height})]
                } else {
                    vec![]
                };
                let mut commands = create;
                commands.push(json!({"op":"clear","id":capture,"color":[0,0,0,255]}));
                commands.push(json!({"op":"copy_subtree","source":root,"destination":capture,"rect":[0,0,w,height],"position":[0,0]}));
                let priority = a.first().map(Value::integer).transpose()?.unwrap_or(60000);
                if !self.capture_scene(
                    h,
                    commands,
                    priority,
                    capture::single_thread_capture(self.host_thread),
                )? {
                    return Ok(false);
                }
                // Native Draw6B9010 case1 presents the frozen old scene while
                // script/resource work prepares its replacement. Materialize
                // the public capture layer now, so an immediate eff\i and the
                // first rule-image fade have a real owned presentation too.
                self.submit(h,json!({"canvases":[{"op":"present_target","id":capture,"layer":capture,"parent":root,"order":priority}],"layers":[{"op":"end_motion","id":capture},{"op":"set_visible","id":capture,"visible":true},{"op":"set_filter","id":capture,"filter":null},{"op":"set_opacity","id":capture,"opacity":255}]}))?;
                self.capture = true;
                self.capture_waiting = true;
                self.effect_priority = priority;
            }
            "fdi" | "fdo" if a.first().map(Value::integer).transpose()? == Some(2) => {
                // 6DCBE8 mode 2: two 6B9AD8 blends. The first installs the
                // ARGB colour at once, the second fades it to alpha 0 (its
                // rgb kept) over the duration; +94 selects the blend mode.
                ensure!(a.len() >= 3, "QLIE colour transition ABI");
                let duration = a[1].integer()?.max(0) as u64;
                let colour = a[2].integer()? as u32;
                let mode = a.get(3).map(Value::integer).transpose()?.unwrap_or(0);
                ensure!((0..=6).contains(&mode), "QLIE colour transition blend {mode}");
                let priority = a.get(4).map(Value::integer).transpose()?.unwrap_or(60000);
                let easing = self.property_easing(&eff, "fdm")?;
                let flash = capture + 4;
                let rgb = [(colour >> 16) & 255, (colour >> 8) & 255, colour & 255, 255];
                let alpha = colour >> 24;
                // Case 8 fills with raster 3+mode. 55E8EC maps object
                // selectors 1->3, 0/2->4, 4->5, 5->7, 6->9; 538138 gives each
                // even raster its odd predecessor's operation.
                let selector = [1u8, 0, 4, 4, 5, 5, 6][mode as usize];
                let blend = super::animation::blend(selector);
                let mut commands = Vec::new();
                if std::mem::replace(&mut self.colour_flash, true) {
                    commands.push(json!({"op":"remove","id":flash}));
                }
                commands.push(json!({"op":"put","layer":{"id":flash,"parent":root,"rect":[0,0,w,height],"order":[priority,2],"opacity":alpha,"blend":blend,"paint":{"kind":"solid","color":rgb}}}));
                // fdo installs the rgb at alpha 0 and fades it in instead.
                let (from, to) = if op == "fdo" { (0, alpha) } else { (alpha, 0) };
                commands.push(json!({"op":"begin_motion","id":flash,"track":{"property":"opacity","from":from,"to":to,"duration":duration,"easing":easing}}));
                self.submit(h, json!({"layers":commands}))?;
                self.effect_priority = priority;
            }
            "fdi" if a.first().map(Value::integer).transpose()? == Some(4) => {
                // 6B8C98 / 6B9010 case 10: the capture stays opaque until
                // progress 111, fades out by 143, while the screen below the
                // effect priority is pixelated in cells of 2*min(p, 255-p).
                ensure!(self.capture, "QLIE fade requires captured scene");
                ensure!(a.len() >= 2, "QLIE mosaic transition ABI");
                let duration = a[1].integer()?.max(0) as u64;
                let priority = a.get(3).map(Value::integer).transpose()?.unwrap_or(60000);
                let easing = self.property_easing(&eff, "fdm")?;
                self.cancel_animated_transition(h)?;
                self.rule_fade = None;
                let clock = capture + 2;
                let backdrop = capture + 3;
                self.submit(h, json!({
                    "canvases":[{"op":"present_target","id":capture,"layer":capture,"parent":root,"order":priority}],
                    "layers":[
                        {"op":"end_motion","id":capture},
                        {"op":"set_visible","id":capture,"visible":true},
                        {"op":"set_filter","id":capture,"filter":null},
                        {"op":"set_opacity","id":capture,"opacity":255},
                        {"op":"put","layer":{"id":clock,"parent":root,"rect":[0,0,1,1],"visible":false,"paint":{"kind":"solid","color":[0,0,0,0]}}},
                        {"op":"begin_motion","id":clock,"track":{"property":"x","from":0,"to":255,"duration":duration,"easing":easing}},
                        {"op":"put","layer":{"id":backdrop,"parent":root,"rect":[0,0,w,height],"order":[priority,1],"paint":{"kind":"backdrop"}}}
                    ]}))?;
                self.mosaic = Some(priority);
                self.capture_waiting = false;
                self.effect_priority = priority;
            }
            // fdo modes other than 0..3 have no handler; a .b rule is ignored
            // by 6BA524.
            "fdo" if !matches!(a.first().map(Value::integer).transpose()?, Some(0 | 1 | 3))
                || a.get(2).map(Value::text).unwrap_or_default().to_ascii_lowercase().ends_with(".b") => {}
            // fdi/fdo (6B9A70/6B9AA4, 6B9BBC/6B9C70): fade-in reveals the
            // scene under the capture; fade-out (states 3/5) runs the same
            // progress backwards, bringing the capture back over the scene.
            "fdi" | "fdo" => {
                ensure!(self.capture, "QLIE fade requires captured scene");
                ensure!(a.len() >= 2, "QLIE fade ABI");
                let (from, to) = if op == "fdo" { (0, 255) } else { (255, 0) };
                ensure!(
                    matches!(a[0].integer()?, 0 | 1 | 3),
                    "QLIE transition mode {} requires its native effect mapping",
                    a[0].text()
                );
                let filename = a.get(2).map(Value::text).unwrap_or_default();
                let duration = a[1].integer()?.max(0) as u64;
                //6DCF18/6DD0E5 (and BIMAN5321BC) supply60000 when the
                //script omits priority. i32::MAX is not an infinity sentinel:
                //TABMP adds it in single precision before queue quantization,
                //where that invented default rounds beyond signed32-bit.
                let priority = a
                    .get(3)
                    .map(Value::integer)
                    .transpose()?
                    .unwrap_or(60000);
                let easing = self.property_easing(&eff, "fdm")?;
                if !filename.is_empty() {
                    let path = self.resolve(m, &filename)?;
                    if path.to_ascii_lowercase().ends_with(".b") {
                        let second = a.get(4).map(Value::integer).transpose()?.unwrap_or(-1) == 1;
                        return self
                            .animated_transition(h, &path, duration, priority, easing, second);
                    }
                }
                self.cancel_animated_transition(h)?;
                if filename.is_empty() {
                    self.rule_fade = None;
                    self.submit(h,json!({"canvases":[{"op":"present_target","id":capture,"layer":capture,"parent":root,"order":priority}],"layers":[{"op":"set_visible","id":capture,"visible":true},{"op":"set_filter","id":capture,"filter":null},{"op":"set_opacity","id":capture,"opacity":from},{"op":"begin_motion","id":capture,"track":{"property":"opacity","from":from,"to":to,"duration":duration,"easing":easing}}]}))?;
                } else {
                    let path = self.resolve(m, &filename)?;
                    if self.objects[&eff].asset.as_deref() != Some(&path)
                        || self.objects[&eff].preparing
                    {
                        // Preparation is worker-owned; the old transition is
                        // cancelled before its immutable rule lease is retired.
                        self.rule_fade = None;
                        if !self.load_image(h, &eff, &path)? {
                            return Ok(false);
                        }
                    }
                    let rule = match self.prepare_rule(h, &eff, &path)? {
                        rule_prepare::RuleState::Pending => return Ok(false),
                        rule_prepare::RuleState::Ready(rule) => Some(rule),
                        rule_prepare::RuleState::Unavailable => None,
                    };
                    let power = a
                        .get(4)
                        .map(Value::integer)
                        .transpose()?
                        .unwrap_or(-1)
                        .clamp(0, 255) as f32;
                    let clock = capture + 1;
                    let mut commands = vec![json!({"op":"end_motion","id":capture})];
                    if !self.effect_clock {
                        commands.push(json!({"op":"put","layer":{"id":clock,"parent":root,"rect":[0,0,1,1],"visible":false,"paint":{"kind":"solid","color":[0,0,0,0]}}}));
                    } else {
                        commands.push(json!({"op":"end_motion","id":clock}));
                    }
                    commands.push(json!({"op":"begin_motion","id":clock,"track":{"property":"x","from":from,"to":to,"duration":duration,"easing":easing}}));
                    commands.push(json!({"op":"set_visible","id":capture,"visible":true}));
                    match &rule {
                        Some(rule) => {
                            commands.push(json!({"op":"set_opacity","id":capture,"opacity":255}));
                            commands.push(json!({"op":"set_filter","id":capture,"filter":{"mask":{"asset":rule,"channel":"red","offset":255.*(power+1.),"scale":-power,"preserve_source_alpha":true}}}));
                        }
                        None => {
                            // Rule image unavailable: keep the transition as a
                            // plain capture fade with the same timing.
                            commands.push(json!({"op":"set_opacity","id":capture,"opacity":from}));
                            commands.push(json!({"op":"set_filter","id":capture,"filter":null}));
                            commands.push(json!({"op":"begin_motion","id":capture,"track":{"property":"opacity","from":from,"to":to,"duration":duration,"easing":easing}}));
                        }
                    }
                    self.submit(h,json!({"canvases":[{"op":"present_target","id":capture,"layer":capture,"parent":root,"order":priority}],"layers":commands}))?;
                    self.effect_clock = true;
                    self.rule_fade = rule.map(|rule| (rule, power, op == "fdo"));
                }
                self.capture_waiting = false;
                self.effect_priority = priority;
            }
            "i" => self.effect_reset(h)?,
            _ => bail!("unsupported QLIE effect method \\{op}"),
        }
        Ok(true)
    }
    /// Drop a running mosaic and the colour-blend layer (eff\\c, eff\\i).
    fn end_screen_effects(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let capture = self.capture_id(0);
        let mut commands = Vec::new();
        if std::mem::take(&mut self.colour_flash) {
            commands.push(json!({"op":"remove","id":capture + 4}));
        }
        if self.mosaic.take().is_some() {
            commands.push(json!({"op":"remove","id":capture + 3}));
            commands.push(json!({"op":"remove","id":capture + 2}));
        }
        if commands.is_empty() {
            return Ok(());
        }
        self.submit(h, json!({"layers":commands}))
    }
    /// Apply the loose image files bound by `\l,file,slot0,slot1,...` once the
    /// animation container has finished decoding its embedded parts, batching
    /// up to `MAX_IMAGE_DECODE_JOBS` cold slots in parallel.
    pub(super) fn update_slot_overrides(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.update_slot_overrides_for(h, None)
    }
    fn poll_slot_override_batch(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let mut remaining = Vec::new();
        for mut job in std::mem::take(&mut self.slot_override_batch) {
            let still_wanted = self.objects.get(&job.object).is_some_and(|o| {
                o.properties
                    .get(&format!("load/slot/{}", job.requested))
                    .and_then(|v| v.first())
                    .map(Value::text)
                    .is_some_and(|path| path == job.path)
            });
            if !still_wanted {
                continue;
            }
            if let SlotOverrideState::Loading(task) = &mut job.state {
                let Some(loaded) = task.try_take()? else {
                    remaining.push(job);
                    continue;
                };
                let bytes = self.resolve_loaded_replacement(&job.path, loaded)?;
                if bytes.is_empty() {
                    self.clear_replaced_slot(h, &job.object, job.requested, job.physical)?;
                    if let Some(object) = self.objects.get_mut(&job.object) {
                        object.properties.remove(&format!("load/slot/{}", job.requested));
                    }
                    continue;
                }
                let save_slot = parse_save_image_slot(&job.path)?;
                let cache_path = match &save_slot {
                    Some(slot) => format!("$$$saveimage,{slot}"),
                    None => job.path.clone(),
                };
                let decode_name = encoded_decode_name(&job.path, save_slot.as_deref());
                job.state = SlotOverrideState::Decoding {
                    cache_path,
                    job: h.image_metadata(self.client)?.begin_encoded(&decode_name, bytes)?,
                };
            }
            if let SlotOverrideState::Decoding {
                cache_path,
                job: decode,
            } = &mut job.state
            {
                match decode.poll()? {
                    ImageProcessState::Pending => {
                        remaining.push(job);
                    }
                    ImageProcessState::Failed(e) => bail!("QLIE replacement image: {e}"),
                    ImageProcessState::Ready(image) => {
                        let published =
                            self.publish_and_cache_image(h, cache_path, usize::MAX, image)?;
                        self.install_replaced_image(
                            h,
                            &job.object,
                            job.requested,
                            job.physical,
                            &job.path,
                            published,
                        )?;
                        if let Some(object) = self.objects.get_mut(&job.object) {
                            object.properties.remove(&format!("load/slot/{}", job.requested));
                        }
                    }
                }
            }
        }
        self.slot_override_batch = remaining;
        Ok(())
    }
    pub(super) fn update_slot_overrides_for(
        &mut self,
        h: &mut dyn HostServices,
        target: Option<&str>,
    ) -> Result<()> {
        self.poll_slot_override_batch(h)?;
        if !self.slot_overrides_dirty && target.is_none() {
            return Ok(());
        }
        let pending_objects: Vec<(String, Vec<(usize, String)>)> = self
            .objects
            .iter()
            .filter(|(id, object)| {
                target.is_none_or(|wanted| *id == wanted)
                    && object.bundle.is_some()
                    && !object.preparing
            })
            .filter_map(|(id, object)| {
                let mut slots = object
                    .properties
                    .iter()
                    .filter_map(|(key, value)| {
                        let slot = key.strip_prefix("load/slot/")?.parse::<usize>().ok()?;
                        let path = value.first().map(Value::text).unwrap_or_default();
                        (!path.is_empty()).then_some((slot, path))
                    })
                    .collect::<Vec<_>>();
                slots.sort_by_key(|(slot, _)| *slot);
                (!slots.is_empty()).then(|| (id.clone(), slots))
            })
            .collect();
        let Some((id, slots)) = pending_objects.into_iter().next() else {
            if self.slot_override_batch.is_empty()
                && !self.objects.values().any(|object| {
                    object
                        .properties
                        .keys()
                        .any(|key| key.starts_with("load/slot/"))
                })
            {
                self.slot_overrides_dirty = false;
            }
            return Ok(());
        };
        // Fast pass: immediately install every slot whose decoded image or
        // missing/empty status is already cached, removing `load/slot/*`.
        let mut cold_slots = Vec::new();
        for (requested, path) in slots {
            let physical = self.physical_slot(&id, requested);
            if path.is_empty() {
                self.clear_replaced_slot(h, &id, requested, physical)?;
                if let Some(object) = self.objects.get_mut(&id) {
                    object.properties.remove(&format!("load/slot/{requested}"));
                }
                continue;
            }
            if is_movie_path(&path) || is_bundle_path(&path) {
                cold_slots.push((requested, physical, path));
                continue;
            }
            let save_slot = parse_save_image_slot(&path)?;
            let cache_path = match &save_slot {
                Some(slot) => format!("$$$saveimage,{slot}"),
                None => path.clone(),
            };
            if let Some(published) = self.acquire_cached_image(&cache_path, usize::MAX) {
                self.install_replaced_image(h, &id, requested, physical, &path, published)?;
                if let Some(object) = self.objects.get_mut(&id) {
                    object.properties.remove(&format!("load/slot/{requested}"));
                }
                continue;
            }
            if let Some(slot) = &save_slot {
                if let Some(entry) = self.save_slot_cache.get(slot).cloned() {
                    match entry {
                        save_metadata::SlotCacheEntry::Missing
                        | save_metadata::SlotCacheEntry::Invalid(_) => {
                            self.clear_replaced_slot(h, &id, requested, physical)?;
                            if let Some(object) = self.objects.get_mut(&id) {
                                object.properties.remove(&format!("load/slot/{requested}"));
                            }
                            continue;
                        }
                        save_metadata::SlotCacheEntry::Present { thumbnail, .. } => {
                            if thumbnail.is_empty() {
                                self.clear_replaced_slot(h, &id, requested, physical)?;
                                if let Some(object) = self.objects.get_mut(&id) {
                                    object.properties.remove(&format!("load/slot/{requested}"));
                                }
                                continue;
                            }
                        }
                    }
                } else {
                    let (dir, leaf) = save_metadata::split_save_dir(slot);
                    if self
                        .save_dir_cache
                        .get(dir)
                        .is_some_and(|names| !names.contains(leaf))
                    {
                        self.remember_save_slot(slot, save_metadata::SlotCacheEntry::Missing);
                        self.clear_replaced_slot(h, &id, requested, physical)?;
                        if let Some(object) = self.objects.get_mut(&id) {
                            object.properties.remove(&format!("load/slot/{requested}"));
                        }
                        continue;
                    }
                }
            }
            cold_slots.push((requested, physical, path));
        }
        // Start up to `MAX_IMAGE_DECODE_JOBS` concurrent cold slot loads/decodes.
        for (requested, physical, path) in cold_slots {
            if self
                .slot_override_batch
                .iter()
                .any(|job| job.object == id && job.requested == requested)
            {
                continue;
            }
            if is_movie_path(&path) || is_bundle_path(&path) || is_game_thread_image_path(&path) {
                let job_key = format!("replace:{id}:{requested}:{path}");
                let owns_job = self
                    .image_job
                    .as_ref()
                    .is_some_and(|(key, _)| key == &job_key);
                let owns_nested = self
                    .pending_nested_replace
                    .as_ref()
                    .is_some_and(|pending| pending.key == job_key);
                let owns_thread = self
                    .thread_image
                    .as_ref()
                    .is_some_and(|(key, _, _)| key == &job_key);
                let owns_load = self.load.as_ref().is_some_and(|(expected, _)| expected == &path);
                let other_busy = (self.image_job.is_some() && !owns_job)
                    || (self.pending_nested_replace.is_some() && !owns_nested)
                    || (self.thread_image.is_some() && !owns_thread)
                    || (self.load.is_some() && !owns_load)
                    || self.objects.values().any(|object| object.preparing);
                if !other_busy && self.replace_image(h, &id, requested, &path)? {
                    if let Some(object) = self.objects.get_mut(&id) {
                        object.properties.remove(&format!("load/slot/{requested}"));
                    }
                }
                continue;
            }
            if self.slot_override_batch.len() >= MAX_IMAGE_DECODE_JOBS {
                break;
            }
            let save_slot = parse_save_image_slot(&path)?;
            let cache_path = match &save_slot {
                Some(slot) => format!("$$$saveimage,{slot}"),
                None => path.clone(),
            };
            let cached_bytes = match &save_slot {
                Some(slot) => match self.save_slot_cache.get(slot) {
                    Some(save_metadata::SlotCacheEntry::Present { thumbnail, .. }) => {
                        Some(thumbnail.clone())
                    }
                    _ => None,
                },
                None => self.blob_cache.get(&path).cloned(),
            };
            let state = match cached_bytes {
                Some(bytes) => {
                    if bytes.is_empty() {
                        self.clear_replaced_slot(h, &id, requested, physical)?;
                        if let Some(object) = self.objects.get_mut(&id) {
                            object.properties.remove(&format!("load/slot/{requested}"));
                        }
                        continue;
                    }
                    let decode_name = encoded_decode_name(&path, save_slot.as_deref());
                    SlotOverrideState::Decoding {
                        cache_path,
                        job: h.image_metadata(self.client)?.begin_encoded(&decode_name, bytes)?,
                    }
                }
                None => SlotOverrideState::Loading(self.spawn_replacement_load(
                    h,
                    &path,
                    save_slot.as_deref(),
                )?),
            };
            self.slot_override_batch.push(SlotOverrideJob {
                object: id.clone(),
                requested,
                physical,
                path,
                state,
            });
        }
        // Poll immediately in case any blob-cached job completed synchronously on start.
        if !self.slot_override_batch.is_empty() {
            self.poll_slot_override_batch(h)?;
        }
        Ok(())
    }
    pub(super) fn update_visuals(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.update_native_positions(h)?;
        self.update_anchor_proxies(h)?;
        let eff = Self::builtin("eff", self.host_thread);
        let capture = self.capture_id(0);
        let clock = self.capture_id(1);
        self.update_generators(h)?;
        if let Some(end) = self.animated_fade {
            let clock: serde_json::Value =
                serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(clock))?)?;
            let time = clock["rect"][0]
                .as_f64()
                .context("QLIE animated transition clock")?
                .max(0.) as u64;
            let o = self.objects.get_mut(&eff).unwrap();
            o.offset = time;
            o.started = h.now_ms();
            if time >= end {
                self.cancel_animated_transition(h)?;
            }
        }
        if self.mosaic.is_some() {
            let clock: serde_json::Value = serde_json::from_slice(
                &h.query_engine(self.client, EngineQuery::Layer(capture + 2))?,
            )?;
            let x = clock["rect"][0].as_f64().context("QLIE mosaic clock")?;
            let p = ((x + 0.5) as i32).clamp(0, 255);
            let alpha = (255 * (255 - p - 112) / 32).clamp(0, 255);
            let cell = 2 * p.min(255 - p);
            let [w, height] = self.config.canvas;
            let filter = if cell >= 2 {
                // 568CC0 pixelates square cells anchored at the screen origin.
                let cell = cell as f32;
                json!({"distortion":{"kind":"quantized","steps":[(w as f32 / cell).max(1.),(height as f32 / cell).max(1.)],"phase":[0.,0.]}})
            } else {
                serde_json::Value::Null
            };
            let mut commands = vec![
                json!({"op":"set_opacity","id":capture,"opacity":alpha}),
                json!({"op":"set_filter","id":capture + 3,"filter":filter}),
            ];
            if p >= 255 {
                commands.push(json!({"op":"remove","id":capture + 3}));
                commands.push(json!({"op":"remove","id":capture + 2}));
                commands.push(json!({"op":"set_visible","id":capture,"visible":false}));
                self.mosaic = None;
            }
            self.submit(h, json!({"layers":commands}))?;
        }
        if let Some((asset, power, fade_out)) = self.rule_fade.clone() {
            let clock: serde_json::Value =
                serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(clock))?)?;
            let alpha = clock["rect"][0]
                .as_f64()
                .context("QLIE transition clock sample")? as f32;
            // A fade-out keeps its final (fully covering) mask.
            if alpha <= 0. && !fade_out {
                self.submit(
                    h,
                    json!({"layers":[{"op":"set_visible","id":capture,"visible":false}]}),
                )?;
                self.rule_fade = None;
            } else {
                self.submit(h,json!({"layers":[{"op":"set_filter","id":capture,"filter":{"mask":{"asset":asset,"channel":"red","offset":alpha*(power+1.),"scale":-power,"preserve_source_alpha":true}}}]}))?;
            }
        }
        super::render::update(self, h).context("QLIE object presentation")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        image_processing::{ImageJob, ImageProcess, ImageProcessState, RgbaImage},
        path::{Mount, VfsPath},
        service::{
            AudioRequest, ClientStorage, FileSystem, ImageMetadata, LogReceipt, MemoryAssetReader,
            StorageMetadata, UploadedImage,
        },
        Error, Result as CoreResult,
    };
    use std::sync::Mutex;

    struct MemStorage {
        files: Mutex<BTreeMap<String, Vec<u8>>>,
        reads: std::sync::atomic::AtomicUsize,
    }
    impl MemStorage {
        fn with_files(files: BTreeMap<String, Vec<u8>>) -> Arc<Self> {
            Arc::new(Self {
                files: Mutex::new(files),
                reads: std::sync::atomic::AtomicUsize::new(0),
            })
        }
    }
    impl ClientStorage for MemStorage {
        fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.files
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(Error::NotFound)
        }
        fn open_asset(&self, path: &VfsPath) -> CoreResult<Arc<dyn crysirror_core::service::AssetReader>> {
            let bytes = self.read(path)?;
            Ok(Arc::new(MemoryAssetReader(bytes.into())))
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Err(Error::Unsupported("read-only test storage"))
        }
        fn remove(&self, _: &VfsPath) -> CoreResult<()> {
            Err(Error::Unsupported("read-only test storage"))
        }
        fn list(&self, _: Mount, _: &str) -> CoreResult<Vec<String>> {
            Ok(self.files.lock().unwrap().keys().cloned().collect())
        }
        fn metadata(&self, _: Mount, relative: &str) -> CoreResult<Option<StorageMetadata>> {
            let files = self.files.lock().unwrap();
            Ok(files.get(relative).map(|b| StorageMetadata {
                is_directory: false,
                size: Some(b.len() as u64),
                created_ms: None,
                modified_ms: None,
                accessed_ms: None,
            }))
        }
    }

    struct ReadyJob {
        client: ClientId,
        polls: u32,
    }
    impl ImageProcess for ReadyJob {
        fn poll(&mut self) -> CoreResult<ImageProcessState> {
            self.polls += 1;
            if self.polls == 1 {
                return Ok(ImageProcessState::Pending);
            }
            let img = RgbaImage::new(self.client, [1, 1], Arc::from([255u8, 255, 255, 255]))?;
            Ok(ImageProcessState::Ready(Arc::new(img)))
        }
    }

    struct StubImageMetadata {
        client: ClientId,
    }
    impl ImageMetadata for StubImageMetadata {
        fn size(&self, _asset: &str) -> CoreResult<[u32; 2]> {
            Ok([1, 1])
        }
        fn begin_encoded(&self, _name: &str, _bytes: Arc<[u8]>) -> CoreResult<ImageJob> {
            Ok(Box::new(ReadyJob {
                client: self.client,
                polls: 0,
            }))
        }
    }

    struct VisualTestHost {
        storage: Arc<MemStorage>,
        published_count: std::sync::atomic::AtomicUsize,
        released: Mutex<Vec<String>>,
    }
    impl VisualTestHost {
        fn new(storage: Arc<MemStorage>) -> Self {
            Self {
                storage,
                published_count: std::sync::atomic::AtomicUsize::new(0),
                released: Mutex::new(Vec::new()),
            }
        }
    }
    impl FileSystem for VisualTestHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Ok(())
        }
    }
    impl HostServices for VisualTestHost {
        fn now_ms(&self) -> u64 {
            100
        }
        fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> CoreResult<()> {
            Ok(())
        }
        fn submit_audio(&mut self, _: ClientId, _: AudioRequest) -> CoreResult<()> {
            Ok(())
        }
        fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
            Ok(self.storage.clone())
        }
        fn append_log(&mut self, client: ClientId, _: &str) -> CoreResult<LogReceipt> {
            Ok(LogReceipt {
                client,
                sequence: 1,
            })
        }
        fn image_metadata(&mut self, client: ClientId) -> CoreResult<Arc<dyn ImageMetadata>> {
            Ok(Arc::new(StubImageMetadata { client }))
        }
        fn publish_image_resource(
            &mut self,
            _: ClientId,
            id: u32,
            image: Arc<dyn crysirror_core::image_processing::ImageResource>,
        ) -> CoreResult<UploadedImage> {
            self.published_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(UploadedImage {
                path: VfsPath::new(Mount::Asset, &format!("published/{id}.rgba"))?,
                size: image.size(),
                opaque: image.opaque(),
            })
        }
        fn release_image_resource(&mut self, _: ClientId, path: &str) -> CoreResult<()> {
            self.released.lock().unwrap().push(path.to_owned());
            Ok(())
        }
    }

    fn test_vm() -> QlieVm {
        QlieVm::new(
            ClientId(1),
            crate::adapter::Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn load_image_supersedes_abandoned_preparing_owner() {
        let mut vm = test_vm();
        vm.objects.insert(
            "eff".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "eff".into(),
                layer: 10,
                preparing: true,
                asset: Some("old.png".into()),
                ..Default::default()
            },
        );
        vm.load = Some((
            "old.png".into(),
            vm.pool
                .spawn(|_| Ok(resources::Loaded::Blob(Arc::from(b"stale".as_slice()))))
                .unwrap(),
        ));

        let mut host = VisualTestHost::new(MemStorage::with_files(BTreeMap::from([(
            "new.png".into(),
            b"PNGDATA".to_vec(),
        )])));

        // Must supersede the stale "old.png" preparation without failing on
        // "QLIE image continuation owner" and drive the new image to completion.
        while !vm.load_image(&mut host, "eff", "new.png").unwrap() {
            std::thread::yield_now();
        }
        let eff = &vm.objects["eff"];
        assert!(!eff.preparing);
        assert_eq!(eff.asset.as_deref(), Some("new.png"));
        assert_eq!(eff.images.len(), 1);
    }

    #[test]
    fn load_image_restarts_same_path_when_jobs_were_cleared() {
        let mut vm = test_vm();
        vm.objects.insert(
            "eff".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "eff".into(),
                layer: 10,
                preparing: true,
                asset: Some("rule.png".into()),
                ..Default::default()
            },
        );
        assert!(vm.load.is_none());
        assert!(vm.image_job.is_none());

        let mut host = VisualTestHost::new(MemStorage::with_files(BTreeMap::from([(
            "rule.png".into(),
            b"PNGDATA".to_vec(),
        )])));

        // First call must restart loading rather than finishing with 0 images.
        let first = vm.load_image(&mut host, "eff", "rule.png").unwrap();
        assert!(!first);
        while !vm.load_image(&mut host, "eff", "rule.png").unwrap() {
            std::thread::yield_now();
        }
        let eff = &vm.objects["eff"];
        assert!(!eff.preparing);
        assert_eq!(eff.images.len(), 1);
    }

    #[test]
    fn embedded_video_bytes_survive_image_member_install() {
        let mut vm = test_vm();
        let bundle = resources::Bundle {
            id: usize::MAX,
            animation: Arc::new(super::super::animation::Animation {
                size: [1, 1],
                depth: 0,
                motions: Vec::new(),
                capture_both: false,
                external: [0.; 32],
                external_scale: [0.; 32],
                external_aliases: Vec::new(),
                memo: String::new(),
            }),
            images: vec![resources::Member {
                name: "movie".into(),
                bytes: Arc::from(b"IMOAVI\0\0payload".as_slice()),
                metadata: serde_json::json!({"kind": 7}),
                slot: 0,
                nested: None,
                model: None,
                scene_model: None,
            }],
            sounds: Vec::new(),
        };
        vm.bundle_cache
            .insert("title_video.b".into(), Arc::new(bundle));
        vm.objects.insert(
            "eff".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "eff".into(),
                layer: 10,
                ..Default::default()
            },
        );
        let mut host = VisualTestHost::new(MemStorage::with_files(BTreeMap::new()));
        // The cached bundle installs its video member as a null image slot;
        // the encoded stream must stay on the bundle for the media path.
        assert!(vm.load_image(&mut host, "eff", "title_video.b").unwrap());
        let member = vm.objects["eff"].bundle.as_ref().unwrap().slot(0).unwrap();
        assert!(member.is_video());
        assert!(member.bytes.starts_with(b"IMOAVI"));
    }

    #[test]
    fn system_cache_flush_retains_live_image_and_reloads_from_storage() {
        let mut vm = test_vm();
        let script = Arc::new(crate::program::Program::parse("startup.s", b"@@top\n\t\\wait,1\n").unwrap());
        let mut machine = Machine::new(BTreeMap::from([("startup.s".into(), script)]), "startup.s").unwrap();
        let storage = MemStorage::with_files(BTreeMap::from([("btn.png".into(), b"PNG".to_vec())]));
        let mut host = VisualTestHost::new(storage.clone());
        for id in ["a", "b"] {
            vm.objects.insert(id.into(), Object {
                thread: ThreadKind::Game,
                kind: "img".into(),
                layer: 10,
                ..Default::default()
            });
            while !vm.load_image(&mut host, id, "btn.png").unwrap() {
                std::thread::yield_now();
            }
            assert!(!vm.image_cache.is_empty());
            assert!(vm.sys_native_method(&mut host, &mut machine, "sys", "cr", &[]).unwrap());
            assert!(vm.image_cache.is_empty() && vm.image_cache_order.is_empty());
            assert_eq!((vm.image_cache_bytes, vm.blob_cache_bytes, vm.bundle_cache_bytes), (0, 0, 0));
            assert!(host.released.lock().unwrap().is_empty());
        }
        assert_eq!(storage.reads.load(std::sync::atomic::Ordering::Relaxed), 2);
        let a = vm.objects.remove("a").unwrap();
        let b = vm.objects.remove("b").unwrap();
        let paths = [a.images[0].as_ref().unwrap().path.relative(), b.images[0].as_ref().unwrap().path.relative()];
        assert_ne!(paths[0], paths[1]);
        vm.free_visual(&mut host, &a).unwrap();
        vm.free_visual(&mut host, &b).unwrap();
        assert_eq!(host.released.lock().unwrap().as_slice(), paths);
    }

    #[test]
    fn shared_image_cache_and_refcounts_release_only_on_last_owner() {
        let mut vm = test_vm();
        for name in ["a", "b"] {
            vm.objects.insert(
                name.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "img".into(),
                    layer: 10,
                    ..Default::default()
                },
            );
        }
        let storage = MemStorage::with_files(BTreeMap::from([("btn.png".into(), b"PNG".to_vec())]));
        let mut host = VisualTestHost::new(storage.clone());

        while !vm.load_image(&mut host, "a", "btn.png").unwrap() {
            std::thread::yield_now();
        }
        while !vm.load_image(&mut host, "b", "btn.png").unwrap() {
            std::thread::yield_now();
        }
        let path_a = vm.objects["a"].images[0].as_ref().unwrap().path.relative().to_owned();
        let path_b = vm.objects["b"].images[0].as_ref().unwrap().path.relative().to_owned();
        assert_eq!(path_a, path_b);
        assert_eq!(
            host.published_count.load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        assert_eq!(storage.reads.load(std::sync::atomic::Ordering::Relaxed), 1);

        let obj_a = vm.objects.remove("a").unwrap();
        vm.free_visual(&mut host, &obj_a).unwrap();
        assert!(host.released.lock().unwrap().is_empty());

        let obj_b = vm.objects.remove("b").unwrap();
        vm.free_visual(&mut host, &obj_b).unwrap();
        assert!(host.released.lock().unwrap().is_empty());

        vm.invalidate_cached_image(&mut host, "btn.png", usize::MAX)
            .unwrap();
        assert_eq!(*host.released.lock().unwrap(), vec![path_a]);
    }

    #[test]
    fn replace_image_reuses_blob_and_image_caches() {
        let mut vm = test_vm();
        for name in ["a", "b", "c"] {
            vm.objects.insert(
                name.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "img".into(),
                    layer: 10,
                    ..Default::default()
                },
            );
        }
        let storage = MemStorage::with_files(BTreeMap::from([("icon.png".into(), b"ICON".to_vec())]));
        let mut host = VisualTestHost::new(storage.clone());

        while !vm.replace_image(&mut host, "a", 0, "icon.png").unwrap() {
            std::thread::yield_now();
        }
        assert_eq!(storage.reads.load(std::sync::atomic::Ordering::Relaxed), 1);

        // Warm image_cache hit completes synchronously with zero extra storage reads or publishes.
        assert!(vm.replace_image(&mut host, "b", 0, "icon.png").unwrap());
        assert_eq!(storage.reads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            host.published_count.load(std::sync::atomic::Ordering::Relaxed),
            1
        );

        // Evict decoded image cache while retaining blob_cache -> still 0 storage reads.
        vm.invalidate_cached_image(&mut host, "icon.png", usize::MAX)
            .unwrap();
        while !vm.replace_image(&mut host, "c", 0, "icon.png").unwrap() {
            std::thread::yield_now();
        }
        assert_eq!(storage.reads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            host.published_count.load(std::sync::atomic::Ordering::Relaxed),
            2
        );
    }

    #[test]
    fn slot_overrides_install_cached_immediately_and_batch_cold_slots() {
        let mut vm = test_vm();
        let mut files = BTreeMap::new();
        for i in 0..8 {
            files.insert(format!("s{i}.png"), format!("DATA{i}").into_bytes());
        }
        let storage = MemStorage::with_files(files);
        let mut host = VisualTestHost::new(storage);

        // Warm slot 0 and 1 before opening the button object.
        for name in ["warm0", "warm1"] {
            vm.objects.insert(
                name.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "img".into(),
                    layer: 9,
                    ..Default::default()
                },
            );
        }
        while !vm.replace_image(&mut host, "warm0", 0, "s0.png").unwrap() {
            std::thread::yield_now();
        }
        while !vm.replace_image(&mut host, "warm1", 0, "s1.png").unwrap() {
            std::thread::yield_now();
        }

        let mut btn = Object {
            thread: ThreadKind::Game,
            kind: "btn".into(),
            layer: 20,
            bundle: Some(resources::Bundle {
                id: usize::MAX,
                animation: Arc::new(super::super::animation::Animation {
                    size: [32, 32],
                    depth: 0,
                    motions: Vec::new(),
                    capture_both: false,
                    external: [0.; 32],
                    external_scale: [0.; 32],
                    external_aliases: Vec::new(),
                    memo: String::new(),
                }),
                images: Vec::new(),
                sounds: Vec::new(),
            }),
            ..Default::default()
        };
        for i in 0..8 {
            btn.properties
                .insert(format!("load/slot/{i}"), vec![Value::Text(format!("s{i}.png"))]);
        }
        vm.objects.insert("btn".into(), btn);
        vm.slot_overrides_dirty = true;

        vm.update_slot_overrides_for(&mut host, Some("btn")).unwrap();
        // Warm slots 0 and 1 installed immediately in one call; remaining 6 start concurrently.
        assert!(!vm.objects["btn"].properties.contains_key("load/slot/0"));
        assert!(!vm.objects["btn"].properties.contains_key("load/slot/1"));
        assert_eq!(vm.slot_override_batch.len(), 6);

        while vm.objects["btn"]
            .properties
            .keys()
            .any(|k| k.starts_with("load/slot/"))
        {
            vm.update_slot_overrides_for(&mut host, Some("btn")).unwrap();
            std::thread::yield_now();
        }
        assert!(vm.slot_override_batch.is_empty());
        assert_eq!(vm.objects["btn"].images.iter().flatten().count(), 8);
    }

    #[test]
    fn parse_save_image_slot_accepts_comma_and_colon_separators() {
        assert_eq!(
            super::parse_save_image_slot("$$$SaveImage,SaveData0.svd.bmp").unwrap(),
            Some("savedata0.svd".into())
        );
        assert_eq!(
            super::parse_save_image_slot("$$$SaveImage:SaveData0.svd.bmp").unwrap(),
            Some("savedata0.svd".into())
        );
        assert_eq!(super::parse_save_image_slot("regular.png").unwrap(), None);
    }

    #[test]
    fn replace_image_supports_nested_abmp_slots_caching_and_retirement() {
        let empty_anim = || {
            Arc::new(super::super::animation::Animation {
                size: [64, 32],
                depth: 0,
                motions: Vec::new(),
                capture_both: false,
                external: [0.; 32],
                external_scale: [0.; 32],
                external_aliases: Vec::new(),
                memo: String::new(),
            })
        };
        let img_member = |name: &str, slot: usize, payload: &[u8]| resources::Member {
            name: name.into(),
            bytes: Arc::from(payload),
            metadata: serde_json::json!({"section": "image", "kind": 3}),
            slot,
            nested: None,
            model: None,
            scene_model: None,
        };
        let make_child = |size: [u32; 2], members: Vec<resources::Member>| resources::Bundle {
            id: usize::MAX,
            animation: Arc::new(super::super::animation::Animation {
                size,
                depth: 0,
                motions: Vec::new(),
                capture_both: false,
                external: [0.; 32],
                external_scale: [0.; 32],
                external_aliases: Vec::new(),
                memo: String::new(),
            }),
            images: members,
            sounds: Vec::new(),
        };
        let make_parent = || {
            let mut old_child = make_child([20, 20], vec![img_member("old.png", 2, b"OLD")]);
            old_child.id = 1;
            resources::Bundle {
                id: usize::MAX,
                animation: empty_anim(),
                images: vec![
                    img_member("base.png", 0, b"BASE"),
                    resources::Member {
                        name: "nested_slot".into(),
                        bytes: Arc::from([]),
                        metadata: serde_json::json!({"section": "image", "kind": 6}),
                        slot: 1,
                        nested: Some(Box::new(old_child)),
                        model: None,
                        scene_model: None,
                    },
                ],
                sounds: Vec::new(),
            }
        };

        let mut vm = test_vm();
        vm.bundle_cache
            .insert("parent.b".into(), Arc::new(make_parent()));
        vm.bundle_cache.insert(
            "child_one.b".into(),
            Arc::new(make_child([30, 12], vec![img_member("c1.png", 0, b"C1")])),
        );
        vm.bundle_cache.insert(
            "child_two.b".into(),
            Arc::new(make_child(
                [40, 16],
                vec![
                    img_member("c2a.png", 0, b"C2A"),
                    img_member("c2b.png", 1, b"C2B"),
                ],
            )),
        );
        for name in ["btn_a", "btn_b"] {
            vm.objects.insert(
                name.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "sbtn".into(),
                    layer: 10,
                    ..Default::default()
                },
            );
        }
        let storage = MemStorage::with_files(BTreeMap::from([("flat.png".into(), b"FLAT".to_vec())]));
        let mut host = VisualTestHost::new(storage);

        while !vm.load_image(&mut host, "btn_a", "parent.b").unwrap() {}
        while !vm.load_image(&mut host, "btn_b", "parent.b").unwrap() {}

        // Seed stale nested clock and event state on btn_a's old nested child (id = 1).
        let old_nested_path = vm.objects["btn_a"].images[2]
            .as_ref()
            .unwrap()
            .path
            .relative()
            .to_owned();
        let old_refs_before = vm.published_image_refs[&old_nested_path];
        vm.objects
            .get_mut("btn_a")
            .unwrap()
            .animation_clocks
            .insert(1, Default::default());
        vm.objects
            .get_mut("btn_a")
            .unwrap()
            .events
            .insert((1, 0, 0), (0, 0));

        // Replace nested slot 1 on btn_a with child_one.b: recycles slot 2, clears old clock/event,
        // decrements old published image refcount, records save/replace/1, and sets child.id = 1.
        let mut polls = 0usize;
        while !vm.replace_image(&mut host, "btn_a", 1, "child_one.b").unwrap() {
            polls += 1;
            assert!(vm.continuation_pending());
            assert!(polls < 8);
        }
        assert!(!vm.continuation_pending());
        assert_eq!(vm.published_image_refs[&old_nested_path], old_refs_before - 1);
        let btn_a = &vm.objects["btn_a"];
        assert!(!btn_a.animation_clocks.contains_key(&1));
        assert!(!btn_a.events.contains_key(&(1, 0, 0)));
        assert_eq!(
            btn_a.properties.get("save/replace/1"),
            Some(&vec![Value::Text("child_one.b".into())])
        );
        let replaced_member = &btn_a.bundle.as_ref().unwrap().images[1];
        assert_eq!(replaced_member.metadata["kind"], serde_json::json!(6));
        let child = replaced_member.nested.as_deref().unwrap();
        assert_eq!(child.id, 1);
        assert_eq!(child.animation.size, [30, 12]);
        assert_eq!(child.images[0].slot, 2);
        let child_one_path = btn_a.images[2].as_ref().unwrap().path.relative().to_owned();

        // Warm bundle_cache + image_cache hit installs synchronously on btn_b and shares the upload.
        assert!(vm.replace_image(&mut host, "btn_b", 1, "child_one.b").unwrap());
        assert_eq!(
            vm.objects["btn_b"].images[2].as_ref().unwrap().path.relative(),
            child_one_path
        );

        // Starting a multi-member nested replacement and cancelling mid-decode leaves btn_a intact.
        assert!(!vm.replace_image(&mut host, "btn_a", 1, "child_two.b").unwrap());
        assert!(vm.pending_nested_replace.is_some());
        vm.cancel_pending_nested_replace(&mut host).unwrap();
        assert!(vm.pending_nested_replace.is_none());
        assert_eq!(
            vm.objects["btn_a"].bundle.as_ref().unwrap().images[1]
                .nested
                .as_deref()
                .unwrap()
                .animation
                .size,
            [30, 12]
        );

        // Complete replacement with child_two.b (2 members -> slots 2 and 3, preserving base slot 0).
        while !vm.replace_image(&mut host, "btn_a", 1, "child_two.b").unwrap() {}
        let child_two = vm.objects["btn_a"].bundle.as_ref().unwrap().images[1]
            .nested
            .as_deref()
            .unwrap();
        assert_eq!(child_two.images.len(), 2);
        let s_a = child_two.images[0].slot;
        let s_b = child_two.images[1].slot;
        assert_ne!(s_a, s_b);
        assert_ne!(s_a, 0);
        assert_ne!(s_b, 0);
        assert!(vm.objects["btn_a"].images[0].is_some());
        assert!(vm.objects["btn_a"].images[s_a].is_some());
        assert!(vm.objects["btn_a"].images[s_b].is_some());

        // Overwriting a nested slot with a plain image retires nested members and clears `nested`.
        while !vm.replace_image(&mut host, "btn_a", 1, "flat.png").unwrap() {
            std::thread::yield_now();
        }
        let btn_a = &vm.objects["btn_a"];
        assert!(btn_a.bundle.as_ref().unwrap().images[1].nested.is_none());
        assert_eq!(
            btn_a.bundle.as_ref().unwrap().images[1].metadata["kind"],
            serde_json::json!(3)
        );
        assert!(btn_a.images[1].is_some());
        assert!(btn_a.images[s_a].is_none());
        assert!(btn_a.images[s_b].is_none());

        // Installing a nested bundle past `bundle.images.len()` grows placeholder entries cleanly.
        assert!(vm.replace_image(&mut host, "btn_a", 3, "child_one.b").unwrap());
        assert_eq!(vm.objects["btn_a"].bundle.as_ref().unwrap().images.len(), 4);
        assert!(vm.objects["btn_a"].bundle.as_ref().unwrap().images[3].nested.is_some());

        // Clearing a nested slot with `""` removes nested bundle and marks the slot empty.
        assert!(vm.replace_image(&mut host, "btn_a", 3, "").unwrap());
        assert!(vm.objects["btn_a"].bundle.as_ref().unwrap().images[3].nested.is_none());
        assert!(!vm.objects["btn_a"].properties.contains_key("save/replace/3"));
    }

    #[test]
    fn game_thread_image_priority_and_slot_replacement() {
        assert!(is_game_thread_image_path("$$$GameThreadImageZ,999.bmp"));
        assert!(is_game_thread_image_path("$$$gamethreadimage,0.bmp"));
        assert!(!is_game_thread_image_path("$$$SaveImage,0.bmp"));
        assert_eq!(parse_game_thread_image_priority("$$$GameThreadImage,0.bmp").unwrap(), 0x20000);
        assert_eq!(parse_game_thread_image_priority("$$$GameThreadImage:1.bmp").unwrap(), 0x20000);
        assert_eq!(parse_game_thread_image_priority("$$$GameThreadImageZ,999.bmp").unwrap(), 999);
        assert_eq!(parse_game_thread_image_priority("$$$GameThreadImageZ:.bmp").unwrap(), 0xffff);
        assert!(parse_game_thread_image_priority("$$$GameThreadImageZ,999.png").is_err());
        assert!(parse_game_thread_image_priority("$$$GameThreadImageOther,0.bmp").is_err());

        struct CaptureTestHost {
            submitted: Vec<serde_json::Value>,
            begun_canvases: Vec<u32>,
            next_pub: u32,
        }
        impl FileSystem for CaptureTestHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for CaptureTestHost {
            fn now_ms(&self) -> u64 {
                200
            }
            fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                self.submitted.push(serde_json::from_slice(payload).unwrap());
                Ok(())
            }
            fn submit_audio(&mut self, _: ClientId, _: AudioRequest) -> CoreResult<()> {
                Ok(())
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                Ok(MemStorage::with_files(BTreeMap::new()))
            }
            fn append_log(&mut self, client: ClientId, _: &str) -> CoreResult<LogReceipt> {
                Ok(LogReceipt { client, sequence: 1 })
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let EngineQuery::Layer(id) = query else {
                    return Ok(b"null".to_vec());
                };
                Ok(serde_json::to_vec(&serde_json::json!({
                    "id": id,
                    "opacity": 255,
                    "paint": {"kind": "group"}
                }))
                .unwrap())
            }
            fn begin_canvas_image(&mut self, client: ClientId, canvas: u32) -> CoreResult<ImageJob> {
                self.begun_canvases.push(canvas);
                Ok(Box::new(ReadyJob { client, polls: 0 }))
            }
            fn publish_image_resource(
                &mut self,
                _: ClientId,
                _: u32,
                image: Arc<dyn crysirror_core::image_processing::ImageResource>,
            ) -> CoreResult<UploadedImage> {
                self.next_pub += 1;
                Ok(UploadedImage {
                    path: VfsPath::new(Mount::Asset, &format!("published/cap-{}.rgba", self.next_pub))?,
                    size: image.size(),
                    opaque: image.opaque(),
                })
            }
            fn release_image_resource(&mut self, _: ClientId, _: &str) -> CoreResult<()> {
                Ok(())
            }
        }

        let mut vm = test_vm();
        let sibling = UploadedImage {
            path: VfsPath::new(Mount::Asset, "published/keep.rgba").unwrap(),
            size: [4, 4],
            opaque: true,
        };
        vm.objects.insert(
            "below".into(),
            Object {
                kind: "img".into(),
                thread: ThreadKind::Game,
                created: true,
                visible: true,
                layer: 20,
                position: [0, 0, 500],
                ..Default::default()
            },
        );
        vm.objects.insert(
            "above".into(),
            Object {
                kind: "img".into(),
                thread: ThreadKind::Game,
                created: true,
                visible: true,
                layer: 21,
                position: [0, 0, 1200],
                ..Default::default()
            },
        );
        vm.objects.insert(
            "target".into(),
            Object {
                kind: "img".into(),
                thread: ThreadKind::Game,
                layer: 42,
                asset: Some("group.b".into()),
                images: vec![Some(sibling)],
                ..Default::default()
            },
        );
        let mut host = CaptureTestHost {
            submitted: Vec::new(),
            begun_canvases: Vec::new(),
            next_pub: 0,
        };
        let virtual_path = "$$$GameThreadImageZ,999.bmp";
        assert!(!vm.replace_image(&mut host, "target", 1, virtual_path).unwrap());
        assert!(vm.thread_image.is_some());
        assert!(vm.replace_image(&mut host, "target", 1, virtual_path).unwrap());
        assert!(vm.thread_image.is_none());
        let expected_canvas = 0x12000000u32 + 42;
        assert_eq!(host.begun_canvases, vec![expected_canvas]);

        // Layer above 999 was hidden for capture while layer below 999 stayed visible.
        let hidden_ids: Vec<u64> = host
            .submitted
            .iter()
            .filter_map(|v| v["layers"].as_array())
            .flatten()
            .filter(|op| op["op"] == "set_visible" && op["visible"] == false)
            .filter_map(|op| op["id"].as_u64())
            .collect();
        assert_eq!(hidden_ids, vec![21]);
        let destroyed = host.submitted.iter().any(|v| {
            v["canvases"].as_array().is_some_and(|ops| {
                ops.iter()
                    .any(|op| op["op"] == "destroy" && op["id"] == expected_canvas)
            })
        });
        assert!(destroyed);

        let target = &vm.objects["target"];
        assert_eq!(target.asset.as_deref(), Some("group.b"));
        assert_eq!(target.images[0].as_ref().unwrap().path.relative(), "published/keep.rgba");
        assert_eq!(target.images[1].as_ref().unwrap().path.relative(), "published/cap-1.rgba");
        assert_eq!(
            target.properties.get("save/replace/1"),
            Some(&vec![Value::Text(virtual_path.into())])
        );
        assert!(!vm.image_cache.keys().any(|(path, _)| path.starts_with("$$$")));
    }
}
