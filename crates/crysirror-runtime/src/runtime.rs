// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
use crate::{
    assets::{Assets, ImageFacts, ImagePreparation, shares_image_preparation},
    model::{Action, ClientSpec, Project},
    script::ScriptVm,
    storage::RuntimeStorage,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::VfsPath,
    save::{SaveEnvelope, SaveIdentity, SaveLimits},
    service::{FileSystem, HostServices, InputFrame},
    state::{ClientId, Command, Limits, SceneState},
    vm::{VmAdapter, VmYield},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};
#[path = "native_restore.rs"]
mod native_restore;

fn core<T>(r: crysirror_core::Result<T>) -> Result<T> {
    r.map_err(|e| anyhow::anyhow!("{e}"))
}

/// A factory must construct a dormant VM: no filesystem/audio/window side effects.
/// This permits transactional restore by staging all replacement VMs first.
pub trait VmFactory: Send + Sync {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>>;
}
#[cfg(not(target_arch = "wasm32"))]
struct SiglusFactory;
#[cfg(not(target_arch = "wasm32"))]
impl VmFactory for SiglusFactory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Siglus executes native bytecode; data VM program must be empty"
        );
        let config = serde_json::from_value(spec.config.clone()).context("native Siglus config")?;
        Ok(Box::new(crysirror_siglus_vm::adapter::SiglusVm::new(
            client, config,
        )?))
    }
}
struct ScriptFactory;
impl VmFactory for ScriptFactory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.config.is_null(),
            "built-in data script does not accept native config"
        );
        Ok(Box::new(ScriptVm::new(client, spec.program.clone())?))
    }
}
#[derive(Clone)]
pub struct AdapterRegistry {
    factories: BTreeMap<String, Arc<dyn VmFactory>>,
}
impl Default for AdapterRegistry {
    fn default() -> Self {
        let mut r = Self {
            factories: BTreeMap::new(),
        };
        r.factories
            .insert("crysirror-script-v1".into(), Arc::new(ScriptFactory));
        r
    }
}
impl AdapterRegistry {
    /// Explicit retained capability-fixture profile. Native player hosts
    /// register their integrated Siglus factory instead of selecting this.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_reference_siglus() -> Self {
        let mut registry=Self::default();
        registry.factories.insert("siglus".into(),Arc::new(SiglusFactory));
        registry
    }
    pub fn register(&mut self, name: &str, factory: Arc<dyn VmFactory>) -> Result<()> {
        ensure!(
            crate::model::identity(name) && !self.factories.contains_key(name),
            "invalid/duplicate adapter factory"
        );
        self.factories.insert(name.into(), factory);
        Ok(())
    }
    fn create(&self, id: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        let f=self.factories.get(&spec.adapter).with_context(||format!("native adapter '{}' is not linked; RFVP/Siglus are not emulated by the demo script",spec.adapter))?;
        let vm = f.create(id, spec)?;
        ensure!(
            vm.engine_id() == spec.adapter,
            "factory returned the wrong engine"
        );
        Ok(vm)
    }
    pub fn names(&self) -> Vec<&str> {
        self.factories.keys().map(String::as_str).collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceEvent {
    pub frame: u64,
    pub time_ms: u64,
    pub client: u32,
    pub commands: Vec<String>,
}
pub struct SharedHost {
    host_information: crysirror_core::service::HostInformation,
    pub desktop_provider:Option<Arc<dyn crysirror_core::service::DesktopProvider>>,
    /// Canonical client-scoped log state, shared by App and native adapters.
    pub logs: crysirror_core::service::LogBook,
    pub text_input: crate::text_input::TextInputBroker,
    native_restore_requests: native_restore::Requests,
    host_tasks: crysirror_tasks::TaskPool,
    //Owner-only capabilities: never serialized from VM/project/save data.
    loopback_ports: BTreeMap<ClientId, BTreeSet<u16>>,
    http_origins: BTreeMap<ClientId, BTreeSet<String>>,
    audio_capture: BTreeMap<ClientId, Arc<dyn crysirror_core::service::AudioCaptureSource>>,
    pub(crate) published_images: crate::published_images::PublishedImages,
    audio_loop_catalog: crysirror_audio::loop_catalog::AudioLoopCatalog,
    keyboard_locks: BTreeMap<ClientId, crysirror_core::service::KeyboardLockSnapshot>,
    /// Presenter capability, independent of VM/project data and snapshots.
    pub mesh_frame_history: Option<Arc<dyn crysirror_core::service::MeshFrameHistoryProvider>>,
    /// Presenter program device (GPU Canvas programs); absent providers keep
    /// each adapter's CPU reference device.
    pub program_device: Option<Arc<dyn crysirror_core::service::ProgramDeviceProvider>>,
    pub scene: SceneState,
    pub engine: crysirror_scene::EngineSystems,
    pub fs: RuntimeStorage,
    /// Clients whose asset provider mounts still need the renderer's storage
    /// re-synchronized; drained by the owning `Runtime` before it steps any
    /// VM (the host seam cannot reach the Runtime-owned asset stores).
    pending_asset_mounts: BTreeSet<ClientId>,
    mounted_media: BTreeMap<ClientId, crysirror_core::service::MountedMediaCatalog>,
    clock_ms: u64,
    clients: BTreeSet<ClientId>,
    pub trace: VecDeque<TraceEvent>,
    generated: Vec<(ClientId, String, Vec<u8>)>,
    /// `release_model` requests waiting until no world entity uses the asset.
    released_models: Vec<(ClientId, String)>,
    /// Ordered surface writes (`Some`) and releases (`None`) of this tick.
    surfaces: Vec<(ClientId, u32, Option<(u32, u32, Vec<u8>)>)>,
    pcm: BTreeMap<ClientId, Vec<[f32; 2]>>,
    pub channel_audio: crysirror_audio::channels::ChannelAudio,
    pub(crate) audio_replacement_owner: Arc<()>,
    pub media: crate::media::MediaManager,
    pub fonts: crate::font_resources::FontResources,
    pub text: crysirror_text::TextSystem,
    /// Host-mounted translation override; absent until the host installs one.
    /// Never serialized from VM/project/save data.
    translation: Option<crate::translation::Override>,
    decoders: crysirror_image::DecoderRegistry,
    image_dimensions: BTreeMap<(ClientId, String), ([u32; 2], bool)>,
    image_tasks: crysirror_tasks::TaskPool,
    image_memory: Arc<std::sync::atomic::AtomicUsize>,
    image_preparation: ImagePreparation,
    pub(crate) pattern_owner: Arc<()>,
    pub(crate) scene_checkpoint_epochs: BTreeMap<ClientId, Arc<()>>,
    pub(crate) canvas_images: crate::canvas_images::Broker,
    pub(crate) capture_canvas: [u32; 2],
    pending_canvas_size: Option<[u32; 2]>,
    native_game_window: bool,
    vfx_image_dependencies: BTreeSet<(ClientId, String)>,
    /// Display reported by the presenting host (desktop monitor, or a
    /// headless render's virtual display).
    pub display: Option<crysirror_core::service::DisplayInfo>,
    pub window_focused: Option<bool>,
    pub window_minimized: Option<bool>,
    pub window_maximized: Option<bool>,
    pub window_fullscreen: Option<bool>,
    pub window_geometry: Option<crysirror_core::service::WindowGeometry>,
    pub presentation_fps: Option<u32>,
    /// Active elapsed time published by the platform for the current simulation frame.
    /// Fixed-step and headless hosts leave this unset.
    pub presentation_clock_ms: Option<u64>,
    task_driven_presentation: bool,
    /// Backend metadata, independent of saved simulation/input state. The
    /// position is absent until the backend actually reports one.
    pub pointer_observation: crysirror_core::service::PointerObservation,
    /// Live backend pointer events, never restored from simulation snapshots.
    pub pointer_activity: Option<u64>,
    input_observation: Option<crysirror_core::service::InputObservation>,
    input_revision: u64,
    rumble: BTreeMap<(ClientId, u32), [u16; 2]>,
    pending_input_sources:Option<crysirror_core::service::InputSourcesFrame>,
    input_sources:Option<crysirror_core::service::InputSourcesObservation>,
    /// Optional backend owned by the host, never by a VM or save snapshot.
    pub platform_integration_provider:
        Option<Arc<dyn crysirror_core::service::PlatformIntegrationProvider>>,
    /// Derived worker receipts, never VM/snapshot declarations or device state.
    pub(crate) vfx_sequences: BTreeMap<(u32, u32), serde_json::Value>,
}
impl SharedHost {
    /// Physical output for this frame. Clients can release their own request
    /// without cancelling another client's stronger motor.
    pub fn controller_rumble(&self) -> BTreeMap<u32, [u16; 2]> {
        let mut mixed = BTreeMap::new();
        for (&(_, id), &[strong, weak]) in &self.rumble {
            let levels = mixed.entry(id).or_insert([0u16; 2]);
            levels[0] = levels[0].max(strong);
            levels[1] = levels[1].max(weak);
        }
        mixed
    }

    fn start_reader_media(
        &mut self,
        client: ClientId,
        id: u32,
        source: Arc<dyn crysirror_core::service::AssetReader>,
        options: crysirror_core::service::MediaSourceOptions,
        pcm16_gain: Option<crysirror_core::service::AudioPcm16Gain>,
        pacing: Option<crysirror_core::service::IndexedMoviePacing>,
    ) -> crysirror_core::Result<VfsPath> {
        use crysirror_core::path::Mount;
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if id >= 1024 {
            return Err(Error::Limit("media identity"));
        }
        self.media
            .play_reader_paced(
                client,
                id,
                source,
                crate::media::MediaOptions {
                    audio: options.audio,
                    gain: options.gain,
                    looping: options.looping,
                    audio_channel: 0x7000_0000 + id,
                    ..Default::default()
                },
                pcm16_gain, pacing,
            )
            .map_err(|error| Error::Io(error.to_string()))?;
        for audio in self.media.take_audio() {
            self.channel_audio
                .submit(audio.client.0, audio.request)
                .map_err(|error| Error::Io(error.to_string()))?;
        }
        let slot = 0x7100_0000 + id;
        self.surfaces.push((client, slot, Some((1, 1, vec![0, 0, 0, 255]))));
        VfsPath::new(Mount::Asset, &format!("__surface/{slot}"))
    }

    /// Owner-only media publication. Aliases grant no authority beyond the
    /// client's existing asset capability and are never restored from VM saves.
    pub fn publish_mounted_media(&mut self, client: ClientId, volumes: Vec<crysirror_core::service::MountedMedia>) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        let catalog=crysirror_core::service::MountedMediaCatalog::new(client, volumes)?;
        self.mounted_media.insert(client,catalog);
        Ok(())
    }

    /// Supply a backend source snapshot for exactly the next owner admission.
    /// Replacing it before a tick replaces unpublished hardware observations.
    pub fn publish_input_sources(&mut self,mut sources:crysirror_core::service::InputSourcesFrame)->Result<()> {
        sources.validate()?;sources.controllers.sort_by_key(|pad|pad.id);self.pending_input_sources=Some(sources);Ok(())
    }
    /// Grant one client an inbound loopback port before boot. Zero permits
    /// only ephemeral assignment. Independent of outgoing HTTP permissions.
    pub fn grant_loopback_http_port(&mut self, client:ClientId, port:u16)->crysirror_core::Result<()> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        if cfg!(any(target_arch="wasm32",target_os="horizon",target_os="vita")) {
            return Err(Error::Unsupported("loopback HTTP server"));
        }
        self.loopback_ports.entry(client).or_default().insert(port);
        Ok(())
    }
    /// Grant an existing client one exact HTTP(S) origin. Only the presenting
    /// host owner can call this; HostServices deliberately has no grant method.
    pub fn grant_http_origin(&mut self,client:ClientId,origin:&str)->crysirror_core::Result<()> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        #[cfg(not(target_arch="wasm32"))]
        {
            let origin=crysirror_network::http::canonical_origin(origin)?;
            self.http_origins.entry(client).or_default().insert(origin);
            Ok(())
        }
        #[cfg(target_arch="wasm32")]
        {let _=origin;Err(Error::Unsupported("authorized HTTP transport"))}
    }
    /// Grant a client an audio input. Only the presenting host owner can
    /// call this; HostServices has no grant method.
    pub fn grant_audio_capture(&mut self, client: ClientId, source: Arc<dyn crysirror_core::service::AudioCaptureSource>) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        self.audio_capture.insert(client, source);
        Ok(())
    }
    /// Revoke admission of future HTTP jobs. Already admitted exclusive jobs
    /// retain their original deadline/cancellation ownership until dropped.
    pub fn revoke_http_origin(&mut self,client:ClientId,origin:&str)->crysirror_core::Result<()> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        #[cfg(not(target_arch="wasm32"))]
        {
            let origin=crysirror_network::http::canonical_origin(origin)?;
            if let Some(origins)=self.http_origins.get_mut(&client) {origins.remove(&origin);}
            Ok(())
        }
        #[cfg(target_arch="wasm32")]
        {let _=origin;Err(Error::Unsupported("authorized HTTP transport"))}
    }
    fn retained_images(&self) -> (bool, BTreeSet<(ClientId, String)>) {
        let mut paths = self.vfx_image_dependencies.clone();
        let complete = self.engine.visit_image_dependencies(&mut |client, path| {
            if path.starts_with("__image_resource/") || path.starts_with("__crysirror/") {
                paths.insert((client, path.to_owned()));
            }
        });
        for (id, node) in self.scene.visuals() {
            if let crysirror_core::state::Visual::Sprite(sprite) = &node.visual {
                let path = sprite.asset.relative();
                if path.starts_with("__image_resource/") || path.starts_with("__crysirror/") {
                    paths.insert((id.client, path.to_owned()));
                }
            }
        }
        (complete, paths)
    }
    fn collect_retired_images(&self) -> crysirror_core::Result<()> {
        if self.published_images.has_retired() {
            let (complete, paths) = self.retained_images();
            if complete {
                self.published_images.collect_retired(&paths)?;
            }
        }
        Ok(())
    }
    /// Publish one actual pointer move/entry (or explicit virtual-backend
    /// initialization). This does not invent a coordinate or admit VM input.
    pub fn note_pointer_activity(&mut self) -> Result<()> {
        self.pointer_activity = Some(
            self.pointer_activity
                .unwrap_or(0)
                .checked_add(1)
                .context("pointer activity counter exhausted")?,
        );
        Ok(())
    }
    /// Drain all client PCM blocks for one host frame, mixing without clipping.
    /// This is derived audio data and never part of Runtime snapshots.
    pub fn take_pcm_output(&mut self) -> Vec<[f32; 2]> {
        let blocks = std::mem::take(&mut self.pcm);
        let native = self.channel_audio.take_output();
        let count = blocks
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(native.len());
        let mut mixed = vec![[0.; 2]; count];
        for (out, frame) in mixed.iter_mut().zip(native) {
            *out = frame;
        }
        for block in blocks.values() {
            for (out, frame) in mixed.iter_mut().zip(block) {
                out[0] += frame[0];
                out[1] += frame[1];
            }
        }
        mixed
    }
}
impl FileSystem for SharedHost {
    fn read(&mut self, c: ClientId, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.fs.read(c, p)
    }
    fn write_atomic(&mut self, c: ClientId, p: &VfsPath, b: &[u8]) -> crysirror_core::Result<()> {
        self.fs.write_atomic(c, p, b)
    }
    fn remove(&mut self, c: ClientId, p: &VfsPath) -> crysirror_core::Result<()> {
        self.fs.remove(c, p)
    }
}
impl HostServices for SharedHost {
    fn mount_asset_provider(
        &mut self,
        client: ClientId,
        point: &str,
        provider: Arc<dyn crysirror_core::vfs::VfsProvider>,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(crysirror_core::Error::NotFound);
        }
        self.fs
            .mount_provider(client, point, provider)
            .map_err(|e| crysirror_core::Error::Io(format!("asset provider mount: {e:#}")))?;
        // The renderer's asset source holds its own storage handle; the
        // owning Runtime re-synchronizes it before stepping any VM.
        self.pending_asset_mounts.insert(client);
        Ok(())
    }
    fn mounted_media(&mut self, client: ClientId) -> crysirror_core::Result<crysirror_core::service::MountedMediaCatalog> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        self.mounted_media.get(&client).cloned().map(Ok)
            .unwrap_or_else(|| crysirror_core::service::MountedMediaCatalog::new(client, Vec::new()))
    }

    fn open_text_input_session(&mut self,client:ClientId,spec:crysirror_core::service::TextInputSessionSpec)->crysirror_core::Result<crysirror_core::service::TextInputSessionHandle>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.open(client,spec)}
    fn configure_text_input_session(&mut self,client:ClientId,handle:crysirror_core::service::TextInputSessionHandle,spec:crysirror_core::service::TextInputSessionSpec)->crysirror_core::Result<()>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.configure(client,handle,spec)}
    fn text_input_session_info(&self,client:ClientId,handle:crysirror_core::service::TextInputSessionHandle)->crysirror_core::Result<crysirror_core::service::TextInputSessionInfo>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.info(client,handle)}
    fn take_text_input_committed(&mut self,client:ClientId,handle:crysirror_core::service::TextInputSessionHandle)->crysirror_core::Result<Arc<String>>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.take(client,handle)}
    fn replace_text_input_committed(&mut self,client:ClientId,handle:crysirror_core::service::TextInputSessionHandle,text:String)->crysirror_core::Result<()>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.replace(client,handle,text)}
    fn release_text_input_session(&mut self,client:ClientId,handle:crysirror_core::service::TextInputSessionHandle)->crysirror_core::Result<()>{if !self.clients.contains(&client){return Err(Error::NotFound);}self.text_input.release(client,handle)}
    fn request_original_save_restore(&mut self, client: ClientId, bytes: Arc<[u8]>)
        -> crysirror_core::Result<crysirror_core::native_restore::OriginalRestoreTicket> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        self.native_restore_requests.begin(client, bytes)
    }
    fn original_save_restore_request_status(&self, client: ClientId,
        ticket: crysirror_core::native_restore::OriginalRestoreTicket)
        -> crysirror_core::Result<crysirror_core::native_restore::OriginalRestoreStatus> {
        self.native_restore_requests.status(client, ticket)
    }
    fn cancel_original_save_restore_request(&mut self, client: ClientId,
        ticket: crysirror_core::native_restore::OriginalRestoreTicket) -> crysirror_core::Result<()> {
        self.native_restore_requests.cancel(client, ticket)
    }
    fn release_original_save_restore_request(&mut self, client: ClientId,
        ticket: crysirror_core::native_restore::OriginalRestoreTicket) -> crysirror_core::Result<()> {
        self.native_restore_requests.release(client, ticket)
    }
    fn host_information(&self) -> crysirror_core::Result<crysirror_core::service::HostInformation> {
        Ok(self.host_information.clone())
    }
    fn request_canvas_size(
        &mut self,
        client: ClientId,
        size: [u32; 2],
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        // A shared output needs an owner policy before one of several clients
        // can resize every other client's coordinate space.
        if self.clients.len() != 1 {
            return Err(Error::Unsupported("multi-client logical canvas resize"));
        }
        if !size.iter().all(|v| (1..=8192).contains(v)) {
            return Err(Error::Limit("logical canvas dimensions"));
        }
        self.capture_canvas = size;
        self.pending_canvas_size = Some(size);
        Ok(())
    }
    fn request_monitor_sized_canvas(&mut self, client: ClientId) -> crysirror_core::Result<[u32; 2]> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if !self.native_game_window || self.clients.len() != 1 {
            return Err(Error::Unsupported("native single-client monitor-sized game window"));
        }
        let size = self.display.ok_or(Error::Unsupported("physical monitor dimensions"))?.screen;
        self.request_canvas_size(client, size)?;
        self.engine.ui.window_requests.set_size(client.0, size).map_err(|e| Error::Io(e.to_string()))?;
        Ok(size)
    }
    fn request_game_window_topmost(&mut self, client: ClientId, topmost: bool) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if !self.native_game_window || self.clients.len() != 1 {
            return Err(Error::Unsupported("native single-client game window stacking"));
        }
        self.engine.ui.window_requests.topmost = Some((client.0, topmost));
        Ok(())
    }
    fn begin_session_seed(
        &mut self,
        client: ClientId,
        source: crysirror_core::service::SessionSeedSource,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::service::SessionSeedQuery>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::session_seed::begin(&self.image_tasks, client, source)
    }
    fn begin_media_probe(
        &mut self,
        client: ClientId,
        asset: &VfsPath,
    ) -> crysirror_core::Result<crysirror_core::service::MediaProbeJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::media::probe::begin(
            client,
            asset.clone(),
            self.fs.storage(client)?,
            self.image_tasks.clone(),
            self.image_memory.clone(),
        )
    }
    fn begin_canvas_image(
        &mut self,
        client: ClientId,
        canvas: u32,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let request = self
            .engine
            .canvases
            .capture_request(client, canvas)
            .map_err(|e| Error::Io(e.to_string()))?;
        self.canvas_images.begin(
            client,
            request,
            self.published_images.snapshot(),
            &self.text,
            &self.image_tasks,
            self.image_memory.clone(),
        )
    }
    fn begin_canvas_region_image(
        &mut self,
        client: ClientId,
        canvas: u32,
        region: [u32; 4],
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let request = self
            .engine
            .canvases
            .capture_region_request(client, canvas, region)
            .map_err(|e| Error::Io(e.to_string()))?;
        self.canvas_images.begin(
            client,
            request,
            self.published_images.snapshot(),
            &self.text,
            &self.image_tasks,
            self.image_memory.clone(),
        )
    }
    fn begin_layer_prefix_image(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order_exclusive: [i32; 2],
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        self.begin_layer_prefix_image_over(client, size, order_exclusive, [0; 4])
    }
    fn begin_layer_prefix_image_over(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order_exclusive: [i32; 2],
        clear: [u8; 4],
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let mut layers = self
            .engine
            .layers
            .prefix_snapshot_specs(client, order_exclusive)
            .map_err(|e| Error::Io(e.to_string()))?;
        if clear != [0; 4] {
            if layers.iter().any(|l| l.order == [i32::MIN; 2]) {
                return Err(Error::Unsupported(
                    "prefix clear with occupied minimum order",
                ));
            }
            let id = (0..=layers.len() as u32)
                .map(|n| u32::MAX - n)
                .find(|id| layers.iter().all(|l| l.id != *id))
                .ok_or(Error::Limit("prefix clear layer id"))?;
            let layer=serde_json::from_value(serde_json::json!({"id":id,"rect":[0,0,size[0],size[1]],"paint":{"kind":"solid","color":clear},"order":[i32::MIN,i32::MIN]})).map_err(|e|Error::Io(e.to_string()))?;
            layers.insert(0, layer);
        }
        // A materialized snapshot has exactly one local root. The prefix may
        // hold several top-level layers (and the clear layer): group them
        // under an identity root of the capture size.
        if layers.iter().filter(|l| l.parent.is_none()).count() > 1 {
            let root = (0..=layers.len() as u32 + 1)
                .map(|n| u32::MAX - n)
                .find(|id| layers.iter().all(|l| l.id != *id))
                .ok_or(Error::Limit("prefix root layer id"))?;
            for layer in layers.iter_mut().filter(|l| l.parent.is_none()) {
                layer.parent = Some(root);
            }
            let group = serde_json::from_value(serde_json::json!({"id":root,"rect":[0,0,size[0],size[1]],"paint":{"kind":"group"}}))
                .map_err(|e| Error::Io(e.to_string()))?;
            layers.insert(0, group);
        }
        let request = crysirror_scene::canvas::MaterializeRequest {
            client: client.0,
            surface: 0,
            size,
            layers: Arc::new(layers),
        };
        self.canvas_images.begin(
            client,
            request,
            self.published_images.snapshot(),
            &self.text,
            &self.image_tasks,
            self.image_memory.clone(),
        )
    }
    fn begin_detached_layers_image(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order_exclusive: [i32; 2],
        commands: &[u8],
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let request = crate::detached_layers::request(client, size, order_exclusive, commands)?;
        self.canvas_images.begin(
            client, request, self.published_images.snapshot(), &self.text,
            &self.image_tasks, self.image_memory.clone(),
        )
    }
    fn begin_world_photo(
        &mut self,
        client: ClientId,
        photo: crysirror_core::graphics::WorldPhoto,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if photo.entities.is_empty()
            || photo.entities.len() > 4096
            || photo.size.contains(&0)
            || u64::from(photo.size[0]) * u64::from(photo.size[1]) > 1024 * 1024
        {
            return Err(Error::Limit("World photo size or subject count"));
        }
        let camera = crysirror_scene::model::Camera {
            eye: photo.eye,
            target: photo.target,
            up: photo.up,
            fov_y_degrees: photo.fov_y_degrees,
            near: photo.near,
            far: photo.far,
            orthographic: None,
        };
        crysirror_scene::model::Scene3d {
            camera: camera.clone(),
            meshes: Vec::new(),
        }
        .validate()
        .map_err(|e| Error::Io(e.to_string()))?;
        let mut scene = self
            .engine
            .world
            .pbr_scene(None)
            .map_err(|e| Error::Io(e.to_string()))?
            .ok_or(Error::NotFound)?;
        if scene.environment_client != client.0 {
            return Err(Error::Unsupported("World photo requires owned environment"));
        }
        let subjects: std::collections::BTreeSet<_> = photo
            .entities
            .into_iter()
            .map(|id| (u64::from(client.0) << 32) | u64::from(id))
            .collect();
        scene.instances.retain(|p| subjects.contains(&p.key));
        if scene.instances.len() != subjects.len() {
            return Err(Error::NotFound);
        }
        scene.camera = camera;
        scene.environment.show_sky = false;
        scene.environment.temporal_aa = false;
        scene.environment.auto_exposure = None;
        scene.environment.bloom = 0.;
        scene.environment.reflections = None;
        scene.vfx = None;
        scene.vfx_visible = None;
        scene.emitters.clear();
        scene.probes.clear();
        scene.volumes.clear();
        scene.lights.retain(|l| l.key >> 32 == u64::from(client.0));
        self.canvas_images.begin_frame(
            Some(scene),
            None,
            client,
            photo.size,
            &self.image_tasks,
            self.image_memory.clone(),
        )
    }
    fn begin_frame_capture(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let size = self.capture_canvas;
        self.canvas_images
            .begin_frame(None, None, client, size, &self.image_tasks, self.image_memory.clone())
    }
    fn begin_frame_without_layer(
        &mut self, client: ClientId, layer: u32,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        self.canvas_images.begin_frame(
            None, Some(layer), client, self.capture_canvas, &self.image_tasks, self.image_memory.clone(),
        )
    }
    fn begin_layer_target_image(
        &mut self,
        client: ClientId,
        layer: u32,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        let target = self.engine.layers.render_target(client,layer).ok_or(Error::NotFound)?.clone();
        self.canvas_images.begin_target(client,target,self.published_images.snapshot(),&self.text,
            &self.image_tasks,self.image_memory.clone())
    }
    fn begin_pattern(
        &mut self,
        client: ClientId,
        request: crysirror_core::service::PatternRequest,
    ) -> crysirror_core::Result<crysirror_core::service::PatternJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::pattern_resources::Context {
            owner: client,
            host: self.pattern_owner.clone(),
            tasks: self.image_tasks.clone(),
            memory: self.image_memory.clone(),
            storage: self.fs.storage(client)?,
            decoders: self.decoders.clone(),
        }
        .begin(request)
    }

    fn begin_civil_time(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::service::CivilTimeQuery>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::civil_time::begin(&self.host_tasks, client)
    }

    fn begin_civil_date(
        &mut self,
        client: ClientId,
        year: i32,
        month: u8,
        day: u8,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::service::CivilTimeQuery>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::civil_time::begin_date(&self.host_tasks, client, year, month, day)
    }

    fn begin_civil_timezone(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::service::CivilTimeZoneQuery>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::civil_time::begin_timezone(&self.host_tasks, client)
    }

    fn loopback_http(&self,client:ClientId)->Option<Arc<dyn crysirror_core::service::LoopbackHttpGrant>> {
        #[cfg(not(any(target_arch="wasm32",target_os="horizon",target_os="vita")))]
        { Some(Arc::new(crysirror_network::loopback::Ports(self.loopback_ports.get(&client)?.clone()))) }
        #[cfg(any(target_arch="wasm32",target_os="horizon",target_os="vita"))]
        { let _=client; None }
    }
    fn http_origin_allowed(&self,client:ClientId,origin:&str)->crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        #[cfg(not(target_arch="wasm32"))]
        {
            let origin=crysirror_network::http::canonical_origin(origin)?;
            Ok(self.http_origins.get(&client).is_some_and(|origins|origins.contains(&origin)))
        }
        #[cfg(target_arch="wasm32")]
        {let _=origin;Ok(false)}
    }
    fn audio_capture_available(&self, client: ClientId) -> bool {
        self.audio_capture.contains_key(&client)
    }
    fn open_audio_capture(&mut self, client: ClientId, rate: u32)
        -> crysirror_core::Result<Box<dyn crysirror_core::service::AudioCaptureStream>> {
        if !(8000..=192_000).contains(&rate) {return Err(Error::Invalid("capture sample rate"));}
        match self.audio_capture.get(&client) {
            Some(source) => source.open(rate),
            None => Err(Error::Unsupported("audio capture is not granted")),
        }
    }
    fn begin_http(&mut self,client:ClientId,request:crysirror_core::service::HttpRequest)
        ->crysirror_core::Result<Box<dyn crysirror_core::service::HttpRequestJob>> {
        if !self.clients.contains(&client) {return Err(Error::NotFound);}
        #[cfg(not(target_arch="wasm32"))]
        {
            let origin=crysirror_network::http::request_origin(&request.url)?;
            if !self.http_origins.get(&client).is_some_and(|origins|origins.contains(&origin)) {
                return Err(Error::Unsupported("HTTP origin is not authorized"));
            }
            crysirror_network::http::begin(&self.host_tasks,client,&origin,request)
        }
        #[cfg(target_arch="wasm32")]
        {let _=request;Err(Error::Unsupported("authorized HTTP transport"))}
    }

    fn publish_audio_loop_metadata(
        &mut self,
        client: ClientId,
        entries: &[crysirror_core::service::AudioLoopMetadata],
    ) -> crysirror_core::Result<crysirror_core::service::AudioLoopCatalogReceipt> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.audio_loop_catalog.publish(client, entries)
    }
    fn audio_loop_metadata(
        &self,
        client: ClientId,
        asset: &str,
    ) -> crysirror_core::Result<Option<crysirror_core::service::AudioLoopMetadata>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.audio_loop_catalog.get(client, asset)
    }
    fn clear_audio_loop_metadata(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::service::AudioLoopCatalogReceipt> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.audio_loop_catalog.clear(client)
    }
    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<crysirror_core::service::LogReceipt> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.logs.append(client, self.clock_ms, message)
    }
    fn log_snapshot(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::service::LogSnapshot> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.logs.snapshot(client))
    }
    fn keyboard_locks(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::service::KeyboardLockSnapshot> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.keyboard_locks.get(&client).copied().unwrap_or(
            crysirror_core::service::KeyboardLockSnapshot {
                client,
                revision: 0,
                logical: Default::default(),
                physical: None,
                physical_control_supported: false,
            },
        ))
    }
    fn set_keyboard_locks(
        &mut self,
        client: ClientId,
        state: crysirror_core::service::KeyboardLockState,
    ) -> crysirror_core::Result<crysirror_core::service::KeyboardLockSnapshot> {
        let mut snapshot = self.keyboard_locks(client)?;
        if snapshot.logical != state {
            snapshot.revision = snapshot
                .revision
                .checked_add(1)
                .ok_or(Error::Limit("keyboard lock revision"))?;
            snapshot.logical = state;
            self.keyboard_locks.insert(client, snapshot);
        }
        Ok(snapshot)
    }

    fn audio_codec_supported(&self, client: ClientId, codec: &str) -> crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(crysirror_audio::decoder::codec_supported(codec))
    }
    fn mesh_frame_history(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<Option<Arc<dyn crysirror_core::service::MeshFrameHistory>>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.mesh_frame_history
            .clone()
            .map(|p| p.client(client))
            .transpose()
    }
    fn program_device(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<Option<Arc<dyn crysirror_core::service::ProgramDevice>>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.program_device.clone().map(|p| p.client(client)).transpose()
    }
    fn capture_audio_sequence(
        &self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
    ) -> crysirror_core::Result<crysirror_core::service::AudioSequenceCursor> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .capture(client.0, handle)
            .map_err(|e| Error::Io(format!("audio cue cursor: {e:#}")))
    }
    fn restore_audio_sequence(
        &mut self,
        client: ClientId,
        spec: crysirror_core::service::AudioSequenceSpec,
        cursor: crysirror_core::service::AudioSequenceCursor,
    ) -> crysirror_core::Result<crysirror_core::service::AudioSequenceHandle> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .restore(client.0, spec, cursor)
            .map_err(|e| Error::Io(format!("audio cue cursor: {e:#}")))
    }
    fn create_audio_sequence(
        &mut self,
        client: ClientId,
        spec: crysirror_core::service::AudioSequenceSpec,
        seed: u32,
    ) -> crysirror_core::Result<crysirror_core::service::AudioSequenceHandle> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .create(client.0, spec, seed)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn advance_audio_sequence(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
        game_ms: u64,
        real_ms: u64,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .advance(client.0, handle, game_ms, real_ms)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn poll_audio_sequence(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
        seed: Option<u32>,
    ) -> crysirror_core::Result<Option<crysirror_core::service::AudioSequenceEmission>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .poll(client.0, handle, seed)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn complete_audio_sequence(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
        serial: u64,
        duration_ms: u64,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .complete(client.0, handle, serial, duration_ms)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn audio_sequence_info(
        &self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
    ) -> crysirror_core::Result<crysirror_core::service::AudioSequenceInfo> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .info(client.0, handle)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn release_audio_sequence(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioSequenceHandle,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .sequences
            .release(client.0, handle)
            .map_err(|e| Error::Io(format!("audio cue sequence: {e:#}")))
    }
    fn audio_mix_group(
        &self,
        client: ClientId,
        name: &str,
    ) -> crysirror_core::Result<Option<crysirror_core::service::AudioMixGroupInfo>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .mixer
            .mix_group(client.0, name)
            .map_err(|e| Error::Io(format!("audio mix group: {e:#}")))
    }
    fn begin_audio_resource(
        &mut self,
        client: ClientId,
        asset: crysirror_core::service::AudioAsset,
        measure_frames: bool,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let storage = self.fs.storage(client)?;
        self.channel_audio
            .begin_resource_preparation(client.0, asset, measure_frames, storage)
            .map_err(|e| Error::Io(format!("audio resource preparation: {e:#}")))
    }
    fn begin_encoded_audio_resource(
        &mut self,
        client: ClientId,
        name: &str,
        encoded: crysirror_core::service::EncodedAudio,
        measure_frames: bool,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .begin_encoded_resource_preparation(client.0, name, encoded, measure_frames)
            .map_err(|error| Error::Io(format!("encoded audio resource preparation: {error:#}")))
    }
    fn begin_resident_audio(
        &mut self,
        client: ClientId,
        reader: Arc<dyn crysirror_core::service::AssetReader>,
        name: &str,
        unknown_pcm16_bytes: Option<u64>,
    ) -> crysirror_core::Result<crysirror_core::service::ResidentAudioJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_owned());
        self.channel_audio
            .prepare_resident_audio(client, reader, extension, unknown_pcm16_bytes, &self.host_tasks)
            .map_err(|error| Error::Io(format!("resident audio preparation: {error:#}")))
    }
    fn begin_transformed_audio_resource(
        &mut self,
        client: ClientId,
        asset: crysirror_core::service::AudioAsset,
        transform: crysirror_core::service::AudioResourceTransform,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let storage = self.fs.storage(client)?;
        self.channel_audio
            .begin_transformed_resource_preparation(client.0, asset, transform, storage)
            .map_err(|e| Error::Io(format!("transformed audio resource: {e:#}")))
    }
    fn audio_resource_preparation(
        &mut self,
        client: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<crysirror_core::service::AudioResourcePreparation> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .resources
            .preparation(client.0, ticket)
            .map_err(|e| Error::Io(format!("audio resource preparation: {e:#}")))
    }
    fn release_audio_resource_preparation(
        &mut self,
        client: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .resources
            .release_preparation(client.0, ticket)
            .map_err(|e| Error::Io(format!("audio resource receipt: {e:#}")))
    }
    fn begin_spectrum_graph(&mut self,client:ClientId,source:Option<crysirror_core::service::AudioResourceHandle>,position:u64,destination:crysirror_core::image_processing::ImageInput,spec:crysirror_core::service::SpectrumGraphSpec,state:crysirror_core::service::SpectrumGraphState)->crysirror_core::Result<crysirror_core::service::SpectrumGraphJob>{
        if !self.clients.contains(&client){return Err(Error::NotFound);}
        let sound=source.map(|h|self.channel_audio.resources.capture(client.0,h).map_err(|e|Error::Io(e.to_string()))).transpose()?;
        crate::image_processing::spectrum::begin(client,sound,position,destination,spec,state,self.fs.storage(client)?,self.decoders.clone(),self.image_tasks.clone(),self.image_memory.clone())
    }
    fn begin_audio_samples(&mut self,client:ClientId,resource:crysirror_core::service::AudioResourceHandle,request:crysirror_core::service::AudioSampleRequest)->crysirror_core::Result<Box<dyn crysirror_core::service::AudioSampleQuery>>{
        if !self.clients.contains(&client){return Err(Error::NotFound);}
        self.channel_audio.resources.begin_samples(client.0,resource,request,&self.image_tasks).map_err(|e|Error::Io(format!("audio source samples: {e:#}")))
    }
    fn begin_audio_visual_samples(&mut self,client:ClientId,resource:crysirror_core::service::AudioResourceHandle,request:crysirror_core::service::AudioSampleRequest)->crysirror_core::Result<Box<dyn crysirror_core::service::AudioSampleQuery>>{
        if !self.clients.contains(&client){return Err(Error::NotFound);}
        self.channel_audio.resources.begin_visual_samples(client.0,resource,request,&self.image_tasks).map_err(|e|Error::Io(format!("audio visualization samples: {e:#}")))
    }
    fn audio_resource_info(
        &self,
        client: ClientId,
        resource: crysirror_core::service::AudioResourceHandle,
    ) -> crysirror_core::Result<crysirror_core::service::AudioResourceInfo> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .resources
            .capture(client.0, resource)
            .map(|r| r.info())
            .map_err(|e| Error::Io(format!("audio resource inspection: {e:#}")))
    }
    fn release_audio_resource(
        &mut self,
        client: ClientId,
        resource: crysirror_core::service::AudioResourceHandle,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .resources
            .release(client.0, resource)
            .map_err(|e| Error::Io(format!("audio resource release: {e:#}")))
    }
    fn begin_audio_release(
        &mut self,
        client: ClientId,
        spec: crysirror_core::service::AudioReleaseSpec,
    ) -> crysirror_core::Result<crysirror_core::service::AudioReleaseHandle> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .begin_audio_release(client.0, spec)
            .map_err(|e| Error::Io(format!("audio release admission: {e:#}")))
    }
    fn advance_audio_release(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioReleaseHandle,
        elapsed_updates: u64,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .advance_audio_release(client.0, handle, elapsed_updates)
            .map_err(|e| Error::Io(format!("audio release advance: {e:#}")))
    }
    fn audio_release_info(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioReleaseHandle,
    ) -> crysirror_core::Result<crysirror_core::service::AudioReleaseInfo> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .audio_release_info(client.0, handle)
            .map_err(|e| Error::Io(format!("audio release publication: {e:#}")))
    }
    fn release_audio_release(
        &mut self,
        client: ClientId,
        handle: crysirror_core::service::AudioReleaseHandle,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .release_audio_release(client.0, handle)
            .map_err(|e| Error::Io(format!("audio release receipt: {e:#}")))
    }
    fn audio_info(
        &self,
        client: ClientId,
        channel: u32,
    ) -> crysirror_core::Result<Option<crysirror_core::service::AudioPlaybackInfo>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .playback_info(client.0, channel)
            .map_err(|e| Error::Io(format!("shared audio transport: {e:#}")))
    }
    fn audio_fade_in_frames(
        &self,
        client: ClientId,
        channel: u32,
    ) -> crysirror_core::Result<Option<u64>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .fade_in_frames(client.0, channel)
            .map_err(|e| Error::Io(format!("shared audio fade-in: {e:#}")))
    }
    fn set_audio_channel_retirement(
        &mut self,
        client: ClientId,
        channel: u32,
        retire: bool,
    ) -> crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .set_channel_retirement(client.0, channel, retire)
            .map_err(|error| Error::Io(format!("shared channel retirement: {error:#}")))
    }
    fn resume_retained_audio_channel(
        &mut self,
        client: ClientId,
        channel: u32,
        looping: bool,
    ) -> crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .resume_retained_channel(client.0, channel, looping)
            .map_err(|error| Error::Io(format!("resume retained audio channel: {error:#}")))
    }
    fn audio_source_level(
        &self,
        client: ClientId,
        channel: u32,
    ) -> crysirror_core::Result<Option<[u32; 2]>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .source_level(client.0, channel)
            .map_err(|e| Error::Io(format!("shared audio source meter: {e:#}")))
    }
    fn begin_audio_replacement(
        &mut self,
        client: ClientId,
        requests: Vec<crysirror_core::service::AudioRequest>,
    ) -> crysirror_core::Result<crysirror_core::service::AudioReplacementJob> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        crate::audio_replacement::begin(
            &self.channel_audio,
            self.audio_replacement_owner.clone(),
            client,
            requests,
            self.fs.storage(client)?,
            self.host_tasks.clone(),
        )
    }
    fn set_audio_gain_envelope(&mut self, client: ClientId, channel: u32,
        spec: Option<crysirror_core::service::AudioGainEnvelopeSpec>) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        self.channel_audio.set_gain_envelope(client.0, channel, spec)
            .map_err(|error| Error::Io(format!("stepped audio gain: {error:#}")))
    }
    fn audio_gain_envelope_info(&self, client: ClientId, channel: u32)
        -> crysirror_core::Result<Option<crysirror_core::service::AudioGainEnvelopeInfo>> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        self.channel_audio.gain_envelope_info(client.0, channel)
            .map_err(|error| Error::Io(format!("stepped audio gain status: {error:#}")))
    }
    fn begin_audio_seek(
        &mut self,
        client: ClientId,
        channel: u32,
        frame: u64,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .begin_channel_seek(client.0, channel, frame)
            .map_err(|e| Error::Io(format!("shared audio seek: {e:#}")))
    }
    fn begin_retained_audio_rewind(
        &mut self,
        client: ClientId,
        channel: u32,
        looping: bool,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .begin_retained_channel_rewind(client.0, channel, looping)
            .map_err(|error| Error::Io(format!("retained audio rewind: {error:#}")))
    }
    fn audio_seek_preparation(
        &mut self,
        client: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<crysirror_core::service::AudioPreparation> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .channel_seek_preparation(client.0, ticket)
            .map_err(|e| Error::Io(format!("shared audio seek: {e:#}")))
    }
    fn release_audio_seek(&mut self, client: ClientId, ticket: u64) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .release_channel_seek(client.0, ticket)
            .map_err(|e| Error::Io(format!("shared audio seek: {e:#}")))
    }
    fn audio_playing(&self, client: ClientId, channel: u32) -> crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.channel_audio.is_playing(client.0, channel))
    }
    fn query_engine(
        &mut self,
        client: ClientId,
        query: crysirror_core::service::EngineQuery,
    ) -> crysirror_core::Result<Vec<u8>> {
        use crysirror_core::service::EngineQuery as Q;
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let result = match query {
            Q::InputRouteDelivery => serde_json::to_value(
                self.engine
                    .input_routes
                    .poll(client)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::InputRouteReceiver(id) => {
                serde_json::to_value(self.engine.input_routes.receiver(client, id))
            }
            Q::InputRouteStats => serde_json::to_value(self.engine.input_routes.stats(client)),
            Q::EntityPoseSeed(id) => {
                let world=&self.engine.world;
                let entity=world.handle(client,id).ok().and_then(|handle|world.entity(handle).ok());
                Ok(serde_json::json!(entity.filter(|e|e.parent.is_none())
                    .map(|entity|serde_json::json!({"clock_ms":self.clock_ms,
                        "transform":entity.transform,"animation":entity.animation}))))
            }
            Q::VfxSequence {
                entity,
                revision,
                completed_tick,
                exchange_epoch,
            } => Ok(self
                .query_vfx_sequence(client, entity, revision, completed_tick, exchange_epoch)
                .map_err(|e| Error::Io(e.to_string()))?),
            Q::LayerTransition => serde_json::to_value(
                self.engine.layers.transition().filter(|t| t.owner == client.0),
            ),
            Q::LayerCrossfade(id) => serde_json::to_value(self.engine.layers.crossfade(client, id)),
            Q::LayerMotion(id) => serde_json::to_value(
                self.engine
                    .layers
                    .motion_status(client, id)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::LayerSequencePreview{id,rate,fast}=>serde_json::to_value(self.engine.layers.sequence_preview(client,id,rate,fast).map_err(|e|Error::Io(e.to_string()))?),
            Q::LayerSequence(id)=>serde_json::to_value(self.engine.layers.sequence_status(client,id).map_err(|e|Error::Io(e.to_string()))?),
            Q::Layer(id) => serde_json::to_value(self.engine.layers.get(client, id)),
            Q::Canvas(id) => serde_json::to_value(self.engine.canvases.surface(client, id)),
            Q::CanvasPixel { id, point } => serde_json::to_value(
                self.engine
                    .canvases
                    .sample_pixel(client, id, point)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::UiWidget(id) => serde_json::to_value(self.engine.ui.get(client.0, id)),
            Q::UiInteraction(id) => serde_json::to_value(self.engine.ui.interaction(client.0, id)),
            Q::UiTextAction(id) => serde_json::to_value(self.engine.ui.text_action(client.0, id)),
            Q::UiInputEligible(id) => serde_json::to_value(
                self.engine
                    .ui
                    .input_eligible(client.0, id, self.capture_canvas)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::UiMotion(id) => serde_json::to_value(
                self.engine
                    .ui
                    .motion_status(client, id)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::UiSnapshot { canvas, root } => serde_json::to_value(
                self.engine
                    .ui
                    .snapshot_layers(client.0, canvas, root)
                    .map_err(|e| Error::Io(e.to_string()))?,
            ),
            Q::UiSubtreeEvents(root) => serde_json::to_value(self.engine.ui.drain_subtree_events(client.0,root)),
            Q::ContextMenuOpen(id) => serde_json::to_value(self.engine.ui.menus.context_open(client.0, id)),
            Q::UiEvents | Q::MenuEvents | Q::DialogEvents => {
                serde_json::to_value(self.engine.ui.drain_events(
                    client.0,
                    match query {
                        Q::MenuEvents => Some("menu_activate"),
                        Q::DialogEvents => Some("dialog_result"),
                        _ => None,
                    },
                ))
            }
        }
        .map_err(|e| Error::Io(e.to_string()))?;
        serde_json::to_vec(&result).map_err(|e| Error::Io(e.to_string()))
    }

    fn image_size(&mut self, client: ClientId, asset: &str) -> crysirror_core::Result<[u32; 2]> {
        let key = (client, asset.to_owned());
        if let Some((size, _)) = self.image_dimensions.get(&key) {
            return Ok(*size);
        }
        let path = VfsPath::new(crysirror_core::path::Mount::Asset, asset)?;
        let storage = self.fs.storage(client)?;
        let bytes = storage.read(&path)?;
        let source =
            |name: &str| storage.read(&VfsPath::new(crysirror_core::path::Mount::Asset, name)?);
        let image = self
            .decoders
            .decode_with(asset, &bytes, Some(&source), None, None)
            .map_err(|e| Error::Io(e.to_string()))?;
        let size = [image.width, image.height];
        if self.image_dimensions.len() >= 4096 {
            return Err(Error::Limit("image metadata cache"));
        }
        self.image_dimensions.insert(
            key,
            (
                size,
                image.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255),
            ),
        );
        Ok(size)
    }

    fn image_is_opaque(&mut self, client: ClientId, asset: &str) -> crysirror_core::Result<bool> {
        self.image_size(client, asset)?;
        Ok(self.image_dimensions[&(client, asset.to_owned())].1)
    }
    fn font_metrics(
        &self,
        font: &str,
        size: f32,
        character: char,
    ) -> crysirror_core::Result<crysirror_core::service::FontMetrics> {
        self.text
            .metrics(font, size, character)
            .map_err(|e| Error::Io(e.to_string()))
    }
    fn media_request(
        &mut self,
        client: ClientId,
        request: crysirror_core::service::MediaRequest,
    ) -> crysirror_core::Result<VfsPath> {
        use crysirror_core::{path::Mount, service::MediaRequest};
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let packed_alpha = matches!(&request, MediaRequest::PlayAlpha { .. });
        let side_alpha = matches!(&request, MediaRequest::PlaySideAlpha { .. });
        let id = request.id();
        if id >= 1024 {
            return Err(Error::Limit("media identity"));
        }
        let slot = 0x7100_0000 + id;
        match request {
            MediaRequest::Play { asset, looping, audio, gain, .. }
            | MediaRequest::PlayAlpha { asset, looping, audio, gain, .. }
            | MediaRequest::PlaySideAlpha { asset, looping, audio, gain, .. } => {
                let path = VfsPath::new(Mount::Asset, &asset)?;
                let storage = self.fs.storage(client)?;
                self.media
                    .play(
                        client,
                        id,
                        storage,
                        &path,
                        crate::media::MediaOptions {
                            packed_alpha,
                            side_alpha,
                            looping,
                            audio,
                            gain,
                            audio_channel: 0x7000_0000 + id,
                            clock: crate::media::MediaClock::Engine,
                        },
                        self.clock_ms,
                    )
                    .map_err(|e| Error::Io(e.to_string()))?;
                self.surfaces
                    .push((client, slot, Some((1, 1, vec![0, 0, 0, 255]))));
            }
            MediaRequest::Stop { .. } => self
                .media
                .stop(client, id)
                .map_err(|e| Error::Io(e.to_string()))?,
            MediaRequest::SetGain { gain, .. } => {
                let update = self
                    .media
                    .gain_update(client, id, gain)
                    .map_err(|e| Error::Io(e.to_string()))?;
                if let Some(update) = update {
                    self.channel_audio
                        .submit(update.client.0, update.request)
                        .map_err(|e| Error::Io(e.to_string()))?;
                }
                self.media.commit_gain(client, id, gain);
            }
            MediaRequest::Remove { .. } => {
                self.media
                    .remove(client, id)
                    .map_err(|e| Error::Io(e.to_string()))?;
                self.surfaces.push((client, slot, None));
            }
            MediaRequest::SetClock { now_ms, .. } => {
                self.media
                    .set_clock(client, id, now_ms)
                    .map_err(|e| Error::Io(e.to_string()))?;
            }
            MediaRequest::Pause { .. } => self
                .media
                .pause(client, id, self.clock_ms)
                .map_err(|e| Error::Io(e.to_string()))?,
            MediaRequest::Resume { .. } => self
                .media
                .resume(client, id, self.clock_ms)
                .map_err(|e| Error::Io(e.to_string()))?,
            MediaRequest::Seek { position_ms, .. } => self
                .media
                .seek(client, id, position_ms, self.clock_ms)
                .map_err(|e| Error::Io(e.to_string()))?,
            MediaRequest::SelectAudioStream { stream, .. } => self
                .media
                .select_audio_stream(client, id, stream, self.clock_ms)
                .map_err(|e| Error::Io(e.to_string()))?,
            MediaRequest::SetRate { rate, preserve_pitch, .. } => self
                .media
                .set_rate(client, id, rate, preserve_pitch, self.clock_ms)
                .map_err(|e| Error::Io(e.to_string()))?,
        }
        for audio in self.media.take_audio() {
            self.channel_audio
                .submit(audio.client.0, audio.request)
                .map_err(|e| Error::Io(e.to_string()))?;
        }
        VfsPath::new(Mount::Asset, &format!("__surface/{slot}"))
    }
    fn media_reader(&mut self,client:ClientId,id:u32,source:Arc<dyn crysirror_core::service::AssetReader>,options:crysirror_core::service::MediaSourceOptions)->crysirror_core::Result<VfsPath>{
        self.start_reader_media(client, id, source, options, None, None)
    }
    fn media_reader_with_pcm16_gain(
        &mut self,
        client: ClientId,
        id: u32,
        source: Arc<dyn crysirror_core::service::AssetReader>,
        options: crysirror_core::service::MediaSourceOptions,
        gain: crysirror_core::service::AudioPcm16Gain,
    ) -> crysirror_core::Result<VfsPath> {
        self.start_reader_media(client, id, source, options, Some(gain), None)
    }
    fn indexed_movie_reader(&mut self, client: ClientId, id: u32, source: Arc<dyn crysirror_core::service::AssetReader>,
        options: crysirror_core::service::MediaSourceOptions, gain: crysirror_core::service::AudioPcm16Gain,
        pacing: crysirror_core::service::IndexedMoviePacing) -> crysirror_core::Result<VfsPath> {
        self.start_reader_media(client, id, source, options, Some(gain), Some(pacing))
    }
    fn display_info(&self) -> Option<crysirror_core::service::DisplayInfo> {
        self.display
    }
    fn request_window_icon(
        &mut self, client: ClientId, size: [u32; 2], rgba: Vec<u8>,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.engine.ui.window_requests.set_icon(client.0, size, rgba)
            .map_err(|error| Error::Io(error.to_string()))
    }
    fn window_focused(&self, client: ClientId) -> crysirror_core::Result<Option<bool>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.window_focused)
    }
    fn presentation_fps(&self) -> Option<u32> {
        self.presentation_fps
    }
    fn window_geometry(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<Option<crysirror_core::service::WindowGeometry>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.window_geometry)
    }
    fn window_minimized(&self, client: ClientId) -> crysirror_core::Result<Option<bool>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.window_minimized)
    }

    fn window_maximized(&self, client: ClientId) -> crysirror_core::Result<Option<bool>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.window_maximized)
    }
    fn window_fullscreen(&self, client: ClientId) -> crysirror_core::Result<Option<bool>> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        Ok(self.window_fullscreen)
    }
    // Native SetCursorPos-style warps use the same scoped UI command as
    // script `Ui.warpPointer`: the window host moves the OS pointer, the
    // offline host keeps its explicit track. No input event is fabricated.
    fn warp_pointer(&mut self, client: ClientId, x: i32, y: i32) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) { return Err(Error::NotFound); }
        let bytes = serde_json::to_vec(&serde_json::json!({"ui":[{"op":"warp_pointer","position":[x,y]}]}))
            .map_err(|e| Error::Io(e.to_string()))?;
        self.submit_engine(client, 1, &bytes).map(|_| ())
    }
    fn ui_input_owned(&self, client: ClientId) -> crysirror_core::Result<bool> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if self.input_observation.is_none() {
            return Err(Error::Unsupported("UI input frame has not been admitted"));
        }
        Ok(self.engine.input_routes.ui_owns_input())
    }
    fn pointer_activity(&self, client: ClientId) -> crysirror_core::Result<Option<u64>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self.pointer_activity)
    }
    fn set_controller_rumble(&mut self, client: ClientId, motors: &[(u32, [u16; 2])]) {
        if !self.clients.contains(&client) {
            return;
        }
        self.rumble.retain(|&(owner, _), _| owner != client);
        let Some(input) = &self.input_sources else {
            return;
        };
        if self.engine.input_routes.ui_owns_input()
            || self.window_focused == Some(false)
            || self.window_minimized == Some(true)
        {
            return;
        }
        for &(id, levels) in motors.iter().take(16) {
            if levels != [0, 0] && input.sources.controllers.iter().any(|pad| pad.id == id) {
                self.rumble.insert((client, id), levels);
            }
        }
    }

    fn input_sources(&self,client:ClientId)->crysirror_core::Result<crysirror_core::service::InputSourcesObservation>{
        if !self.clients.contains(&client){return Err(Error::NotFound);}
        let mut observation=self.input_sources.clone().ok_or(Error::Unsupported("input sources have not been admitted by the host"))?;
        observation.client=client;
        if self.engine.input_routes.ui_owns_input(){
            observation.sources.keyboard_pointer.buttons_down=0;observation.sources.keyboard_pointer.buttons_pressed=0;
            observation.sources.extended_keys = 0;
            for pad in &mut observation.sources.controllers{pad.buttons.fill(0.0);pad.axes.fill(0.0);}
        }
        Ok(observation)
    }
    fn input_observation(
        &self,
        client: ClientId,
    ) -> crysirror_core::Result<crysirror_core::service::InputObservation> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let mut observation = self.input_observation.ok_or(Error::NotFound)?;
        observation.client = client;
        Ok(observation)
    }
    fn begin_desktop_request(&mut self,client:ClientId,request:crysirror_core::service::DesktopRequest)->crysirror_core::Result<Box<dyn crysirror_core::service::DesktopRequestJob>>{
        if !self.clients.contains(&client){return Err(Error::NotFound);}
        request.validate()?;
        if let crysirror_core::service::DesktopRequest::InputMethod {open} = request {
            return self.text_input.request_input_method(client,open);
        }
        self.desktop_provider.as_ref().ok_or(Error::Unsupported("desktop host provider"))?.begin(client,request)
    }
    fn platform_integration(
        &self,
        client: ClientId,
        integration: crysirror_core::service::PlatformIntegration,
    ) -> crysirror_core::Result<crysirror_core::service::PlatformIntegrationInfo> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if let Some(provider) = &self.platform_integration_provider {
            let info = provider.info(client, integration)?;
            if info.client != client
                || info.integration != integration
                || info.available && info.backend.is_none()
            {
                return Err(Error::Invalid("platform integration owner/backend receipt"));
            }
            Ok(info)
        } else {
            Ok(crysirror_core::service::PlatformIntegrationInfo {
                client,
                integration,
                available: false,
                backend: None,
            })
        }
    }
    fn media_info(
        &self,
        client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<crysirror_core::service::MediaInfo> {
        use crate::media::MediaState as S;
        use crysirror_core::service::{MediaInfo, MediaPhase as P};
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let state = self.media.status(client, id).ok_or(Error::NotFound)?;
        Ok(MediaInfo {
            phase: match state.state {
                S::Loading => P::Loading,
                S::Playing => P::Playing,
                S::Ended => P::Ended,
                S::Stopped => P::Stopped,
                S::Failed => P::Failed,
            },
            position_ms: state.position_ms,
            published_frames: state.published_frames,
            paused: state.paused,
            frame_ms: state.frame_ms,
            size: state.size,
            duration_ms: state.duration_ms,
        })
    }

    fn media_image(
        &self,
        client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<Option<Arc<dyn crysirror_core::image_processing::ImageResource>>>
    {
        Ok(self
            .media_frame(client, id)?
            .map(|frame| crate::media_image::view(client, frame)))
    }
    fn media_audio_clock(&self, client: ClientId, id: u32) -> crysirror_core::Result<crysirror_core::service::MediaAudioClock> {
        use crysirror_core::service::MediaAudioClock;
        if !self.clients.contains(&client) || self.media.status(client, id).is_none() {
            return Err(Error::NotFound);
        }
        let Some(channel) = self.media.track_channel(client, id) else {
            return Ok(MediaAudioClock::NoTrack);
        };
        let playing = self.channel_audio.playback_info(client.0, channel)
            .map_err(|err| Error::Io(err.to_string()))?
            .filter(|info| info.source_playing);
        Ok(playing.map_or(MediaAudioClock::Inactive, |info| {
            MediaAudioClock::Playing(info.position_frames.saturating_mul(1000) / u64::from(info.source_rate.max(1)))
        }))
    }

    fn media_frame(
        &self,
        client: ClientId,
        id: u32,
    ) -> crysirror_core::Result<Option<crysirror_core::service::MediaFrame>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if self.media.status(client, id).is_none() {
            return Err(Error::NotFound);
        }
        Ok(self.media.frame(client, id))
    }

    fn midi_bank_preparation(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn crysirror_core::service::MidiBankPreparation>> {
        let storage = self.storage(client)?;
        Ok(self.channel_audio.midi_bank(client.0, storage))
    }
    fn begin_audio(
        &mut self,
        client: ClientId,
        request: crysirror_core::service::AudioRequest,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let storage = self.fs.storage(client)?;
        self.channel_audio
            .begin_preparation(client.0, request, storage)
            .map_err(|e| Error::Io(format!("shared audio preparation: {e:#}")))
    }
    fn begin_metered_audio(
        &mut self,
        client: ClientId,
        request: crysirror_core::service::AudioRequest,
        meter: crysirror_core::service::AudioSourceMeterSpec,
    ) -> crysirror_core::Result<u64> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let storage = self.fs.storage(client)?;
        self.channel_audio
            .begin_preparation_with_meter(client.0, request, storage, Some(meter))
            .map_err(|e| Error::Io(format!("shared audio preparation: {e:#}")))
    }
    fn audio_preparation(
        &mut self,
        client: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<crysirror_core::service::AudioPreparation> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .preparation(client.0, ticket)
            .map_err(|e| Error::Io(format!("shared audio preparation: {e:#}")))
    }
    fn release_audio(&mut self, client: ClientId, ticket: u64) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .release_preparation(client.0, ticket)
            .map_err(|e| Error::Io(format!("shared audio preparation: {e:#}")))
    }
    fn submit_audio(
        &mut self,
        client: ClientId,
        request: crysirror_core::service::AudioRequest,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .submit(client.0, request)
            .map_err(|e| Error::Io(format!("shared audio: {e:#}")))
    }
    fn set_playback_gains(
        &mut self,
        client: ClientId,
        audio: &[(u32, f32)],
        media: &[(u32, f32)],
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if audio.len().saturating_add(media.len()) > 256 {
            return Err(Error::Limit("playback gain batch"));
        }
        if media
            .iter()
            .enumerate()
            .any(|(i, (id, _))| media[..i].iter().any(|(prior, _)| prior == id))
        {
            return Err(Error::Invalid("duplicate media gain target"));
        }
        let mut gains = audio.to_vec();
        for &(id, gain) in media {
            let update = self
                .media
                .gain_update(client, id, gain)
                .map_err(|e| Error::Io(e.to_string()))?;
            if let Some(update) = update {
                let crysirror_core::service::AudioRequest::SetGain { channel, gain, .. } = update.request else {
                    unreachable!("media gain update only produces a gain control");
                };
                gains.push((channel, gain));
            }
        }
        self.channel_audio
            .set_gains(client.0, &gains)
            .map_err(|e| Error::Io(format!("shared audio gain batch: {e:#}")))?;
        for &(id, gain) in media {
            self.media.commit_gain(client, id, gain);
        }
        Ok(())
    }
    fn update_audio_pcm16_gain(
        &mut self,
        client: ClientId,
        channel: u32,
        update: crysirror_core::service::AudioPcm16GainUpdate,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .update_pcm16_gain(client.0, channel, update)
            .map_err(|e| Error::Io(format!("shared PCM16 gain: {e:#}")))
    }
    fn set_audio_pcm16_device_gain(&mut self, client: ClientId, gain: u16) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.channel_audio
            .mixer
            .set_pcm16_device_gain(client.0, gain)
            .map_err(|error| Error::Io(format!("shared PCM16 device gain: {error:#}")))
    }
    fn replace_audio_channels(
        &mut self,
        client: ClientId,
        channels: &[u32],
        prepared: Option<&Arc<dyn crysirror_core::service::AudioReplacementResource>>,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let prepared = prepared
            .map(|resource| crate::audio_replacement::take(&self.audio_replacement_owner, client, resource))
            .transpose()?;
        self.channel_audio
            .stage_channel_replacement(client.0, channels, prepared)
            .map_err(|e| Error::Io(format!("scoped audio replacement: {e:#}")))?
            .install();
        Ok(())
    }
    fn submit_pcm(
        &mut self,
        client: ClientId,
        sample_rate: u32,
        frames: &[[f32; 2]],
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if sample_rate != 48_000 {
            return Err(Error::Unsupported("PCM output sample rate"));
        }
        if !frames
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= 256.)
        {
            return Err(Error::Invalid("PCM output samples"));
        }
        let before = self.pcm.get(&client).map_or(0, Vec::len);
        if before.checked_add(frames.len()).is_none_or(|n| n > 96_000) {
            return Err(Error::Limit("PCM output queue; drain between frames"));
        }
        self.pcm
            .entry(client)
            .or_default()
            .extend_from_slice(frames);
        Ok(())
    }
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        // A mounted translation override replaces whole text runs before the
        // batch reaches the scene; without one the batch is submitted as-is.
        let translation = self.translation.as_mut().filter(|t| t.client == client);
        let translated = translation.as_ref().map(|t| t.apply(commands));
        let submitted = translated.as_deref().unwrap_or(commands);
        self.scene.apply_batch(client, submitted, Limits::default())?;
        if let Some(translation) = translation {
            translation.record(&self.text, commands);
        }
        let commands = submitted;
        if self.trace.len() == 256 {
            self.trace.pop_front();
        }
        self.trace.push_back(TraceEvent {
            frame: self.scene.frame(),
            time_ms: self.clock_ms,
            client: client.0,
            commands: commands
                .iter()
                .take(64)
                .map(|c| format!("{c:?}").chars().take(512).collect())
                .collect(),
        });
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock_ms
    }
    fn task_driven_presentation(&self) -> bool {
        self.task_driven_presentation
    }
    fn presentation_time_ms(&self) -> u64 {
        self.presentation_clock_ms.unwrap_or(self.clock_ms)
    }
    fn submit_engine(
        &mut self,
        client: ClientId,
        schema: u32,
        data: &[u8],
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if schema != 1 {
            return Err(Error::Unsupported("engine batch schema"));
        }
        if data.len() > 4 * 1024 * 1024 {
            return Err(Error::Limit("engine batch"));
        }
        let batch: crysirror_scene::ServiceBatch =
            serde_json::from_slice(data).map_err(|e| Error::Io(e.to_string()))?;
        // Font preparation joins the same atomic UI publication. Ordinary
        // batches retain the existing fast path without cloning the UI.
        let prepared = if batch
            .ui
            .iter()
            .any(|op| matches!(op, crysirror_scene::ui::UiCommand::PutTooltip { .. }))
        {
            let mut ui = self.engine.ui.clone();
            let text = self.text.for_client(client);
            for op in &batch.ui {
                if let crysirror_scene::ui::UiCommand::PutTooltip { tooltip } = op {
                    ui.tooltips
                        .prepare(client.0, tooltip, &text)
                        .map_err(|e| Error::Io(format!("tooltip preparation: {e:#}")))?;
                }
            }
            Some(ui)
        } else {
            None
        };
        let prior = prepared.map(|ui| std::mem::replace(&mut self.engine.ui, ui));
        let result = self
            .engine
            .submit(client, &batch)
            .map_err(|e| Error::Io(format!("{e:#}")));
        if result.is_err() {
            if let Some(ui) = prior {
                self.engine.ui = ui;
            }
        }
        result
    }
    fn publish_image_resource(
        &mut self,
        client: ClientId,
        id: u32,
        image: Arc<dyn crysirror_core::image_processing::ImageResource>,
    ) -> crysirror_core::Result<crysirror_core::service::UploadedImage> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.collect_retired_images()?;
        self.published_images.publish(client, id, image)
    }
    fn capture_scene_checkpoint(
        &mut self, client:ClientId, scope:&crysirror_core::scene_checkpoint::SceneCheckpointScope,
    )->crysirror_core::Result<Arc<dyn crysirror_core::scene_checkpoint::SceneCheckpoint>> {
        if !self.clients.contains(&client){return Err(Error::NotFound)}
        crate::scene_checkpoint::capture(self,client,scope)
    }
    fn restore_scene_checkpoint(
        &mut self, client:ClientId, checkpoint:&dyn crysirror_core::scene_checkpoint::SceneCheckpoint,
        remove:&crysirror_core::scene_checkpoint::SceneCheckpointScope,
    )->crysirror_core::Result<()> {
        if !self.clients.contains(&client){return Err(Error::NotFound)}
        crate::scene_checkpoint::restore(self,client,checkpoint,remove)
    }
    fn published_image_resource(&mut self,client:ClientId,path:&str)->crysirror_core::Result<Option<Arc<dyn crysirror_core::image_processing::ImageResource>>>{
        if !self.clients.contains(&client){return Err(Error::NotFound)}
        let resource=self.published_images.get(client,path).and_then(|surface|surface._resource);
        if resource.as_ref().is_some_and(|resource|resource.client()!=client){return Err(Error::Invalid("foreign published image resource"))}
        Ok(resource)
    }
    fn release_image_resource(
        &mut self,
        client: ClientId,
        path: &str,
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let (complete, paths) = self.retained_images();
        self.published_images.retire(
            client,
            path,
            !complete || paths.contains(&(client, path.to_owned())),
        )
    }
    fn upload_model(&mut self, client: ClientId, id: u32, glb: &[u8]) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let limit = crysirror_core::limits::LARGE_ASSET_BYTES as usize;
        if glb.len() < 12 || &glb[..4] != b"glTF" || glb.len() > limit {
            return Err(Error::Invalid("model upload is not a GLB within the asset limit"));
        }
        let path = format!("__crysirror/{id}-{}.glb", content_hash(glb).to_hex());
        if self.generated.iter().map(|(_, _, b)| b.len()).sum::<usize>() + glb.len() > 2 * limit {
            return Err(Error::Limit("model upload batch"));
        }
        self.released_models.retain(|(c, p)| !(*c == client && p == &path));
        self.generated.push((client, path.clone(), glb.to_vec()));
        VfsPath::new(crysirror_core::path::Mount::Asset, &path)
    }
    fn upload_model_image(&mut self, client: ClientId, encoded: &[u8], extension: &str) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if !matches!(extension, "png" | "jpg") || encoded.is_empty() {
            return Err(Error::Invalid("model image is not a PNG or JPEG upload"));
        }
        let path = format!("__crysirror/tex-{}.{extension}", content_hash(encoded).to_hex());
        if !self.generated.iter().any(|(c, p, _)| *c == client && *p == path) {
            let limit = crysirror_core::limits::LARGE_ASSET_BYTES as usize;
            if self.generated.iter().map(|(_, _, b)| b.len()).sum::<usize>() + encoded.len() > 2 * limit {
                return Err(Error::Limit("model upload batch"));
            }
            self.generated.push((client, path.clone(), encoded.to_vec()));
        }
        VfsPath::new(crysirror_core::path::Mount::Asset, &path)
    }
    fn upload_hdr(&mut self, client: ClientId, id: u32, width: u32, height: u32, rgb: &[[f32; 3]]) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if width != height.saturating_mul(2) || !(2..=4096).contains(&width) || rgb.len() != (width as usize) * (height as usize) || rgb.iter().flatten().any(|v| !v.is_finite() || *v < 0.) {
            return Err(Error::Invalid("environment upload is not a finite 2:1 equirectangular image up to 4096 wide"));
        }
        let img = crysirror_asset::pbr::HdrImage { width, height, rgb: rgb.to_vec() };
        let bytes = crysirror_asset::sky::encode_hdr(&img).map_err(|e| Error::Io(e.to_string()))?;
        let path = format!("__crysirror/{id}-{}.hdr", content_hash(&bytes).to_hex());
        if self.generated.iter().map(|(_, _, b)| b.len()).sum::<usize>() + bytes.len() > 128 * 1024 * 1024 {
            return Err(Error::Limit("environment upload batch"));
        }
        self.released_models.retain(|(c, p)| !(*c == client && p == &path));
        self.generated.push((client, path.clone(), bytes));
        VfsPath::new(crysirror_core::path::Mount::Asset, &path)
    }
    fn release_model(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let path = path.relative();
        if !path.starts_with("__crysirror/") || !(path.ends_with(".glb") || path.ends_with(".hdr")) {
            return Err(Error::Invalid("model release outside generated models"));
        }
        // Not yet published this tick: drop the pending upload as well.
        self.generated.retain(|(c, p, _)| !(*c == client && p == path));
        if !self.released_models.iter().any(|(c, p)| *c == client && p == path) {
            self.released_models.push((client, path.to_owned()));
        }
        Ok(())
    }
    fn upload_rgba(
        &mut self,
        client: ClientId,
        id: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let expected =
            crysirror_image::rgba_len(width, height).map_err(|e| Error::Io(e.to_string()))?;
        if rgba.len() != expected {
            return Err(Error::Invalid("RGBA length"));
        }
        self.upload_rgba_lease(client, id, width, height, Arc::from(rgba))
    }
    fn upload_rgba_lease(
        &mut self, client: ClientId, id: u32, width: u32, height: u32, rgba: Arc<[u8]>,
    ) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let expected =
            crysirror_image::rgba_len(width, height).map_err(|e| Error::Io(e.to_string()))?;
        if rgba.len() != expected {
            return Err(Error::Invalid("RGBA length"));
        }
        let path = format!(
            "__crysirror/{id}-{width}-{height}-{}.png",
            content_hash(&rgba).to_hex()
        );
        let bytes = crysirror_image::encode_png_pixels(width, height, &rgba).map_err(|e| Error::Io(e.to_string()))?;
        // A batch holds at most twice the large-asset limit of generated
        // assets (the model limit), of which at most 64 MiB encoded images.
        let images = self
            .generated
            .iter()
            .filter(|(_, p, _)| p.ends_with(".png") && !p.starts_with("__crysirror/tex-"))
            .map(|(_, _, b)| b.len())
            .sum::<usize>();
        let total = self.generated.iter().map(|(_, _, b)| b.len()).sum::<usize>();
        if images + bytes.len() > 64 * 1024 * 1024 || total + bytes.len() > 2 * crysirror_core::limits::LARGE_ASSET_BYTES as usize {
            return Err(Error::Limit("image upload batch"));
        }
        self.collect_retired_images()?;
        let opaque = rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        self.published_images.retain_upload(client, &path, [width, height], rgba, opaque)?;
        self.released_models.retain(|(c, p)| !(*c == client && p == &path));
        self.generated.push((client, path.clone(), bytes));
        VfsPath::new(crysirror_core::path::Mount::Asset, &path)
    }
    fn upload_encoded_image(
        &mut self,
        client: ClientId,
        id: u32,
        name: &str,
        bytes: &[u8],
    ) -> crysirror_core::Result<crysirror_core::service::UploadedImage> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        let surface = self
            .decoders
            .decode_with(name, bytes, None, None, None)
            .map_err(|e| Error::Io(format!("decode `{name}`: {e:#}")))?;
        let opaque = surface.rgba.chunks_exact(4).all(|p| p[3] == 255);
        let path = self.upload_rgba(client, id, surface.width, surface.height, &surface.rgba)?;
        Ok(crysirror_core::service::UploadedImage {
            path,
            size: [surface.width, surface.height],
            opaque,
        })
    }
    fn image_metadata(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::ImageMetadata>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(Arc::new(SharedImageMetadata {
            text: self.text.for_client(client),
            storage: self.fs.storage(client)?,
            decoders: self.decoders.clone(),
            sizes: std::sync::Mutex::new(BTreeMap::new()),
            pending_metadata: std::sync::Mutex::new(None),
            ui_metadata_job: std::sync::Mutex::new(None),
            synchronous_image_facts: std::sync::Mutex::new(None),
            owner: client,
            tasks: self.image_tasks.clone(),
            memory: self.image_memory.clone(),
            prepared: self.image_preparation.clone(),
        }))
    }
    fn text_measurement(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::TextMeasurement>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(Arc::new(self.text.for_client(client)))
    }
    fn font_library(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::FontLibrary>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        Ok(self
            .fonts
            .for_client_with_text(client, self.fs.storage(client)?, &self.text))
    }
    fn storage(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn crysirror_core::service::ClientStorage>> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.fs.storage(client)
    }
    fn present_puppet_frame(
        &mut self,
        client: ClientId,
        layer: u32,
        data: &[u8],
    ) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if data.len() > 64 * 1024 * 1024 {
            return Err(Error::Limit("puppet frame payload"));
        }
        let frame: crysirror_puppet::PuppetFrame =
            serde_json::from_slice(data).map_err(|e| Error::Io(e.to_string()))?;
        frame.validate().map_err(|e| Error::Io(e.to_string()))?;
        for texture in &frame.textures {
            VfsPath::new(crysirror_core::path::Mount::Asset, texture)?;
            if let Some(layer) = crysirror_core::service::frame_history_layer(texture) {
                if !self
                    .mesh_frame_history
                    .as_ref()
                    .is_some_and(|p| p.registered(client, layer))
                {
                    return Err(Error::Unsupported("unreserved mesh frame-history resource"));
                }
            }
        }
        self.engine
            .layers
            .set_dynamic_puppet(client.0, layer, Arc::new(frame))
            .map_err(|e| Error::Io(e.to_string()))
    }
    fn present_surface(
        &mut self,
        client: ClientId,
        slot: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> crysirror_core::Result<VfsPath> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4
        {
            return Err(Error::Invalid("surface dimensions/length"));
        }
        // Last write in a tick wins; the asset store swaps it in after the tick.
        self.surfaces.retain(|s| !(s.0 == client && s.1 == slot));
        self.surfaces
            .push((client, slot, Some((width, height, rgba.to_vec()))));
        VfsPath::new(
            crysirror_core::path::Mount::Asset,
            &format!("{}{slot}", crate::assets::SURFACE_PREFIX),
        )
    }
    fn release_surface(&mut self, client: ClientId, slot: u32) -> crysirror_core::Result<()> {
        if !self.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        self.surfaces.retain(|s| !(s.0 == client && s.1 == slot));
        self.surfaces.push((client, slot, None));
        Ok(())
    }
}
// Restore grants immutable uploads only. It cannot read/write files, submit
// commands, advance clocks or touch the live scene while staging a VM.
// Restore hooks share the host's upload validation and batch limits. Keep
// live queues and catalog handles out of reach until every hook has returned.
struct RestoreBatch<'a> {
    host: &'a mut SharedHost,
    images: crate::published_images::PublishedImages,
    generated: Vec<(ClientId, String, Vec<u8>)>,
    released: Vec<(ClientId, String)>,
}

impl<'a> RestoreBatch<'a> {
    fn new(host: &'a mut SharedHost, staging: crate::published_images::PublishedImages) -> Self {
        Self {
            images: std::mem::replace(&mut host.published_images, staging),
            generated: std::mem::take(&mut host.generated),
            released: std::mem::take(&mut host.released_models),
            host,
        }
    }

    fn finish(
        self,
    ) -> (
        crate::published_images::PublishedImages,
        Vec<(ClientId, String, Vec<u8>)>,
    ) {
        (
            std::mem::take(&mut self.host.published_images),
            std::mem::take(&mut self.host.generated),
        )
    }
}

impl Drop for RestoreBatch<'_> {
    fn drop(&mut self) {
        std::mem::swap(&mut self.host.published_images, &mut self.images);
        std::mem::swap(&mut self.host.generated, &mut self.generated);
        std::mem::swap(&mut self.host.released_models, &mut self.released);
    }
}

struct RestoreResources<'a> {
    source: &'a mut SharedHost,
    engine: &'a mut crysirror_scene::EngineSystems,
    clock_ms: u64,
}
impl crysirror_core::service::FileSystem for RestoreResources<'_> {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("restore resource file read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::ReadOnly)
    }
}
impl HostServices for RestoreResources<'_> {
    fn begin_spectrum_graph(&mut self,client:ClientId,source:Option<crysirror_core::service::AudioResourceHandle>,position:u64,destination:crysirror_core::image_processing::ImageInput,spec:crysirror_core::service::SpectrumGraphSpec,state:crysirror_core::service::SpectrumGraphState)->crysirror_core::Result<crysirror_core::service::SpectrumGraphJob>{
        self.source.begin_spectrum_graph(client,source,position,destination,spec,state)
    }
    fn begin_audio_visual_samples(&mut self,client:ClientId,resource:crysirror_core::service::AudioResourceHandle,request:crysirror_core::service::AudioSampleRequest)->crysirror_core::Result<Box<dyn crysirror_core::service::AudioSampleQuery>>{
        self.source.begin_audio_visual_samples(client,resource,request)
    }

    fn mounted_media(&mut self, client: ClientId) -> crysirror_core::Result<crysirror_core::service::MountedMediaCatalog> {
        self.source.mounted_media(client)
    }

    fn now_ms(&self) -> u64 {
        self.clock_ms
    }
    fn begin_detached_layers_image(
        &mut self,
        client: ClientId,
        size: [u32; 2],
        order_exclusive: [i32; 2],
        commands: &[u8],
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        self.source.begin_detached_layers_image(client, size, order_exclusive, commands)
    }
    fn submit(
        &mut self,
        _: ClientId,
        _: &[crysirror_core::state::Command],
    ) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("restore scene mutation"))
    }
    fn upload_rgba(
        &mut self,
        c: ClientId,
        id: u32,
        w: u32,
        h: u32,
        b: &[u8],
    ) -> crysirror_core::Result<VfsPath> {
        self.source.upload_rgba(c, id, w, h, b)
    }
    fn upload_rgba_lease(
        &mut self, c: ClientId, id: u32, w: u32, h: u32, rgba: Arc<[u8]>,
    ) -> crysirror_core::Result<VfsPath> {
        self.source.upload_rgba_lease(c, id, w, h, rgba)
    }
    fn upload_model(&mut self, c: ClientId, id: u32, b: &[u8]) -> crysirror_core::Result<VfsPath> {
        self.source.upload_model(c, id, b)
    }
    fn release_model(&mut self, c: ClientId, p: &VfsPath) -> crysirror_core::Result<()> {
        self.source.release_model(c, p)
    }
    fn upload_hdr(&mut self, c: ClientId, id: u32, w: u32, h: u32, rgb: &[[f32; 3]]) -> crysirror_core::Result<VfsPath> {
        self.source.upload_hdr(c, id, w, h, rgb)
    }
    fn upload_model_image(&mut self, c: ClientId, encoded: &[u8], extension: &str) -> crysirror_core::Result<VfsPath> {
        self.source.upload_model_image(c, encoded, extension)
    }
    fn upload_encoded_image(
        &mut self,
        c: ClientId,
        id: u32,
        name: &str,
        b: &[u8],
    ) -> crysirror_core::Result<crysirror_core::service::UploadedImage> {
        self.source.upload_encoded_image(c, id, name, b)
    }
    fn submit_engine(
        &mut self,
        client: ClientId,
        schema: u32,
        data: &[u8],
    ) -> crysirror_core::Result<()> {
        use crysirror_scene::ui::UiCommand as U;
        if !self.source.clients.contains(&client) {
            return Err(Error::NotFound);
        }
        if schema != 1 {
            return Err(Error::Unsupported("restore engine batch schema"));
        }
        let batch: crysirror_scene::ServiceBatch =
            serde_json::from_slice(data).map_err(|e| Error::Io(e.to_string()))?;
        if !batch.input_routes.is_empty()
            || !batch.world.is_empty()
            || !batch.prepare_layers.is_empty()
            || !batch.layers.is_empty()
            || !batch.canvases.is_empty()
            || !batch.ui.iter().all(|command| {
                matches!(
                    command,
                    U::SetFullscreen { .. }
                        | U::DefineCursor { .. }
                        | U::SetCursor { .. }
                        | U::SetCursorVisible { .. }
                )
            })
        {
            return Err(Error::Unsupported(
                "restore resource batch contains scene mutation",
            ));
        }
        // Rebinding is staged with the decoded engine state. A later failure
        // cannot alter the running session's cursor/presentation preferences.
        self.engine
            .submit(client, &batch)
            .map_err(|e| Error::Io(e.to_string()))
    }
}
struct Session {
    name: String,
    id: ClientId,
    vm: Box<dyn VmAdapter>,
    yielded: VmYield,
}
pub struct Runtime {
    /// Derived CPU/GPU VFX state and worker completion, never device pointers.
    pub vfx: crate::vfx::VfxRuntime,
    /// Bounded instrumentation; derived state, never serialized into saves.
    pub profiler: crysirror_tasks::profile::Profiler,
    /// Persistent CPU simulation derived from saved World body/joint data.
    pub physics: crate::physics::Physics,
    pub project: Project,
    pub host: SharedHost,
    pub assets: Assets,
    pub restored: u64,
    audio_nonblocking: Option<bool>,
    audio_frame: Option<(u64, crysirror_audio::render_job::MixFrame)>,
    sessions: Vec<Session>,
    registry: AdapterRegistry,
    native_restores: native_restore::Coordinator,
    fingerprint: String,
    /// Decoders for world videos (visual state, rebuilt from the saved spec).
    videos: std::collections::HashMap<(u32, String), VideoPlayback>,
    /// Existing descriptors/decoders are unchanged for adapters that do
    /// not opt in. Retain failed subscribed names until explicit retirement.
    world_video_notices: std::collections::HashMap<(u32, String), WorldVideoProgress>,
    /// Serial of the transition whose generated mask is in its surface slot.
    transition_mask: Option<u64>,
    /// Loaded puppet rigs by (client, rig asset) (ADR 0029).
    puppet_rigs: std::collections::HashMap<(u32, String), Arc<crysirror_puppet::PuppetRig>>,
    /// Active generated-model leases held by queued/presented render snapshots.
    pub(crate) model_leases: crate::frame::ModelLeases,
}
#[derive(Clone, Copy, Default)]
struct WorldVideoProgress {
    slot: u32,
    first_picture: bool,
    terminal: bool,
    failed: bool,
}

/// Surface slot holding the generated Siglus pattern mask of a transition.
pub const TRANSITION_MASK_SLOT: u32 = 999;
struct VideoPlayback {
    asset: String,
    looping: bool,
    player: crysirror_video::Player,
    /// World playback time last applied to the player.
    synced_ms: u64,
    published: u64,
}
/// Decoder-side state of a world video.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoStatus {
    pub width: u32,
    pub height: u32,
    pub ended: bool,
    pub frames_presented: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VmSave {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    uploads: Vec<String>,
    name: String,
    engine: String,
    schema: u32,
    bytes: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientScene {
    client: u32,
    commands: Vec<Action>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServicesSave {
    clock_ms: u64,
    frame: u64,
    clients: Vec<ClientScene>,
    #[serde(default)]
    engine: Option<crysirror_scene::EngineSystems>,
}

/// Immutable owner-thread capture. Serialization and envelope encoding may run
/// on workers; original VM checkpoint semantics remain at the capture safepoint.
pub struct SnapshotCapture {
    identity: SaveIdentity,
    services: ServicesSave,
    machines: Vec<VmSave>,
}
impl SnapshotCapture {
    pub fn encode(self) -> Result<Vec<u8>> {
        core(
            SaveEnvelope {
                identity: self.identity,
                services: serde_json::to_vec(&self.services)?,
                vm: serde_json::to_vec(&self.machines)?,
            }
            .encode(SaveLimits::default()),
        )
    }
}
#[derive(Clone)]
struct ExpectedSession {
    name: String,
    engine: String,
    schema: u32,
    client: ClientId,
}
/// Captures identity and generation, never live VM/device references.
#[derive(Clone)]
pub struct RestorePlan {
    identity: SaveIdentity,
    generation: u64,
    sessions: Vec<ExpectedSession>,
    needs_engine: bool,
    canvas: [u32; 2],
    base: Option<crysirror_scene::Scene3d>,
}
/// Validated worker output, published by Runtime::commit_restore at a safepoint.
pub struct PreparedRestore {
    plan: RestorePlan,
    services: ServicesSave,
    machines: Vec<VmSave>,
    engine: crysirror_scene::EngineSystems,
    scene: SceneState,
}
impl RestorePlan {
    pub fn decode(self, bytes: &[u8]) -> Result<PreparedRestore> {
        let envelope = core(SaveEnvelope::decode(
            bytes,
            &self.identity,
            SaveLimits::default(),
        ))?;
        let mut services: ServicesSave = serde_json::from_slice(&envelope.services)?;
        let machines: Vec<VmSave> = serde_json::from_slice(&envelope.vm)?;
        ensure!(
            !self.needs_engine || services.engine.is_some(),
            "save missing engine systems state"
        );
        let engine = services.engine.take().unwrap_or_default();
        engine.validate()?;
        engine.validate_clients(&self.sessions.iter().map(|s| s.client.0).collect())?;
        engine.world.render_scene(self.base.as_ref())?;
        engine.frame(self.canvas)?;
        ensure!(
            services.clients.len() == self.sessions.len() && machines.len() == self.sessions.len(),
            "save session count"
        );
        let mut scene = SceneState::default();
        for ((expected, saved), visuals) in
            self.sessions.iter().zip(&machines).zip(&services.clients)
        {
            ensure!(
                saved.name == expected.name
                    && saved.engine == expected.engine
                    && saved.schema == expected.schema
                    && visuals.client == expected.client.0,
                "save session identity"
            );
            let (mut seen_visuals, mut seen_voices) = (BTreeSet::new(), BTreeSet::new());
            let mut commands = Vec::new();
            for action in &visuals.commands {
                match action {
                    Action::Sprite { id, .. } | Action::Text { id, .. } => {
                        ensure!(seen_visuals.insert(*id), "duplicate saved visual")
                    }
                    Action::Play { channel, .. } => {
                        ensure!(seen_voices.insert(*channel), "duplicate saved voice")
                    }
                    _ => bail!("save contains a non-state operation"),
                }
                commands.push(action.command()?.context("save command")?);
            }
            for chunk in commands.chunks(1024) {
                core(scene.apply_batch(expected.client, chunk, Limits::default()))?;
            }
        }
        Ok(PreparedRestore {
            plan: self,
            services,
            machines,
            engine,
            scene,
        })
    }
}

pub fn asset_root(project_path: &Path, project: &Project) -> Result<PathBuf> {
    let root = project_path
        .canonicalize()?
        .parent()
        .context("project parent")?
        .to_path_buf();
    let assets = root
        .join(&project.assets)
        .canonicalize()
        .context("asset directory missing")?;
    ensure!(
        assets.starts_with(&root) && assets.is_dir(),
        "asset directory escapes project root"
    );
    Ok(assets)
}
impl Runtime {
    /// Raises or lowers the resident published-image bytes (platform budget;
    /// the desktop default is 512 MiB and an embedded mobile host may raise
    /// it when a retail scene holds more, per docs/MEMORY_MANAGEMENT.md).
    pub fn set_published_image_budget(&mut self, bytes: usize) {
        self.host.published_images.set_budget(bytes);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &Path, writable: &Path) -> Result<Self> {
        Self::with_registry(
            Project::load(path)?,
            path,
            writable,
            AdapterRegistry::default(),
        )
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_registry(
        project: Project,
        path: &Path,
        writable: &Path,
        registry: AdapterRegistry,
    ) -> Result<Self> {
        let root = asset_root(path, &project)?;
        Self::with_asset_root(project, &root, writable, registry)
    }
    /// A project whose asset root the user chose explicitly (a game folder
    /// launched in place), instead of one relative to a project file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_asset_root(
        project: Project,
        root: &Path,
        writable: &Path,
        registry: AdapterRegistry,
    ) -> Result<Self> {
        let root = root.canonicalize().context("asset directory missing")?;
        ensure!(root.is_dir(), "asset root is not a directory");
        Self::with_stores(project, registry, |project| {
            let assets = Assets::new(&root)?;
            let mut fs = core(crate::vfs::DiskVfs::new(&root, writable))?;
            for (i, spec) in project.clients.iter().enumerate() {
                core(fs.register_with_assets(ClientId((i + 1) as u32), &spec.adapter, &spec.game, &spec.asset_prefix))?;
            }
            Ok((assets, fs.into()))
        })
    }
    /// Construct from an already mounted desktop filesystem and project asset
    /// capability. Initial mounts are visible to font/resource initialization;
    /// local save/cache storage and later archive mounts retain DiskVfs policy.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_disk_storage(
        project: Project,
        project_storage: Arc<dyn crysirror_core::service::ClientStorage>,
        fs: crate::vfs::DiskVfs,
        registry: AdapterRegistry,
    ) -> Result<Self> {
        Self::with_stores(project, registry, |_| Ok((Assets::from_storage(project_storage)?, fs.into())))
    }
    /// Construct with host-owned project/client capabilities. Each client root
    /// is already scoped; `asset_prefix` applies only to the project root view.
    pub fn with_storage(
        project: Project,
        project_storage: Arc<dyn crysirror_core::service::ClientStorage>,
        clients: BTreeMap<ClientId, Arc<dyn crysirror_core::service::ClientStorage>>,
        registry: AdapterRegistry,
    ) -> Result<Self> {
        Self::with_stores(project, registry, |_| Ok((Assets::from_storage(project_storage)?, RuntimeStorage::from_capabilities(clients))))
    }
    fn with_stores(
        project: Project,
        registry: AdapterRegistry,
        make_stores: impl FnOnce(&Project) -> Result<(Assets, RuntimeStorage)>,
    ) -> Result<Self> {
        project.validate()?;
        let capture_canvas = project.canvas;
        let mut sessions = Vec::new();
        let mut engine = crysirror_scene::EngineSystems::default();
        // Reject missing factories before creating writable state directories.
        for (i, spec) in project.clients.iter().enumerate() {
            let id = ClientId((i + 1) as u32);
            sessions.push(Session {
                name: spec.name.clone(),
                id,
                vm: registry.create(id, spec)?,
                yielded: VmYield::BudgetExhausted,
            });
            if let Some(systems) = &spec.systems {
                engine.install(id, systems)?;
            }
        }
        let (mut assets, fs) = make_stores(&project)?;
        let published_images = crate::published_images::PublishedImages::default();
        assets.published_images = published_images.clone();
        for (session, spec) in sessions.iter().zip(&project.clients) {
            assets.register(session.id, &spec.asset_prefix)?;
            assets.refresh_storage(session.id, core(fs.storage(session.id))?)?;
        }
        let mut text = crysirror_text::TextSystem::default();
        for (alias, path) in &project.fonts {
            let bytes = assets.read(path)?.to_vec();
            text.add_font(alias, bytes.clone())?;
            assets.text.add_font(alias, bytes)?;
        }
        assets.text.attach_dynamic_fonts(&text);
        let fonts = crate::font_resources::FontResources::new(
            text.clone(),
            assets.io_tasks(),
            assets.cpu_tasks(),
        );
        let clients = sessions.iter().map(|s| s.id).collect();
        let fingerprint = project.fingerprint()?;
        Ok(Self {
            physics: Default::default(),
            vfx: Default::default(),
            project,
            host: SharedHost {
                host_information: crysirror_core::service::HostInformation {
                    os_name: std::env::consts::OS.into(),
                    architecture: std::env::consts::ARCH.into(),
                    logical_cpu_count: std::thread::available_parallelism().ok()
                        .and_then(|n| u32::try_from(n.get()).ok()),
                    locale: ["LC_ALL", "LC_MESSAGES", "LANG"]
                        .iter()
                        .filter_map(|k| std::env::var(k).ok())
                        .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
                        .map(|v| v.split(['.', '@']).next().unwrap_or("").replace('_', "-")),
                },
                desktop_provider:None,
                mounted_media: BTreeMap::new(),
                logs: Default::default(),
                native_restore_requests: native_restore::Requests::new()?,
                text_input: crate::text_input::TextInputBroker::default(),
                host_tasks: assets.io_tasks(),
                loopback_ports: BTreeMap::new(),
                http_origins: BTreeMap::new(),
                audio_capture: BTreeMap::new(),
                published_images,
                audio_loop_catalog: Default::default(),
                keyboard_locks: Default::default(),
                mesh_frame_history: None,
                program_device: None,
                image_tasks: assets.cpu_tasks(),
                image_memory: assets.image_memory(),
                image_preparation: assets.image_preparation(),
                pattern_owner: Arc::new(()),
                scene_checkpoint_epochs: BTreeMap::new(),
                canvas_images: crate::canvas_images::Broker::new(assets.store_id()),
                capture_canvas,
                pending_canvas_size: None,
                native_game_window: false,
                pending_asset_mounts: BTreeSet::new(),
                vfx_image_dependencies: BTreeSet::new(),
                display: None,
                window_focused: None,
                window_minimized: None,
                window_maximized: None,
                window_fullscreen: None,
                window_geometry: None,
                presentation_fps: None,
                presentation_clock_ms: None,
                task_driven_presentation: false,
                pointer_observation: Default::default(),
                pointer_activity: None,
                input_observation: None,
                rumble: BTreeMap::new(),
                pending_input_sources:None,
                input_sources:None,
                input_revision: 0,
                platform_integration_provider: None,
                vfx_sequences: BTreeMap::new(),
                scene: SceneState::default(),
                engine,
                fs,
                clock_ms: 0,
                clients,
                trace: VecDeque::new(),
                generated: Vec::new(),
                released_models: Vec::new(),
                surfaces: Vec::new(),
                pcm: BTreeMap::new(),
                channel_audio: Default::default(),
                audio_replacement_owner: Arc::new(()),
                media: Default::default(),
                fonts,
                text,
                translation: None,
                decoders: assets.decoders.clone(),
                image_dimensions: BTreeMap::new(),
            },
            profiler: assets.profiler.clone(),
            assets,
            restored: 0,
            audio_nonblocking: None,
            audio_frame: None,
            sessions,
            registry,
            native_restores: native_restore::Coordinator::new()?,
            fingerprint,
            videos: Default::default(),
            world_video_notices: Default::default(),
            transition_mask: None,
            puppet_rigs: Default::default(),
            model_leases: Default::default(),
        })
    }
    fn world_video_subscriber(&mut self, client: u32, name: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id.0 == client)
            .filter(|s| s.yielded != VmYield::Halted
                && !self.native_restores.active(s.id)
                && !self.host.native_restore_requests.active(s.id)
                && s.vm.observes_world_video(name))
    }

    fn publish_world_video_notice(&mut self, client: u32, name: &str, notice: crysirror_core::vm::WorldVideoNotice) -> Result<()> {
        if let Some(s) = self.world_video_subscriber(client, name) {
            let context = format!("VM {} video {name} {notice:?}", s.name);
            core(s.vm.world_video_notice(name, notice)).context(context)?;
        }
        Ok(())
    }

    /// Decode every world video up to its saved time and publish the frame
    /// to its client's surface slot (ADR 0020).
    fn sync_videos(&mut self) -> Result<()> {
        let specs: Vec<(u32, String, crysirror_scene::world::VideoSpec)> = self
            .host
            .engine
            .world
            .videos()
            .map(|(c, n, v)| (c, n.to_owned(), v.clone()))
            .collect();
        use crysirror_core::vm::WorldVideoNotice as Notice;
        self.videos
            .retain(|k, _| specs.iter().any(|(c, n, _)| *c == k.0 && *n == k.1));
        let retired: Vec<_> = self.world_video_notices.keys()
            .filter(|k| !specs.iter().any(|(c, n, _)| *c == k.0 && *n == k.1)).cloned().collect();
        for (client, name) in retired {
            if let Some(progress) = self.world_video_notices.remove(&(client, name.clone())) {
                self.assets.remove_surface(ClientId(client), progress.slot);
                self.publish_world_video_notice(client, &name, Notice::Retired)?;
            }
        }
        for (client, name, spec) in specs {
            let key = (client, name.clone());
            let subscriber = self.world_video_subscriber(client, &name);
            let mpeg_reader = subscriber.as_ref().is_some_and(|s| s.vm.streams_world_mpeg(&name));
            let observed = subscriber.is_some();
            if observed {
                if self.world_video_notices.entry(key.clone()).or_insert_with(|| WorldVideoProgress {
                    slot: spec.slot, ..Default::default()
                }).failed {
                    continue;
                }
            }
            let stale = self.videos.get(&key).map_or(true, |p| {
                p.asset != spec.asset || p.looping != spec.looping || spec.time_ms < p.synced_ms
            });
            if stale {
                if observed && self.videos.contains_key(&key) {
                    self.videos.remove(&key);
                    self.world_video_notices.get_mut(&key).expect("observed").failed = true;
                    self.publish_world_video_notice(client, &name, Notice::DecoderFailed(
                        "subscribed video request mutated or rewound; allocate a new request name".into()
                    ))?;
                    continue;
                }
                // Videos are decoded by one playback and can exceed the
                // asset cache budget (Uncharted 2's 352 MB movies).
                let opening = (|| -> Result<_> {
                    let stream = if mpeg_reader {
                        let path = VfsPath::new(crysirror_core::path::Mount::Asset, &spec.asset).map_err(|e| anyhow::anyhow!("{e}"))?;
                        let storage = core(self.host.fs.storage(ClientId(client)))?;
                        let source = core(storage.open_asset(&path))?;
                        crysirror_video::open_mpeg_seekable(crysirror_resource::AssetIo::new(source)?)
                    } else {
                        let bytes = self.assets.read_uncached_for(ClientId(client), &spec.asset)?;
                        crysirror_video::open(bytes.to_vec())
                    }.with_context(|| format!("video {name}: {}", spec.asset))?;
                    crysirror_video::Player::new(stream, spec.looping)
                })();
                let player = match opening {
                    Ok(player) => player,
                    Err(error) if observed => {
                        self.videos.remove(&key);
                        self.world_video_notices.get_mut(&key).expect("observed").failed = true;
                        self.publish_world_video_notice(client, &name, Notice::DecoderFailed(format!("{error:#}")))?;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                self.videos.insert(
                    key.clone(),
                    VideoPlayback {
                        asset: spec.asset.clone(),
                        looping: spec.looping,
                        player,
                        synced_ms: 0,
                        published: 0,
                    },
                );
            }
            let p = self.videos.get_mut(&key).expect("video inserted above");
            if let Err(error) = p.player.advance((spec.time_ms - p.synced_ms) as f64) {
                if !observed {
                    return Err(error);
                }
                self.videos.remove(&key);
                self.world_video_notices.get_mut(&key).expect("observed").failed = true;
                self.publish_world_video_notice(client, &name, Notice::DecoderFailed(format!("{error:#}")))?;
                continue;
            }
            p.synced_ms = spec.time_ms;
            let mut first_picture = false;
            if p.player.revision != p.published {
                if let Some(f) = p.player.frame() {
                    self.assets.put_surface(
                        ClientId(client),
                        spec.slot,
                        f.width,
                        f.height,
                        f.rgba.clone(),
                    )?;
                    first_picture = true;
                    // Frame-addressed overlays must see this exact picture,
                    // not the VM's preceding tick or a nominal FPS.
                    if let Some(index) = p.player.frame_index()
                        && let Some(s) = self.sessions.iter_mut().find(|s| s.id.0 == client)
                        && s.yielded != VmYield::Halted
                        && !self.native_restores.active(s.id)
                        && !self.host.native_restore_requests.active(s.id)
                    {
                        core(s.vm.video_frame_published(&mut self.host, &name, index))
                            .with_context(|| format!("VM {} video {name} frame {index}", s.name))?;
                    }
                }
                p.published = p.player.revision;
            }
            if observed {
                let ended = !spec.looping && p.player.ended();
                let progress = self.world_video_notices.get_mut(&key).expect("observed");
                let send_first = first_picture && !progress.first_picture;
                let send_end = ended && !progress.terminal;
                progress.first_picture |= first_picture;
                progress.terminal |= ended;
                if send_first {
                    self.publish_world_video_notice(client, &name, Notice::FirstPicture)?;
                }
                if send_end {
                    self.publish_world_video_notice(client, &name, Notice::DecoderEof)?;
                }
            }
        }
        Ok(())
    }
    pub fn video_status(&self, client: ClientId, name: &str) -> Option<VideoStatus> {
        let p = self.videos.get(&(client.0, name.to_owned()))?;
        let info = p.player.info();
        Some(VideoStatus {
            width: info.width,
            height: info.height,
            ended: p.player.ended(),
            frames_presented: p.player.revision,
        })
    }
    /// Audio may migrate independently of native image/scenario loading.
    /// Without an override, explicit offline/test hosts inherit Assets mode.
    pub fn audio_is_nonblocking(&self) -> bool {
        self.audio_nonblocking
            .unwrap_or_else(|| self.assets.is_nonblocking())
    }
    /// Host execution policy, never project/VM save data. Desktop enables this
    /// before script initialization and native VM execution.
    pub fn set_audio_nonblocking(&mut self, enabled: bool) {
        self.audio_nonblocking = Some(enabled);
        self.host
            .channel_audio
            .configure_preparation(self.assets.io_tasks(), enabled);
    }
    /// Bind a table to the unique client whose adapter and resource fingerprint match.
    pub fn mount_translation(&mut self, table: crate::translation::Table) -> Result<()> {
        let mut matches = self.sessions.iter().filter(|session| session.vm.engine_id() == table.engine());
        let session = matches.next()
            .with_context(|| format!("translation engine {} has no client", table.engine()))?;
        ensure!(matches.next().is_none(), "ambiguous translation client for {}", table.engine());
        table.verify(self.host.fs.storage(session.id)?.as_ref())?;
        self.host.translation = Some(crate::translation::Override::new(session.id, table));
        Ok(())
    }
    /// Load and mount `pc2android-l10n.tsv`. A malformed table fails by name
    /// before any VM starts; the caller must not fall back to the raw text.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn install_translation_override(&mut self, path: &Path) -> Result<()> {
        self.mount_translation(crate::translation::Table::load(path)?)
    }
    /// Override counters for the host `Status.translation`; `None` when no
    /// table is mounted.
    pub fn translation_status(&self) -> Option<crate::translation::Status> {
        self.host
            .translation
            .as_ref()
            .map(crate::translation::Override::status)
    }
    /// True while a standalone native/media audio frame awaits worker completion.
    pub fn audio_frame_pending(&self) -> bool {
        self.audio_frame.is_some()
    }
    /// Poll without advancing VM/world/input clocks or waiting for a worker.
    pub fn poll_audio_frame(&mut self) -> Result<bool> {
        let Some((epoch, mut frame)) = self.audio_frame.take() else {
            return Ok(true);
        };
        if epoch != self.restored {
            frame.cancel(&mut [&mut self.host.channel_audio.mixer]);
            return Ok(true);
        }
        match frame.poll(&mut [&mut self.host.channel_audio.mixer]) {
            Ok(Some(pcm)) => {
                self.host.channel_audio.publish_output(pcm)?;
                Ok(true)
            }
            Ok(None) => {
                self.audio_frame = Some((epoch, frame));
                Ok(false)
            }
            Err(e) => {
                frame.cancel(&mut [&mut self.host.channel_audio.mixer]);
                Err(e)
            }
        }
    }
    pub fn begin_tick(&mut self, delta_ms: u64, input: InputFrame) -> Result<()> {
        ensure!(
            self.audio_frame.is_none(),
            "collect the previous audio frame before beginning another tick"
        );
        ensure!(
            delta_ms <= 2000,
            "asynchronous audio tick exceeds two seconds"
        );
        self.tick_control(delta_ms, input)?;
        let count = self.host.channel_audio.prepare_render(delta_ms)?;
        let extra = self.host.take_pcm_output();
        self.audio_frame = Some((
            self.restored,
            crysirror_audio::render_job::MixFrame::new(
                self.assets.cpu_tasks(),
                vec![count],
                extra,
            )?,
        ));
        self.poll_audio_frame()?;
        Ok(())
    }
    /// Advance owner-controlled simulation once, leaving final audio DSP for an
    /// external worker coordinator. Caller must collect that audio dependency.
    pub fn tick_control(&mut self, delta_ms: u64, input: InputFrame) -> Result<()> {
        self.tick_inner(delta_ms, input, false)
    }
    pub fn tick(&mut self, delta_ms: u64, input: InputFrame) -> Result<()> {
        self.tick_inner(delta_ms, input, true)
    }
    /// One nonblocking boot-dependency poll. Unlike tick, this does not advance
    /// clocks, input, world simulation or already-started peer VMs.
    pub fn poll_vm_preparations(&mut self) -> Result<bool> {
        self.poll_original_save_restore_requests()?;
        self.native_restores.retire_unused_fonts(&self.host);
        self.host.decoders = self.assets.decoders.clone();
        self.host.fonts.advance()?;
        for session in &mut self.sessions {
            if !self.native_restores.active(session.id)
                && !self.host.native_restore_requests.active(session.id)
                && session.vm.preparation_pending() {
                session.yielded =
                    core(session.vm.step(&mut self.host, InputFrame::default(), 1024))
                        .with_context(|| format!("VM {} preparation", session.name))?;
            }
        }
        let native_requests = self.poll_original_save_restore_requests()?;
        Ok(native_requests || self
            .sessions
            .iter()
            .any(|session| session.vm.preparation_pending()))
    }
    pub fn native_monitor_boot_requested(&self) -> bool {
        matches!(self.sessions.as_slice(), [session] if session.vm.native_monitor_boot_requested())
    }

    /// Install a real game-window capability, never for a virtual presenter.
    /// The active native window owner calls this before starting the script.
    pub fn admit_native_game_window(&mut self) {
        self.host.native_game_window = true;
    }

    /// The live native desktop owns the window cadence only for a sole client.
    pub fn enable_task_driven_presentation(&mut self) {
        self.host.task_driven_presentation = self.sessions.len() == 1;
    }

    pub fn frame_schedule(&self) -> Option<crysirror_core::vm::FrameSchedule> {
        let [session] = self.sessions.as_slice() else { return None };
        if !self.host.task_driven_presentation || session.yielded == VmYield::Halted {
            return None;
        }
        let schedule = session.vm.frame_schedule()?;
        if self.presentation_pending() || self.native_restores.active(session.id) {
            return None;
        }
        Some(schedule)
    }

    /// Keep displaying the last complete frame while a native callback awaits
    /// resources. This does not block internal image/canvas preparation.
    pub fn presentation_pending(&self) -> bool {
        self.host.native_restore_requests.any_active() || self.sessions
            .iter()
            .any(|session| session.vm.presentation_pending())
    }
    fn tick_inner(&mut self, delta_ms: u64, input: InputFrame, render_audio: bool) -> Result<()> {
        self.drain_asset_mounts()?;
        ensure!(
            self.audio_frame.is_none() && !self.host.channel_audio.mixer.is_rendering(),
            "audio frame pending before runtime tick"
        );
        self.poll_original_save_restore_requests()?;

        let profile_frame = self.profiler.begin_frame();
        let _tick_span = self.profiler.span(profile_frame, "runtime.tick");
        self.host.fonts.advance()?;
        {
            let _span = self.profiler.span(profile_frame, "assets.poll");
            self.assets.poll_tasks();
            self.assets.collect_unused();
        }
        // PCM is frame output, like the current render product. A headless
        // caller may leave it unread; never replay it during a later frame.
        self.host.pcm.clear();
        let clock = self
            .host
            .clock_ms
            .checked_add(delta_ms)
            .context("clock overflow")?;
        let input_revision = self
            .host
            .input_revision
            .checked_add(1)
            .context("input observation revision overflow")?;
        self.host.engine.ui.pointer_window_focused = self.host.window_focused;
        self.prepare_text_editor()?;
        let consumed = {
            let _span = self.profiler.span(profile_frame, "world.physics_ui");
            let physics = &mut self.physics;
            let SharedHost { engine, fs, .. } = &mut self.host;
            match engine.tick_with(delta_ms, input, self.project.canvas, |world, dt| {
                physics.step(world, fs, dt)
            }) {
                Ok(consumed) => consumed,
                Err(error) => {
                    physics.invalidate();
                    return Err(error);
                }
            }
        };
        self.host.clock_ms = clock;
        self.host.input_revision = input_revision;
        let observation = self.host.engine.input_routes.observation_frame(input);
        let ui_owns_input = self.host.engine.input_routes.ui_owns_input();
        self.host.rumble.clear();
        self.host.input_sources=self.host.pending_input_sources.take().map(|sources|crysirror_core::service::InputSourcesObservation{client:ClientId(0),revision:input_revision,time_ms:clock,sources});
        self.host.input_observation = Some(crysirror_core::service::InputObservation {
            client: ClientId(0),
            revision: input_revision,
            time_ms: clock,
            buttons_down: observation.buttons_down,
            buttons_pressed: observation.buttons_pressed,
            pointer: if ui_owns_input { None } else { self.host.pointer_observation.position },
            pointer_inside: if ui_owns_input { None } else { self.host.pointer_observation.inside },
            focused: self.host.window_focused,
        });
        let mut input = input;
        if let Some([x, y]) = self.host.engine.ui.pointer_override() {
            input.pointer_x = x;
            input.pointer_y = y;
        }
        let input = if consumed {
            InputFrame {
                buttons_down: 0,
                buttons_pressed: 0,
                ..input
            }
        } else {
            input
        };
        self.host.decoders = self.assets.decoders.clone();
        self.host
            .channel_audio
            .configure_preparation(self.assets.io_tasks(), self.audio_is_nonblocking());
        self.host.channel_audio.poll_preparations()?;
        let vm_span = self.profiler.span(profile_frame, "vm.step");
        self.host.vfx_image_dependencies.clear();
        self.vfx.visit_image_dependencies(&mut |client, path| {
            if path.starts_with("__image_resource/") {
                self.host
                    .vfx_image_dependencies
                    .insert((client, path.to_owned()));
            }
        });
        for s in &mut self.sessions {
            if s.yielded == VmYield::Halted || self.native_restores.active(s.id)
                || self.host.native_restore_requests.active(s.id) {
                continue;
            }
            let budget = s.vm.instruction_budget().clamp(1, 100_000);
            s.yielded = self.profiler.scope(profile_frame, || {
                core(s.vm.step(&mut self.host, input, budget))
                    .with_context(|| format!("VM {}", s.name))
            })?;
        }
        if let Some(size) = self.host.pending_canvas_size.take() {
            self.project.canvas = size;
        }
        drop(vm_span);
        self.prepare_text_editor()?;
        self.poll_original_save_restore_requests()?;
        self.native_restores.retire_unused_fonts(&self.host);
        let _outputs = self.profiler.span(profile_frame, "media.publish_audio");
        for (client, path, bytes) in std::mem::take(&mut self.host.generated) {
            self.assets.register_generated(client, &path, bytes)?;
        }
        self.assets.purge_unreferenced_model_images();
        // Released generated models leave the cache once neither the live world
        // nor any queued/presented RenderSnapshot still references them.
        let mut deferred = Vec::new();
        for (client, path) in std::mem::take(&mut self.host.released_models) {
            let env_used = self
                .host
                .engine
                .world
                .view
                .environment
                .as_ref()
                .is_some_and(|(owner, env)| {
                    *owner == client.0 && env.hdr.as_deref() == Some(path.as_str())
                });
            let used = env_used
                || self.model_leases.is_leased(client, &path)
                || self.host.engine.world.entities(client).iter().any(|(_, _, spec)| {
                    matches!(&spec.geometry, Some(crysirror_scene::Geometry::Scene { asset }) | Some(crysirror_scene::Geometry::Model { asset, .. }) if *asset == path)
                });
            if used {
                deferred.push((client, path));
            } else {
                self.assets.release_generated(client, &path)?;
            }
        }
        self.host.released_models = deferred;
        for (client, slot, surface) in std::mem::take(&mut self.host.surfaces) {
            match surface {
                Some((w, h, rgba)) => {
                    self.assets.put_surface(client, slot, w, h, rgba)?;
                }
                None => {
                    self.assets.remove_surface(client, slot);
                }
            }
        }
        let audio = &self.host.channel_audio;
        let media = self.host.media.tick_with_audio(self.host.clock_ms, |client, channel| {
            Ok(audio.playback_info(client.0, channel)?.filter(|p| p.source_playing)
                .map(|p| p.position_frames.saturating_mul(1000) / u64::from(p.source_rate.max(1))))
        })?;
        for update in media.frames {
            self.assets.put_surface(
                update.client,
                0x7100_0000 + update.id,
                update.frame.width,
                update.frame.height,
                update.frame.rgba,
            )?;
        }
        for update in media.audio {
            self.host
                .channel_audio
                .submit(update.client.0, update.request)?;
        }
        self.sync_videos()?;
        self.tick_puppets(delta_ms)?;
        if render_audio {
            self.host.channel_audio.render(delta_ms)?;
        }
        {
            let _span = self.profiler.span(profile_frame, "vfx.poll_schedule");
            self.vfx.update(
                &self.host.engine.world,
                self.host.clock_ms,
                &self.assets.cpu_tasks(),
            )?;
            self.vfx.publish_screen(&mut self.host.engine.layers)?;
            self.host.vfx_sequences = self.vfx.sequence_receipts(&self.host.engine.world)?;
        }
        self.host.vfx_image_dependencies.clear();
        self.vfx.visit_image_dependencies(&mut |client, path| {
            if path.starts_with("__image_resource/") {
                self.host
                    .vfx_image_dependencies
                    .insert((client, path.to_owned()));
            }
        });
        core(self.host.collect_retired_images())?;
        self.host.engine.layers.commit_frame_order()?;
        core(self.host.scene.advance_frame())?;
        Ok(())
    }
    /// Loads a puppet rig from the client's assets (cached).
    pub fn puppet_rig(
        &mut self,
        client: ClientId,
        asset: &str,
    ) -> Result<Arc<crysirror_puppet::PuppetRig>> {
        let key = (client.0, asset.to_owned());
        if let Some(r) = self.puppet_rigs.get(&key) {
            return Ok(r.clone());
        }
        let bytes = self.assets.read_for(client, asset)?;
        let rig = Arc::new(
            crysirror_puppet::PuppetRig::from_json(&bytes)
                .with_context(|| format!("puppet rig {asset}"))?,
        );
        self.puppet_rigs.insert(key, rig.clone());
        Ok(rig)
    }
    /// Applies pending puppet commands, advances every puppet layer and
    /// publishes its meshes (ADR 0029). Texture paths become client asset
    /// paths relative to the rig file.
    /// Re-synchronizes the renderer's asset storage for every client whose
    /// provider mount landed since the last tick.
    fn drain_asset_mounts(&mut self) -> Result<()> {
        let pending: Vec<ClientId> = self.host.pending_asset_mounts.iter().copied().collect();
        for client in pending {
            let storage = core(self.host.fs.storage(client))?;
            self.assets.refresh_storage(client, storage)?;
            self.physics.invalidate_client(client.0);
            self.host.pending_asset_mounts.remove(&client);
        }
        Ok(())
    }

    fn tick_puppets(&mut self, delta_ms: u64) -> Result<()> {
        for (client, id, asset) in self.host.engine.layers.puppet_layers() {
            let rig = self.puppet_rig(ClientId(client), &asset)?;
            let slot = self
                .host
                .engine
                .layers
                .puppet_slot(client, id)
                .context("puppet slot")?
                .clone();
            let mut p = match slot.state {
                Some(s) => crysirror_puppet::Puppet::with_state(rig.clone(), s)?,
                None => crysirror_puppet::Puppet::new(rig.clone())?,
            };
            for c in &slot.pending {
                use crysirror_scene::layer::PuppetCommand as C;
                match c {
                    C::SetParameter {
                        parameter,
                        value,
                        duration_ms,
                    } => p.set_parameter(parameter, *value, *duration_ms),
                    C::ReleaseParameter { parameter } => p.release_parameter(parameter),
                    C::Play {
                        motion,
                        looping,
                        weight,
                    } => p.play(motion, *looping, *weight),
                    C::Stop { motion } => p.stop(motion),
                }
                .with_context(|| format!("puppet layer {id} ({asset})"))?;
            }
            p.advance(delta_ms as f32)?;
            let mut frame = p.frame();
            let dir = asset.rsplit_once('/').map_or("", |(d, _)| d);
            for t in &mut frame.textures {
                if !dir.is_empty() {
                    *t = format!("{dir}/{t}");
                }
            }
            self.host
                .engine
                .layers
                .set_puppet(client, id, p.state().clone(), Arc::new(frame))?;
        }
        Ok(())
    }
    /// Resolve a project client name to its scoped id.
    pub fn client_id(&self, name: &str) -> Result<ClientId> {
        self.sessions
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.id)
            .with_context(|| format!("unknown client '{name}'"))
    }
    /// Overlay a read-only provider in one client's asset namespace (ADR 0006).
    /// Native VMs read through HostServices, so they observe the mount without
    /// any change to their own path/archive semantics.
    pub fn mount_provider(
        &mut self,
        client: ClientId,
        mount_point: &str,
        provider: Arc<dyn crysirror_core::vfs::VfsProvider>,
    ) -> Result<()> {
        core(self.host.fs.mount_provider(client, mount_point, provider))?;
        self.assets
            .refresh_storage(client, core(self.host.fs.storage(client))?)?;
        self.physics.invalidate_client(client.0);
        Ok(())
    }
    /// Mount archive/embedded assets below existing overlays and loose files.
    pub fn mount_fallback_provider(
        &mut self,
        client: ClientId,
        mount_point: &str,
        provider: Arc<dyn crysirror_core::vfs::VfsProvider>,
    ) -> Result<()> {
        core(
            self.host
                .fs
                .mount_fallback_provider(client, mount_point, provider),
        )?;
        self.assets
            .refresh_storage(client, core(self.host.fs.storage(client))?)?;
        self.physics.invalidate_client(client.0);
        Ok(())
    }
    /// Overlay known loose files ahead of existing mounts with zero disk probing
    /// for non-member paths.
    pub fn mount_loose_files(
        &mut self,
        client: ClientId,
        files: impl IntoIterator<Item = String>,
    ) -> Result<()> {
        core(self.host.fs.mount_loose_files(client, files))?;
        self.assets
            .refresh_storage(client, core(self.host.fs.storage(client))?)?;
        self.physics.invalidate_client(client.0);
        Ok(())
    }
    pub fn all_halted(&self) -> bool {
        !self.native_restores.any_active() && !self.host.native_restore_requests.any_active()
            && self.sessions.iter().all(|s| s.yielded == VmYield::Halted)
    }
    /// Every VM session (at least one) has halted: the games are done.
    pub fn vm_sessions_halted(&self) -> bool {
        !self.sessions.is_empty() && self.all_halted()
    }
    /// Forward a user close request to the running VM sessions. `true` when
    /// some game handles it (it halts once it agrees); `false` when the host
    /// should close now.
    pub fn request_close(&mut self) -> bool {
        self.native_restores.cancel_all();
        self.host.native_restore_requests.invalidate();
        let mut handled = false;
        for s in &mut self.sessions {
            if s.yielded != VmYield::Halted {
                handled |= s.vm.request_close();
            }
        }
        handled
    }
    fn prepare_text_editor(&mut self) -> Result<()> {
        let text = &self.host.text;
        self.host.engine.ui.prepare_text_editor(|owner, alias| {
            let view = text.for_client(ClientId(owner));
            view.font_digest(alias).ok().map(|_| view)
        })
    }
    /// Dispatch an editing key after measuring any text committed since the last frame.
    pub fn focused_editor_key(&mut self, key: u64, modifiers: u64) -> Result<bool> {
        self.prepare_text_editor()?;
        Ok(self.host.engine.ui.focused_editor_key(key, modifiers))
    }
    pub fn now_ms(&self) -> u64 {
        self.host.clock_ms
    }
    pub fn inspect(&self) -> serde_json::Value {
        serde_json::json!({"name":self.project.name,"frame":self.host.scene.frame(),"time_ms":self.host.clock_ms,
            "native_restore":self.native_restores.inspect(),
            "native_restore_requests":self.host.native_restore_requests.inspect(),
            "published_images":self.host.published_images.inspect(),
            "visuals":self.host.scene.visuals().len(),"voices":self.host.scene.voices().len(),
            "profile":self.profiler.snapshot(),"tasks":self.assets.tasks_inspect(),"channel_audio":self.host.channel_audio.mixer.stats(),"audio_nonblocking":self.audio_is_nonblocking(),"media":self.host.media.inspect(),"vfx":self.vfx.inspect(None),
            "engine":serde_json::to_value(&self.host.engine).unwrap_or_else(|e|serde_json::json!({"unavailable":e.to_string()})),
            "adapters":self.registry.names(),"sessions":self.sessions.iter().map(|s|serde_json::json!({
                "name":s.name,"client":s.id.0,"engine":s.vm.engine_id(),"yield":format!("{:?}",s.yielded),"native":serde_json::from_slice::<serde_json::Value>(&s.vm.diagnostics()).ok()
            })).collect::<Vec<_>>()})
    }
    fn identity(&self) -> SaveIdentity {
        SaveIdentity {
            engine: "crysirror".into(),
            game: self.project.name.clone(),
            content_revision: self.fingerprint.clone(),
            vm_schema: 1,
            services_schema: if self
                .project
                .clients
                .iter()
                .any(|c| c.systems.is_some() || c.adapter == "siglus")
            {
                2
            } else {
                1
            },
        }
    }
    fn snapshot_uploads(&self) -> Result<BTreeSet<(ClientId, String)>> {
        let mut declared = BTreeSet::new();
        for session in &self.sessions {
            session.vm.visit_snapshot_uploads(&mut |path| {
                declared.insert((session.id, path.to_owned()));
            });
        }
        core(self.host.published_images.check_snapshot_uploads(&declared))?;
        Ok(declared)
    }
    pub fn capture_snapshot(&self) -> Result<SnapshotCapture> {
        ensure!(
            !self.native_restores.any_active() && !self.host.native_restore_requests.any_active(),
            "original restore preparation cannot be snapshotted"
        );
        ensure!(
            !self.host.channel_audio.has_release_state(),
            "engine audio release snapshot requires worker/decoder reconstruction support"
        );
        ensure!(
            !self.host.channel_audio.mixer.has_gain_envelopes(),
            "stepped audio envelope snapshot requires source/clock reconstruction"
        );
        ensure!(
            !self.host.audio_loop_catalog.has_resources(),
            "audio loop catalog requires resource reconstruction"
        );
        let declared = self.snapshot_uploads()?;
        ensure!(
            !self.host.fonts.has_resources() && !self.native_restores.has_font_leases(),
            "engine dynamic font snapshot requires resource reconstruction support"
        );
        ensure!(
            !self.vfx.has_sequence_state(&self.host.engine.world),
            "engine VFX sequence snapshot requires completed worker-state reconstruction support"
        );
        ensure!(
            !self.vfx.has_screen_state(&self.host.engine.world),
            "engine screen-sprite VFX snapshot requires producer/resource reconstruction support"
        );
        ensure!(
            !self.host.media.has_resources(),
            "engine media snapshot requires resource reconstruction support (including retained EOF frames)"
        );
        let mut clients = Vec::new();
        let mut machines = Vec::new();
        for s in &self.sessions {
            let mut commands: Vec<Action> = self
                .host
                .scene
                .visuals()
                .iter()
                .filter(|(id, _)| id.client == s.id)
                .map(|(id, node)| Action::from_visual(id.local, node))
                .collect();
            for (id, v) in self
                .host
                .scene
                .voices()
                .iter()
                .filter(|(id, _)| id.client == s.id)
            {
                commands.push(Action::Play {
                    channel: id.local,
                    asset: v.asset.relative().into(),
                    looping: v.looping,
                    gain_milli: v.gain_milli,
                });
            }
            clients.push(ClientScene {
                client: s.id.0,
                commands,
            });
            machines.push(VmSave {
                uploads: declared
                    .iter()
                    .filter(|(id, _)| *id == s.id)
                    .map(|(_, path)| path.clone())
                    .collect(),
                name: s.name.clone(),
                engine: s.vm.engine_id().into(),
                schema: s.vm.snapshot_schema(),
                bytes: core(s.vm.snapshot())?,
            });
        }
        Ok(SnapshotCapture {
            identity: self.identity(),
            services: ServicesSave {
                clock_ms: self.host.clock_ms,
                frame: self.host.scene.frame(),
                clients,
                engine: Some(self.host.engine.clone()),
            },
            machines,
        })
    }
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.capture_snapshot()?.encode()
    }
    pub fn restore_plan(&self) -> RestorePlan {
        RestorePlan {
            identity: self.identity(),
            generation: self.restored,
            sessions: self
                .sessions
                .iter()
                .map(|s| ExpectedSession {
                    name: s.name.clone(),
                    engine: s.vm.engine_id().into(),
                    schema: s.vm.snapshot_schema(),
                    client: s.id,
                })
                .collect(),
            needs_engine: self
                .project
                .clients
                .iter()
                .any(|c| c.systems.is_some() || c.adapter == "siglus"),
            canvas: self.project.canvas,
            base: self.project.scene3d.clone(),
        }
    }
    /// All VMs and service commands are reconstructed before any live state swap.
    /// Audio restarts at sample zero. GPU/audio handles are deliberately not saved.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let prepared = self.restore_plan().decode(bytes)?;
        self.commit_restore(prepared)
    }
    pub fn commit_restore(&mut self, prepared: PreparedRestore) -> Result<()> {
        ensure!(
            !self.host.channel_audio.has_release_state(),
            "engine audio release restore requires worker/decoder reconstruction support"
        );
        ensure!(
            !self.host.audio_loop_catalog.has_resources(),
            "audio loop catalog requires resource reconstruction"
        );
        self.snapshot_uploads()?;
        ensure!(
            !self.host.fonts.has_resources() && !self.native_restores.has_font_leases(),
            "engine dynamic font restore requires resource reconstruction support"
        );
        ensure!(
            self.restored == prepared.plan.generation && self.identity() == prepared.plan.identity,
            "obsolete prepared restore generation/identity"
        );
        ensure!(
            self.sessions.len() == prepared.plan.sessions.len(),
            "restore session count changed"
        );
        let PreparedRestore {
            services,
            machines,
            mut engine,
            mut scene,
            plan,
        } = prepared;
        let mut staged_sessions = Vec::new();
        for (((old, spec), saved), expected) in self
            .sessions
            .iter()
            .zip(&self.project.clients)
            .zip(&machines)
            .zip(&plan.sessions)
        {
            ensure!(
                old.id == expected.client
                    && old.name == expected.name
                    && old.vm.engine_id() == expected.engine
                    && old.vm.snapshot_schema() == expected.schema,
                "restore session identity changed"
            );
            let mut vm = self.registry.create(old.id, spec)?;
            core(vm.restore(&saved.bytes))?;
            staged_sessions.push(Session {
                name: old.name.clone(),
                id: old.id,
                vm,
                yielded: VmYield::BudgetExhausted,
            });
        }
        let next_restored = self.restored.checked_add(1).context("restore counter")?;
        let next_input_revision = self
            .host
            .input_revision
            .checked_add(1)
            .context("input observation revision overflow")?;
        let native_restore_epoch = self.native_restores.next_epoch()?;
        let staging = core(self.host.published_images.stage_uploads())?;
        let (staging, uploads) = {
            let resources = RestoreBatch::new(&mut self.host, staging);
            let mut host = RestoreResources {
                source: resources.host,
                engine: &mut engine,
                clock_ms: services.clock_ms,
            };
            for (session, saved) in staged_sessions.iter_mut().zip(&machines) {
                let start = host.source.generated.len();
                core(session.vm.restore_resources(&mut host))?;
                let uploads = &host.source.generated[start..];
                ensure!(
                    uploads.iter().all(|(client, _, _)| *client == session.id),
                    "restore uploaded a foreign client's resource"
                );
                let paths: BTreeSet<_> = uploads.iter().map(|(_, path, _)| path.as_str()).collect();
                let mut declared = BTreeSet::new();
                session.vm.visit_snapshot_uploads(&mut |path| {
                    declared.insert(path.to_owned());
                });
                ensure!(
                    saved.uploads.iter().all(|path| declared.contains(path))
                        && declared.iter().all(|path| paths.contains(path.as_str())),
                    "VM did not rebuild a saved image upload"
                );
            }
            resources.finish()
        };
        let rebuilt: BTreeSet<_> = uploads
            .iter()
            .map(|(client, path, _)| (*client, path.clone()))
            .collect();
        // An immutable cache hit is not proof of a restore. A fresh player
        // must have received the same bytes for every generated sprite.
        let mut complete = true;
        let mut check = |client: ClientId, path: &str| {
            if path.starts_with("__image_resource/")
                || (path.starts_with("__crysirror/")
                    && path.ends_with(".png")
                    && !path.starts_with("__crysirror/tex-")
                    && !rebuilt.contains(&(client, path.to_owned())))
            {
                complete = false;
            }
        };
        engine.visit_image_dependencies(&mut check);
        for (id, node) in scene.visuals() {
            if let crysirror_core::state::Visual::Sprite(sprite) = &node.visual {
                check(id.client, sprite.asset.relative());
            }
        }
        ensure!(complete, "unresolved generated image in restored scene");
        // Roll back only new image cache entries. Previously resident bytes
        // can still be referenced by the live scene on a failed restore.
        let mut inserted = Vec::new();
        let publish = (|| -> Result<()> {
            for (client, path, bytes) in uploads {
                let new_image = path.ends_with(".png")
                    && !path.starts_with("__crysirror/tex-")
                    && self.assets.generated_for(client, &path)?.is_none();
                self.assets.register_generated(client, &path, bytes)?;
                if new_image {
                    inserted.push((client, path));
                }
            }
            core(self.host.published_images.commit_uploads(staging, &rebuilt))
        })();
        if let Err(error) = publish {
            for (client, path) in inserted {
                self.assets.release_generated(client, &path)?;
            }
            return Err(error);
        }
        self.native_restores.invalidate(native_restore_epoch);
        self.host.native_restore_requests.invalidate();
        scene.restore_frame(services.frame);
        // Do not synthesize a retirement in a replacement VM or allow a
        // restored descriptor to inherit another VM's terminal lease.
        for (key, progress) in self.world_video_notices.drain() {
            self.videos.remove(&key);
            self.assets.remove_surface(ClientId(key.0), progress.slot);
        }
        self.sessions = staged_sessions;
        self.host.scene = scene;
        self.host.clock_ms = services.clock_ms;
        self.host.presentation_clock_ms = None;
        engine.ui.reset_input_after_restore();
        engine.input_routes.reset_input_after_restore();
        self.host.engine = engine;
        self.host.scene_checkpoint_epochs.clear();
        // Lock state describes this live input session, never restored OS state.
        self.host.keyboard_locks.clear();
        self.host.input_observation = None;
        self.host.rumble.clear();
        self.host.input_sources=None;
        self.host.pending_input_sources=None;
        self.host.text_input.invalidate();
        self.host.input_revision = next_input_revision;
        self.physics.invalidate();
        self.vfx.reset(self.host.clock_ms);
        self.host.vfx_sequences.clear();
        self.host.trace.clear();
        if let Some((_, mut frame)) = self.audio_frame.take() {
            frame.cancel(&mut [&mut self.host.channel_audio.mixer]);
        }
        self.host.channel_audio.reset();
        self.host.pcm.clear();
        self.restored = next_restored;
        Ok(())
    }
    pub fn export_original_save(&mut self, client: ClientId) -> Result<Vec<u8>> {
        let s = self
            .sessions
            .iter_mut()
            .find(|s| s.id == client)
            .context("native client not registered")?;
        core(s.vm.export_original_save())
    }
    pub fn import_original_save(&mut self, client: ClientId, bytes: &[u8]) -> Result<()> {
        ensure!(
            !self.native_restores.active(client),
            "original restore client busy"
        );
        let native_restore_epoch = self.native_restores.next_epoch()?;
        let i = self
            .sessions
            .iter()
            .position(|s| s.id == client)
            .context("native client not registered")?;
        if self.sessions[i].vm.original_save_import_is_transactional() {
            core(self.sessions[i].vm.import_original_save(bytes))?;
            self.sessions[i].yielded = VmYield::BudgetExhausted;
            self.native_restores.invalidate(native_restore_epoch);
            self.host.native_restore_requests.invalidate();
            self.host.scene_checkpoint_epochs.remove(&client);
            return Ok(());
        }
        let mut vm = self.registry.create(client, &self.project.clients[i])?;
        core(vm.restore(&core(self.sessions[i].vm.snapshot())?))?;
        core(vm.import_original_save(bytes))?;
        self.sessions[i].vm = vm;
        self.host.scene_checkpoint_epochs.remove(&client);
        self.sessions[i].yielded = VmYield::BudgetExhausted;
        self.native_restores.invalidate(native_restore_epoch);
        self.host.native_restore_requests.invalidate();
        Ok(())
    }
    /// This frame's screen transition (ADR 0022). Pattern wipes get the
    /// original siglus_rs generated mask at the canvas size, built once per
    /// transition into the owner's surface slot `TRANSITION_MASK_SLOT`.
    pub fn render_transition(&mut self) -> Result<Option<crysirror_scene::layer::TransitionFrame>> {
        let Some(mut t) = self.host.engine.layers.transition_frame() else {
            return Ok(None);
        };
        if t.generated_mask {
            if self.transition_mask != Some(t.serial) {
                let [w, h] = self.project.canvas;
                let gray = crysirror_image::wipe_mask::generate(
                    t.code,
                    &t.options,
                    w,
                    h,
                    t.options[15] as u32,
                )
                .with_context(|| {
                    format!(
                        "Siglus wipe type {} has no generated mask; pass a mask asset",
                        t.code
                    )
                })?;
                let rgba = gray.pixels.iter().flat_map(|&v| [v, v, v, 255]).collect();
                self.assets.put_surface(
                    ClientId(t.owner),
                    TRANSITION_MASK_SLOT,
                    gray.width,
                    gray.height,
                    rgba,
                )?;
                self.transition_mask = Some(t.serial);
            }
            t.mask = Some(format!(
                "{}{TRANSITION_MASK_SLOT}",
                crate::assets::SURFACE_PREFIX
            ));
        }
        Ok(Some(t))
    }
    /// PBR extraction (ADR 0010); `None` keeps the legacy raster path.
    pub fn render_pbr(&self) -> Result<Option<crysirror_scene::view::PbrScene>> {
        let mut scene = self
            .host
            .engine
            .world
            .pbr_scene(self.project.scene3d.as_ref())?;
        if let Some(p) = &mut scene {
            p.vfx = Some(self.vfx.frame());
            p.vfx_epoch = self.vfx.epoch();
            p.vfx_visible = Some(self.vfx.visible_systems());
        }
        Ok(scene)
    }
    /// Offline-only VFX publication fence, with no additional simulation/VM tick.
    pub fn finish_vfx_offline(&mut self) -> Result<()> {
        let _span = self
            .profiler
            .span(self.profiler.frame(), "vfx.offline_fence");
        self.vfx.finish_offline(
            &self.host.engine.world,
            self.host.clock_ms,
            &self.assets.cpu_tasks(),
        )?;
        self.vfx.publish_screen(&mut self.host.engine.layers)?;
        self.host.vfx_sequences = self.vfx.sequence_receipts(&self.host.engine.world)?;
        Ok(())
    }
    pub fn render_scene3d(&self) -> Result<Option<crate::model::Scene3d>> {
        self.host
            .engine
            .world
            .render_scene(self.project.scene3d.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn runtime() -> (tempfile::TempDir, Runtime) {
        let tmp = tempfile::tempdir().unwrap();
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/project.json");
        let r = Runtime::load(&p, tmp.path()).unwrap();
        (tmp, r)
    }
    #[test]
    fn world_video_opt_in_is_transport_only_and_preserves_picture_ordinals() -> Result<()> {
        use crysirror_core::vm::{VmAdapter, WorldVideoNotice as Notice};
        use crysirror_video::{Container, Frame, VideoInfo, VideoStream};
        use std::{cell::RefCell, rc::Rc};

        #[derive(Clone, Debug, PartialEq, Eq)]
        enum Event { Frame(u64), Status(Notice) }
        struct Observer(Rc<RefCell<Vec<Event>>>, bool);
        impl VmAdapter for Observer {
            fn engine_id(&self) -> &'static str { "world-video-test" }
            fn snapshot_schema(&self) -> u32 { 1 }
            fn step(&mut self, _: &mut dyn HostServices, _: InputFrame, _: u32) -> crysirror_core::Result<VmYield> {
                unreachable!("test only calls the transport, not a VM/game")
            }
            fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> { Ok(Vec::new()) }
            fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> { Ok(()) }
            fn video_frame_published(&mut self, _: &mut dyn HostServices, _: &str, ordinal: u64) -> crysirror_core::Result<()> {
                self.0.borrow_mut().push(Event::Frame(ordinal));
                Ok(())
            }
            fn observes_world_video(&self, _: &str) -> bool { self.1 }
            fn world_video_notice(&mut self, _: &str, notice: Notice) -> crysirror_core::Result<()> {
                self.0.borrow_mut().push(Event::Status(notice));
                Ok(())
            }
        }
        // No movie, decoder, display or device is opened. Inject only a
        // bounded picture iterator into the existing Player/publisher.
        struct Fixture(VideoInfo, u64, bool);
        impl VideoStream for Fixture {
            fn info(&self) -> &VideoInfo { &self.0 }
            fn next_frame(&mut self) -> Result<Option<Frame>> {
                if self.1 == 2 && self.2 {
                    anyhow::bail!("controlled picture provider error");
                }
                let pts = [0, 33, 107];
                let Some(&t) = pts.get(self.1 as usize) else { return Ok(None); };
                self.1 += 1;
                Ok(Some(Frame { pts_ms: t, width: 1, height: 1, rgba: vec![t as u8, 0, 0, 255] }))
            }
            fn rewind(&mut self) -> Result<()> { self.1 = 0; Ok(()) }
        }

        let client = ClientId(1);
        let command = |runtime: &mut Runtime, name: &str, time: Option<u64>| -> Result<()> {
            let video = time.map(|time_ms| serde_json::json!({
                "time_ms": time_ms, "playing": false, "asset": "__p604-no-test-media__.m2v"
            }));
            let bytes = serde_json::to_vec(&serde_json::json!({"world": [
                {"op": "set_video", "name": name, "video": video}
            ]}))?;
            core(runtime.host.submit_engine(client, 1, &bytes))?;
            Ok(())
        };
        let seed = |runtime: &mut Runtime, name: &str, fail: bool| -> Result<()> {
            command(runtime, name, Some(0))?;
            let player = crysirror_video::Player::new(
                Box::new(Fixture(VideoInfo {container: Container::Mpeg, width: 1, height: 1, fps: None}, 0, fail)), false)?;
            runtime.videos.insert((1, name.into()), VideoPlayback {
                asset: "__p604-no-test-media__.m2v".into(), looping: false, player, synced_ms: 0, published: 0,
            });
            Ok(())
        };

        for enabled in [false, true] {
            let (_tmp, mut r) = runtime();
            let events = Rc::new(RefCell::new(Vec::new()));
            let session = &mut r.sessions[0];
            session.vm = Box::new(Observer(events.clone(), enabled));
            session.yielded = VmYield::WaitForInput;
            seed(&mut r, "unique-a", false)?;
            r.sync_videos()?;
            assert_eq!(
                r.assets.surface(client, "__surface/1000").unwrap().rgba.as_ref(),
                &[0, 0, 0, 255]
            );
            // One host tick crosses picture 1 at 33ms and presents 2 at 107ms.
            command(&mut r, "unique-a", Some(107))?;
            r.sync_videos()?;
            r.sync_videos()?; // no duplicate last frame or decoder status
            assert_eq!(
                r.assets.surface(client, "__surface/1000").unwrap().rgba.as_ref(),
                &[107, 0, 0, 255]
            );
            command(&mut r, "unique-a", None)?;
            r.sync_videos()?;
            assert!(r.video_status(client, "unique-a").is_none());
            assert_eq!(r.assets.surface(client, "__surface/1000").is_none(), enabled);
            let expected = if enabled {
                vec![Event::Frame(0), Event::Status(Notice::FirstPicture), Event::Frame(2),
                     Event::Status(Notice::DecoderEof), Event::Status(Notice::Retired)]
            } else { vec![Event::Frame(0), Event::Frame(2)] };
            assert_eq!(*events.borrow(), expected);

            events.borrow_mut().clear();
            seed(&mut r, "unique-b", true)?;
            r.sync_videos()?;
            command(&mut r, "unique-b", Some(33))?;
            assert_eq!(r.sync_videos().is_ok(), enabled);
            if enabled {
                r.sync_videos()?;
                assert_eq!(events.borrow().iter().filter(|e|
                    matches!(e, Event::Status(Notice::DecoderFailed(message)) if message.contains("controlled"))
                ).count(), 1);
                assert!(!events.borrow().contains(&Event::Status(Notice::DecoderEof)));
            } else {
                assert_eq!(*events.borrow(), [Event::Frame(0)]);
            }
            command(&mut r, "unique-b", None)?;
            r.sync_videos()?;

            events.borrow_mut().clear();
            command(&mut r, "unique-c", Some(0))?;
            assert_eq!(r.sync_videos().is_ok(), enabled);
            if enabled {
                r.sync_videos()?;
                assert!(matches!(&events.borrow()[..], [Event::Status(Notice::DecoderFailed(_))]));
            } else {
                assert!(events.borrow().is_empty());
            }
            command(&mut r, "unique-c", None)?;
            r.sync_videos()?;
            assert_eq!(events.borrow().contains(&Event::Status(Notice::Retired)), enabled);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires an explicitly authorized local retail M2V"]
    fn subscribed_world_mpeg_uses_scoped_reader_not_whole_asset_and_retires() -> Result<()> {
        use crysirror_core::{Error, service::AssetReader, vfs::VfsProvider, vm::{VmAdapter, WorldVideoNotice as Notice}};
        use std::{cell::RefCell, io::{Read, Seek, SeekFrom}, rc::Rc, sync::{Mutex, atomic::{AtomicUsize, Ordering}}};

        struct Reader { file: Mutex<std::fs::File>, size: u64, largest: AtomicUsize }
        impl AssetReader for Reader {
            fn len(&self) -> crysirror_core::Result<u64> { Ok(self.size) }
            fn read_at(&self, offset: u64, bytes: &mut [u8]) -> crysirror_core::Result<usize> {
                if bytes.len() > 1 << 20 { return Err(Error::Limit("decoder requested whole movie")); }
                self.largest.fetch_max(bytes.len(), Ordering::Relaxed);
                let mut f = self.file.lock().unwrap();
                f.seek(SeekFrom::Start(offset)).and_then(|_| f.read(bytes)).map_err(|e| Error::Io(e.to_string()))
            }
        }
        struct Source(Arc<Reader>);
        impl VfsProvider for Source {
            fn kind(&self) -> &'static str { "installed-mpeg-fixture" }
            fn read(&self, _: &str) -> crysirror_core::Result<Vec<u8>> { Err(Error::Limit("whole reads disabled by fixture")) }
            fn open(&self, relative: &str) -> crysirror_core::Result<Arc<dyn AssetReader>> {
                if relative == "intro.m2v" { Ok(self.0.clone()) } else { Err(Error::NotFound) }
            }
            fn exists(&self, relative: &str) -> bool { relative == "intro.m2v" }
        }
        #[derive(Debug, PartialEq, Eq)]
        enum Event { Frame(u64), Status(Notice) }
        struct Observer(Rc<RefCell<Vec<Event>>>);
        impl VmAdapter for Observer {
            fn engine_id(&self) -> &'static str { "world-video-reader-test" }
            fn snapshot_schema(&self) -> u32 { 1 }
            fn step(&mut self, _: &mut dyn HostServices, _: InputFrame, _: u32) -> crysirror_core::Result<VmYield> {
                unreachable!("module test does not run a game")
            }
            fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> { Ok(Vec::new()) }
            fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> { Ok(()) }
            fn video_frame_published(&mut self, _: &mut dyn HostServices, _: &str, i: u64) -> crysirror_core::Result<()> {
                self.0.borrow_mut().push(Event::Frame(i)); Ok(())
            }
            fn observes_world_video(&self, _: &str) -> bool { true }
            fn streams_world_mpeg(&self, name: &str) -> bool { name == "stream-unique" }
            fn world_video_notice(&mut self, _: &str, notice: Notice) -> crysirror_core::Result<()> {
                self.0.borrow_mut().push(Event::Status(notice)); Ok(())
            }
        }

        let file = std::fs::File::open(std::env::var_os("CRYSIRROR_SWITCH_M2V").context("explicit installed movie path")?)?;
        let size = file.metadata()?.len();
        ensure!(size > 64 << 20);
        let reader = Arc::new(Reader { file: Mutex::new(file), size, largest: AtomicUsize::new(0) });
        let (_profile, mut runtime) = runtime();
        let client = ClientId(1);
        runtime.mount_provider(client, "source", Arc::new(Source(reader.clone())))?;
        let events = Rc::new(RefCell::new(Vec::new()));
        runtime.sessions[0].vm = Box::new(Observer(events.clone()));
        runtime.sessions[0].yielded = VmYield::WaitForInput;
        let submit = |r: &mut Runtime, name: &str, asset: Option<&str>| -> Result<()> {
            let video = asset.map(|path| serde_json::json!({"asset": path, "time_ms": 0, "playing": false}));
            core(r.host.submit_engine(client, 1, &serde_json::to_vec(
                &serde_json::json!({"world": [{"op": "set_video", "name": name, "video": video}]})
            )?))?;
            r.sync_videos()
        };
        submit(&mut runtime, "unchanged-buffered", Some("source/intro.m2v"))?;
        assert!(matches!(&events.borrow()[..], [Event::Status(Notice::DecoderFailed(s))] if s.contains("whole reads disabled")));
        submit(&mut runtime, "unchanged-buffered", None)?;
        events.borrow_mut().clear();

        submit(&mut runtime, "stream-unique", Some("source/intro.m2v"))?;
        runtime.sync_videos()?;
        assert_eq!(&*events.borrow(), &[Event::Frame(0), Event::Status(Notice::FirstPicture)]);
        assert_eq!(reader.largest.load(Ordering::Relaxed), 1 << 20);
        assert!(runtime.assets.surface(client, "__surface/1000").is_some());
        assert_eq!(runtime.video_status(client, "stream-unique").map(|s| (s.width, s.height)), Some((1280,720)));
        submit(&mut runtime, "stream-unique", None)?;
        assert_eq!(events.borrow().last(), Some(&Event::Status(Notice::Retired)));
        assert!(runtime.assets.surface(client, "__surface/1000").is_none());
        assert!(!events.borrow().contains(&Event::Status(Notice::DecoderEof)));
        Ok(())
    }

    #[test]
    fn shared_rgba_upload_preserves_legacy_png_and_releases_frozen_lease() {
        let (_tmp, mut runtime) = runtime();
        let client = ClientId(1);
        let mut rgba: Arc<[u8]> = [250, 12, 50, 255, 29, 51, 75, 81].into();
        let hash = content_hash(&rgba);
        let expected = crysirror_image::encode_png_channels(
            &crysirror_image::ImageSurface { width: 2, height: 1, rgba: rgba.to_vec() },
            crysirror_image::PngChannels::Rgba,
        ).unwrap();
        assert!(runtime.host.upload_rgba_lease(ClientId(999), 13, 2, 1, rgba.clone()).is_err());
        assert!(runtime.host.upload_rgba_lease(client, 13, 2, 2, rgba.clone()).is_err());
        assert!(runtime.host.upload_rgba_lease(client, 13, 0, 1, rgba.clone()).is_err());
        let path = runtime.host.upload_rgba_lease(client, 13, 2, 1, rgba.clone()).unwrap();
        assert_eq!(path.relative(), format!("__crysirror/13-2-1-{hash}.png"));
        let frozen = runtime.host.published_image_resource(client, path.relative()).unwrap().unwrap();
        let old = Arc::downgrade(&rgba);
        assert!(Arc::ptr_eq(&frozen.rgba(), &rgba));
        assert_eq!(frozen.size(), [2, 1]);
        assert!(!frozen.opaque());
        assert!(runtime.host.published_image_resource(ClientId(999), path.relative()).is_err());
        assert_eq!(runtime.host.generated.last().unwrap().2, expected);
        // The borrowed route uses the same namespace and content hash.
        assert_eq!(runtime.host.upload_rgba(client, 13, 2, 1, &rgba).unwrap(), path);
        assert_eq!(runtime.host.generated.last().unwrap().2, expected);
        // Unity writes to its current revision with Arc::make_mut. A frozen
        // renderer reader sees the old snapshot even after path retirement.
        Arc::make_mut(&mut rgba)[7] = 255;
        let next = runtime.host.upload_rgba_lease(client, 13, 2, 1, rgba.clone()).unwrap();
        assert_ne!(next, path);
        let newer = runtime.host.published_image_resource(client, next.relative()).unwrap().unwrap();
        assert!(Arc::ptr_eq(&newer.rgba(), &rgba));
        assert!(newer.opaque());
        runtime.host.release_image_resource(client, path.relative()).unwrap();
        assert!(runtime.host.published_image_resource(client, path.relative()).unwrap().is_none());
        assert_eq!(frozen.rgba()[7], 81);
        assert!(old.upgrade().is_some());
        drop(frozen);
        assert!(old.upgrade().is_none());
    }
    #[test]
    fn fullscreen_observation_is_scoped_physical_metadata_not_a_queued_ui_request() {
        let (_tmp,mut runtime)=runtime();
        assert_eq!(runtime.host.window_fullscreen(ClientId(1)).unwrap(),None);
        assert!(runtime.host.window_fullscreen(ClientId(999)).is_err());
        runtime.host.submit_engine(ClientId(1),1,br#"{"ui":[{"op":"set_fullscreen","enabled":true}]}"#).unwrap();
        assert_eq!(runtime.host.window_fullscreen(ClientId(1)).unwrap(),None);
        runtime.host.window_fullscreen=Some(false);
        assert_eq!(runtime.host.window_fullscreen(ClientId(1)).unwrap(),Some(false));
        runtime.host.window_fullscreen=Some(true);
        assert_eq!(runtime.host.window_fullscreen(ClientId(1)).unwrap(),Some(true));
        let saved=runtime.snapshot().unwrap();
        runtime.host.window_fullscreen=Some(false);
        runtime.restore(&saved).unwrap();
        assert_eq!(runtime.host.window_fullscreen(ClientId(1)).unwrap(),Some(false));
    }
    #[test]
    fn platform_integrations_are_live_owner_checked_capabilities_not_saved_game_flags() {
        use crysirror_core::service::{
            PlatformIntegration as K, PlatformIntegrationInfo as I,
            PlatformIntegrationProvider as P,
        };
        struct Provider {
            foreign: bool,
            ready: bool,
            backend: bool,
        }
        impl P for Provider {
            fn info(&self, client: ClientId, integration: K) -> crysirror_core::Result<I> {
                Ok(I {
                    client: if self.foreign { ClientId(999) } else { client },
                    integration,
                    available: self.ready,
                    backend: self.backend.then_some("authored-test-provider"),
                })
            }
        }
        let (_tmp, mut r) = runtime();
        let no_backend = r.host.platform_integration(ClientId(1), K::Steam).unwrap();
        assert!(!no_backend.available && no_backend.backend.is_none());
        assert!(
            r.host
                .platform_integration(ClientId(999), K::Steam)
                .is_err()
        );
        for (foreign, ready, backend) in [(true, true, true), (false, true, false)] {
            r.host.platform_integration_provider = Some(Arc::new(Provider {
                foreign,
                ready,
                backend,
            }));
            assert!(r.host.platform_integration(ClientId(1), K::Steam).is_err());
        }
        r.host.platform_integration_provider = Some(Arc::new(Provider {
            foreign: false,
            ready: true,
            backend: true,
        }));
        let ready = r.host.platform_integration(ClientId(1), K::Steam).unwrap();
        assert!(ready.available && ready.backend.is_some());
        let snapshot = r.snapshot().unwrap();
        r.host.platform_integration_provider = None;
        r.restore(&snapshot).unwrap();
        assert_eq!(
            r.host.platform_integration(ClientId(1), K::Steam).unwrap(),
            no_backend
        );
    }
    #[test]
    fn pointer_activity_is_live_scope_checked_and_not_an_admitted_frame_or_saved_counter() {
        let (_tmp, mut r) = runtime();
        assert_eq!(r.host.pointer_activity(ClientId(1)).unwrap(), None);
        assert!(r.host.pointer_activity(ClientId(999)).is_err());
        r.host.note_pointer_activity().unwrap();
        assert_eq!(r.host.pointer_activity(ClientId(1)).unwrap(), Some(1));
        assert!(r.host.input_observation(ClientId(1)).is_err());
        let saved = r.snapshot().unwrap();
        r.host.note_pointer_activity().unwrap();
        r.restore(&saved).unwrap();
        assert_eq!(r.host.pointer_activity(ClientId(1)).unwrap(), Some(2));
        assert_eq!(r.host.pointer_activity(ClientId(2)).unwrap(), Some(2));
        assert!(r.host.pointer_observation.position.is_none());
        r.host.pointer_activity = Some(u64::MAX);
        assert!(r.host.note_pointer_activity().is_err());
        assert_eq!(r.host.pointer_activity, Some(u64::MAX));
    }
    #[test]
    fn modal_input_masks_extended_keyboard_sources_for_all_clients() {
        use crysirror_core::service::{InputSourcesFrame, extended_keys};
        let (_tmp, mut runtime) = runtime();
        runtime
            .host
            .publish_input_sources(InputSourcesFrame {
                extended_keys: extended_keys::KEY_X,
                ..Default::default()
            })
            .unwrap();
        runtime.tick(0, InputFrame::default()).unwrap();
        let observation = runtime.host.input_sources(ClientId(1)).unwrap();
        assert_eq!(observation.sources.extended_keys, extended_keys::KEY_X);
        runtime
            .host
            .engine
            .input_routes
            .admit_ui_frame(0, InputFrame::default())
            .unwrap();
        for id in [ClientId(1), ClientId(2)] {
            let masked = runtime.host.input_sources(id).unwrap();
            assert_eq!(masked.revision, observation.revision);
            assert_eq!(masked.sources.extended_keys, 0);
        }
    }

    #[test]
    fn input_observation_requires_admission_and_preserves_unknown_pointer_metadata() {
        let (_tmp, mut r) = runtime();
        assert!(r.host.input_observation(ClientId(1)).is_err());
        r.poll_vm_preparations().unwrap();
        assert!(r.host.input_observation(ClientId(1)).is_err());
        r.tick(0, InputFrame::default()).unwrap();
        let first = r.host.input_observation(ClientId(1)).unwrap();
        assert_eq!(
            (first.pointer, first.pointer_inside, first.focused),
            (None, None, None)
        );
        assert_eq!(first, r.host.input_observation(ClientId(1)).unwrap());
        assert!(r.host.input_observation(ClientId(999)).is_err());
        assert_eq!(
            r.host.input_observation(ClientId(2)).unwrap().client,
            ClientId(2)
        );
        r.host.pointer_observation = crysirror_core::service::PointerObservation {
            position: Some([0, 0]),
            inside: Some(true),
        };
        r.host.window_focused = Some(true);
        // Backend publication alone does not create an admitted input sample.
        assert_eq!(first, r.host.input_observation(ClientId(1)).unwrap());
        r.tick(
            16,
            InputFrame {
                buttons_down: 1,
                buttons_pressed: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let second = r.host.input_observation(ClientId(1)).unwrap();
        assert!(second.revision > first.revision);
        assert_eq!(
            (second.pointer, second.pointer_inside, second.focused),
            (Some([0, 0]), Some(true), Some(true))
        );
        assert_eq!((second.buttons_down, second.buttons_pressed), (1, 1));
        let snapshot = r.snapshot().unwrap();
        r.host.pointer_observation.inside = Some(false);
        r.host.window_focused = Some(false);
        r.restore(&snapshot).unwrap();
        assert!(r.host.input_observation(ClientId(1)).is_err());
        assert_eq!(r.host.pointer_observation.position, Some([0, 0]));
        r.tick(16, InputFrame::default()).unwrap();
        let third = r.host.input_observation(ClientId(1)).unwrap();
        assert!(third.revision > second.revision);
        assert_eq!(
            (third.pointer_inside, third.focused, third.buttons_pressed),
            (Some(false), Some(false), 0)
        );
    }
    #[test]
    fn window_focus_is_client_scoped_live_host_state_after_restore() {
        let (_tmp, mut r) = runtime();
        assert_eq!(r.host.window_focused(ClientId(1)).unwrap(), None);
        assert!(r.host.window_focused(ClientId(999)).is_err());
        r.tick(0, InputFrame::default()).unwrap();
        r.host.window_focused = Some(false);
        assert_eq!(r.host.window_focused(ClientId(2)).unwrap(), Some(false));
        let snapshot = r.snapshot().unwrap();
        r.host.window_focused = Some(true);
        r.restore(&snapshot).unwrap();
        assert_eq!(r.host.window_focused(ClientId(1)).unwrap(), Some(true));
        r.host.window_focused = None;
        assert_eq!(r.host.window_focused(ClientId(1)).unwrap(), None);
    }
    #[test]
    fn ui_snapshot_query_is_detached_and_client_scoped() {
        let (_tmp, mut r) = runtime();
        for (owner, id, text) in [(1, 7, "owned"), (2, 8, "foreign")] {
            let command = serde_json::from_value(serde_json::json!({"op":"put","widget":{
                "id":id,"rect":[10,10,100,30],"kind":"label","text":text,"font":"default"
            }}))
            .unwrap();
            r.host
                .engine
                .ui
                .apply_batch(ClientId(owner), &[command])
                .unwrap();
        }
        let query = crysirror_core::service::EngineQuery::UiSnapshot {
            canvas: [640, 360],
            root: Some(7),
        };
        let frozen = r.host.query_engine(ClientId(1), query).unwrap();
        let layers: Vec<crysirror_scene::layer::LayerSpec> =
            serde_json::from_slice(&frozen).unwrap();
        assert!(layers.iter().any(|layer|matches!(&layer.paint,crysirror_scene::layer::Paint::Text{text,..} if text=="owned")));
        let command =
            serde_json::from_value(serde_json::json!({"op":"set_text","id":7,"text":"changed"}))
                .unwrap();
        r.host
            .engine
            .ui
            .apply_batch(ClientId(1), &[command])
            .unwrap();
        assert!(layers.iter().any(|layer|matches!(&layer.paint,crysirror_scene::layer::Paint::Text{text,..} if text=="owned")));
        assert!(r.host.query_engine(ClientId(2), query).is_err());
        assert!(r.host.query_engine(ClientId(999), query).is_err());
    }
    #[test]
    fn two_clients_share_services_but_not_ids() {
        let (_t, mut r) = runtime();
        r.tick(0, InputFrame::default()).unwrap();
        assert!(
            r.host
                .scene
                .visuals()
                .keys()
                .any(|id| id.client == ClientId(1) && id.local == 0)
        );
        assert!(
            r.host
                .scene
                .visuals()
                .keys()
                .any(|id| id.client == ClientId(2) && id.local == 0)
        );
    }
    #[test]
    fn roundtrip_rewinds_runtime() {
        let (_t, mut r) = runtime();
        r.tick(0, InputFrame::default()).unwrap();
        let before = r.host.scene.clone();
        let save = r.snapshot().unwrap();
        r.tick(
            5000,
            InputFrame {
                buttons_pressed: 1,
                ..InputFrame::default()
            },
        )
        .unwrap();
        r.restore(&save).unwrap();
        assert_eq!(r.host.scene.visuals(), before.visuals());
        assert_eq!(r.now_ms(), 0);
    }
    #[test]
    fn corrupt_save_does_not_mutate_live_state() {
        let (_t, mut r) = runtime();
        r.tick(0, InputFrame::default()).unwrap();
        let before = r.snapshot().unwrap();
        let mut bad = before.clone();
        bad[30] ^= 1;
        assert!(r.restore(&bad).is_err());
        assert_eq!(r.snapshot().unwrap(), before);
    }
    #[test]
    fn invalid_vm_payload_is_transactional() {
        let (_t, mut r) = runtime();
        r.tick(0, InputFrame::default()).unwrap();
        let before = r.snapshot().unwrap();
        let mut e = core(SaveEnvelope::decode(
            &before,
            &r.identity(),
            SaveLimits::default(),
        ))
        .unwrap();
        let mut v: Vec<VmSave> = serde_json::from_slice(&e.vm).unwrap();
        v[1].bytes = b"not a VM snapshot".to_vec();
        e.vm = serde_json::to_vec(&v).unwrap();
        let bad = core(e.encode(SaveLimits::default())).unwrap();
        assert!(r.restore(&bad).is_err());
        assert_eq!(r.snapshot().unwrap(), before);
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;
    fn systems() -> (tempfile::TempDir, Runtime) {
        let t = tempfile::tempdir().unwrap();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/systems.json");
        let rt = Runtime::load(&path, t.path()).unwrap();
        (t, rt)
    }
    #[test]
    fn restore_presentation_rebinding_is_staged_and_rejects_scene_mutation() {
        use crysirror_scene::{ServiceBatch, WorldCommand, ui::UiCommand};
        let (_temp, mut runtime) = systems();
        let live = serde_json::to_value(&runtime.host.engine).unwrap();
        let mut staged = runtime.host.engine.clone();
        {
            let mut host = RestoreResources {
                source: &mut runtime.host,
                engine: &mut staged,
                clock_ms: 17,
            };
            assert_eq!(host.now_ms(), 17);
            let allowed = serde_json::to_vec(&ServiceBatch {
                ui: vec![UiCommand::SetFullscreen { enabled: true }],
                ..Default::default()
            })
            .unwrap();
            host.submit_engine(ClientId(1), 1, &allowed).unwrap();
            assert!(host.submit_engine(ClientId(999), 1, &allowed).is_err());
            let forbidden = serde_json::to_vec(&ServiceBatch {
                world: vec![WorldCommand::Despawn { id: 1 }],
                ..Default::default()
            })
            .unwrap();
            assert!(host.submit_engine(ClientId(1), 1, &forbidden).is_err());
            let forbidden_prepass=serde_json::to_vec(&ServiceBatch {
                prepare_layers:vec![serde_json::from_value(serde_json::json!({"op":"put","layer":{"id":77,"rect":[0,0,1,1],"paint":{"kind":"solid","color":[1,2,3,255]}}})).unwrap()],
                ..Default::default()
            }).unwrap();
            assert!(
                host.submit_engine(ClientId(1), 1, &forbidden_prepass)
                    .is_err()
            );
        }
        assert_eq!(staged.ui.fullscreen, Some((1, true)));
        assert!(staged.layers.get(ClientId(1), 77).is_none());
        assert_eq!(serde_json::to_value(&runtime.host.engine).unwrap(), live);
    }
    #[test]
    fn dynamic_font_jobs_gate_snapshots_and_stale_prepared_restore() {
        use crysirror_core::service::{FontLoadSource, FontLoadSpec};
        let (_temp, mut runtime) = systems();
        assert!(runtime.host.font_library(ClientId(999)).is_err());
        let snapshot = runtime.snapshot().unwrap();
        let prepared = runtime.restore_plan().decode(&snapshot).unwrap();
        let fonts = runtime.host.font_library(ClientId(1)).unwrap();
        let job = fonts
            .begin(FontLoadSpec {
                name: "temporary-face".into(),
                source: FontLoadSource::Bytes(Arc::from(&b"invalid font"[..])),
                face_index: 0,
            })
            .unwrap();
        assert!(
            runtime
                .capture_snapshot()
                .err()
                .unwrap()
                .to_string()
                .contains("dynamic font")
        );
        assert!(
            runtime
                .commit_restore(prepared)
                .unwrap_err()
                .to_string()
                .contains("dynamic font")
        );
        fonts.release_job(job).unwrap();
        assert_eq!(runtime.snapshot().unwrap(), snapshot);
        runtime.restore(&snapshot).unwrap();
    }
    #[test]
    fn systems_keep_running_after_data_vm_halt_and_restore_exactly() {
        let (_t, mut r) = systems();
        r.tick(0, InputFrame::default()).unwrap();
        assert!(r.all_halted());
        let initial = r.render_scene3d().unwrap().unwrap();
        r.tick(1000, InputFrame::default()).unwrap();
        assert_ne!(
            serde_json::to_value(initial).unwrap(),
            serde_json::to_value(r.render_scene3d().unwrap()).unwrap()
        );
        let save = r.snapshot().unwrap();
        let before = serde_json::to_value(&r.host.engine).unwrap();
        r.tick(1000, InputFrame::default()).unwrap();
        r.restore(&save).unwrap();
        assert_eq!(serde_json::to_value(&r.host.engine).unwrap(), before);
        assert_eq!(r.now_ms(), 1000);
        let mut other = systems().1;
        other.restore(&save).unwrap();
        r.tick(31, InputFrame::default()).unwrap();
        other.tick(31, InputFrame::default()).unwrap();
        assert_eq!(
            serde_json::to_value(&r.host.engine).unwrap(),
            serde_json::to_value(&other.host.engine).unwrap()
        );
    }
    #[test]
    fn focused_ui_consumes_enter_and_button_pauses_only_its_world() {
        let (_t, mut r) = systems();
        r.project.clients[0].program = vec![
            Action::WaitInput,
            Action::Sprite {
                id: 99,
                asset: "panel.png".into(),
                rect: [0, 0, 5, 5],
                z: 0,
                tint: [255; 4],
            },
            Action::Halt,
        ];
        r.sessions[0].vm =
            Box::new(ScriptVm::new(ClientId(1), r.project.clients[0].program.clone()).unwrap());
        r.tick(0, InputFrame::default()).unwrap();
        r.tick(
            16,
            InputFrame {
                buttons_pressed: 1,
                ..InputFrame::default()
            },
        )
        .unwrap();
        assert!(
            r.host.scene.visuals().is_empty(),
            "UI click must not resume background VM"
        );
        let h = r.host.engine.world.handle(ClientId(1), 1).unwrap();
        let t = r.host.engine.world.entity(h).unwrap().transform.clone();
        r.tick(160, InputFrame::default()).unwrap();
        assert_eq!(
            r.host.engine.world.entity(h).unwrap().transform.translation,
            t.translation
        );
        assert_eq!(
            r.host
                .engine
                .world
                .entity(h)
                .unwrap()
                .transform
                .rotation_degrees,
            t.rotation_degrees
        );
        r.tick(
            0,
            InputFrame {
                buttons_pressed: 64,
                ..InputFrame::default()
            },
        )
        .unwrap();
        r.tick(
            16,
            InputFrame {
                buttons_pressed: 1,
                ..InputFrame::default()
            },
        )
        .unwrap();
        assert_ne!(
            r.host
                .engine
                .world
                .entity(h)
                .unwrap()
                .transform
                .rotation_degrees,
            t.rotation_degrees
        );
    }
    #[test]
    fn invalid_engine_save_is_transactional() {
        let (_t, mut r) = systems();
        r.tick(16, InputFrame::default()).unwrap();
        let before = r.snapshot().unwrap();
        let mut envelope = core(SaveEnvelope::decode(
            &before,
            &r.identity(),
            SaveLimits::default(),
        ))
        .unwrap();
        let mut services: serde_json::Value = serde_json::from_slice(&envelope.services).unwrap();
        let clients = services["engine"]["world"]["clients"]
            .as_object_mut()
            .unwrap();
        let foreign = clients.remove("1").unwrap();
        clients.insert("900".into(), foreign);
        envelope.services = serde_json::to_vec(&services).unwrap();
        let bad = core(envelope.encode(SaveLimits::default())).unwrap();
        assert!(r.restore(&bad).is_err());
        assert_eq!(r.snapshot().unwrap(), before);
    }
}
#[cfg(test)]
mod required_engine_save_test {
    use super::*;
    #[test]
    fn modern_save_must_not_silently_drop_engine_state() {
        let temp = tempfile::tempdir().unwrap();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/systems.json");
        let mut r = Runtime::load(&path, temp.path()).unwrap();
        let before = r.snapshot().unwrap();
        let mut envelope = core(SaveEnvelope::decode(
            &before,
            &r.identity(),
            SaveLimits::default(),
        ))
        .unwrap();
        let mut data: serde_json::Value = serde_json::from_slice(&envelope.services).unwrap();
        data.as_object_mut().unwrap().remove("engine");
        envelope.services = serde_json::to_vec(&data).unwrap();
        let bad = core(envelope.encode(SaveLimits::default())).unwrap();
        assert!(
            r.restore(&bad)
                .unwrap_err()
                .to_string()
                .contains("missing engine")
        );
        assert_eq!(r.snapshot().unwrap(), before);
    }
}

#[cfg(test)]
fn reference_siglus(path: &Path, state: &Path) -> Runtime {
    Runtime::with_registry(
        Project::load(path).unwrap(),
        path,
        state,
        AdapterRegistry::with_reference_siglus(),
    ).unwrap()
}

#[cfg(test)]
fn start_reference_siglus(rt: &mut Runtime) -> Result<()> {
    // These fixtures reach a wait or EOF. Resolve asynchronous resources
    // without advancing the native clock before checking either state.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        rt.tick(0, InputFrame::default())?;
        if rt.sessions.iter().all(|s| s.yielded != VmYield::BudgetExhausted) {
            return Ok(());
        }
        assert!(std::time::Instant::now() < deadline, "Siglus fixture startup stalled");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(test)]
mod siglus_native_tests {
    use super::*;
    #[test]
    fn original_siglus_bytecode_calls_shared_layers_and_roundtrips_native_wait() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("assets")).unwrap();
        std::fs::write(
            tmp.path().join("assets/scene.scn"),
            crysirror_siglus_vm::fixture::demo_scene(),
        )
        .unwrap();
        let data = serde_json::json!({"schema":2,"name":"native-siglus-fixture","content_revision":"1","canvas":[320,180],"assets":"assets","clients":[{"name":"siglus","adapter":"siglus","game":"fixture","config":{"scene":"scene.scn","format":"scn","string_codec":"plain"}}]});
        let path = tmp.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let mut rt = reference_siglus(&path, &tmp.path().join("state"));
        assert!(rt.registry.names().contains(&"siglus"));
        start_reference_siglus(&mut rt).unwrap();
        let info = rt.inspect();
        assert_eq!(
            info["sessions"][0]["native"]["int_stack"],
            serde_json::json!([42])
        );
        let frame = rt.host.engine.frame([320, 180]).unwrap();
        assert_eq!(frame.len(), 1);
        assert_eq!(frame[0].quad[0][0], 28.);
        let save = rt.snapshot().unwrap();
        rt.tick(50, InputFrame::default()).unwrap();
        assert!(!rt.all_halted());
        rt.tick(50, InputFrame::default()).unwrap();
        assert!(rt.all_halted());
        assert_eq!(
            rt.host.engine.frame([320, 180]).unwrap()[0].quad[0][0],
            180.
        );
        rt.restore(&save).unwrap();
        assert_eq!(rt.now_ms(), 0);
        rt.tick(99, InputFrame::default()).unwrap();
        assert!(!rt.all_halted());
        assert_eq!(rt.host.engine.frame([320, 180]).unwrap()[0].quad[0][0], 28.);
        rt.tick(1, InputFrame::default()).unwrap();
        assert!(rt.all_halted());
        assert_eq!(
            rt.host.engine.frame([320, 180]).unwrap()[0].quad[0][0],
            180.
        );
    }
}
#[cfg(test)]
mod provider_tests {
    use super::*;
    #[test]
    fn siglus_reads_its_scene_through_a_mounted_provider() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("assets")).unwrap();
        let data = serde_json::json!({"schema":2,"name":"provider-siglus","content_revision":"1","canvas":[320,180],"assets":"assets","clients":[{"name":"siglus","adapter":"siglus","game":"fixture","config":{"scene":"pack/scene.scn","format":"scn","string_codec":"plain"}}]});
        let path = tmp.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let mut rt = reference_siglus(&path, &tmp.path().join("state"));
        let id = rt.client_id("siglus").unwrap();
        let mut m = crysirror_core::vfs::MemoryProvider::new();
        m.insert("scene.scn", crysirror_siglus_vm::fixture::demo_scene())
            .unwrap();
        rt.mount_provider(id, "pack", Arc::new(m)).unwrap();
        assert!(!tmp.path().join("assets/pack").exists());
        start_reference_siglus(&mut rt).unwrap();
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["int_stack"],
            serde_json::json!([42])
        );
        assert_eq!(rt.host.engine.frame([320, 180]).unwrap().len(), 1);
        assert!(rt.client_id("nobody").is_err());
    }
}
#[cfg(test)]
mod siglus_pack_tests {
    use super::*;
    use crysirror_siglus_vm::{
        fixture,
        runtime::constants::{cd, fm},
    };
    fn runtime(scene: Vec<u8>, format: &str) -> (tempfile::TempDir, Runtime) {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("assets")).unwrap();
        std::fs::write(t.path().join("assets/scene.bin"), scene).unwrap();
        std::fs::write(t.path().join("assets/native.g00"), fixture::pixel_g00()).unwrap();
        let p = serde_json::json!({"schema":2,"name":"siglus-native","content_revision":"1","canvas":[320,180],"assets":"assets","clients":[{"name":"siglus","adapter":"siglus","game":"native","config":{"scene":"scene.bin","format":format,"string_codec":"plain"}}]});
        let path = t.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
        let rt = reference_siglus(&path, &t.path().join("state"));
        (t, rt)
    }
    #[test]
    fn native_pck_loads_original_scene_metadata_and_g00_through_scoped_host() {
        let (_t, mut r) = runtime(fixture::pack_scene(&fixture::image_scene()), "pck");
        start_reference_siglus(&mut r).unwrap();
        let frame = r.host.engine.frame([320, 180]).unwrap();
        assert_eq!(frame.len(), 1);
        if let crysirror_scene::layer::Paint::Image { asset, .. } = &frame[0].paint {
            let bytes = r.assets.read_for(ClientId(1), asset).unwrap();
            assert!(bytes.starts_with(b"\x89PNG"));
        } else {
            panic!("native G00 must reach common image service")
        };
        let save = r.snapshot().unwrap();
        r.tick(100, InputFrame::default()).unwrap();
        assert!(r.all_halted());
        r.restore(&save).unwrap();
        r.tick(1, InputFrame::default()).unwrap();
        assert!(!r.all_halted());
    }
    #[test]
    fn fresh_native_restore_rebuilds_images_without_advancing_pc_or_wait() {
        let (tmp, mut r) = runtime(fixture::pack_scene(&fixture::image_scene()), "pck");
        start_reference_siglus(&mut r).unwrap();
        let expected = r.inspect()["sessions"][0]["native"].clone();
        let save = r.snapshot().unwrap();
        let mut fresh = reference_siglus(
            &tmp.path().join("project.json"),
            &tmp.path().join("fresh-state"),
        );
        fresh.restore(&save).unwrap();
        assert_eq!(fresh.inspect()["sessions"][0]["native"], expected);
        let frame = fresh.host.engine.frame(fresh.project.canvas).unwrap();
        let crysirror_scene::layer::Paint::Image { asset, .. } = &frame[0].paint else {
            panic!("native image expected")
        };
        let png = fresh
            .assets
            .read_for(ClientId(frame[0].owner), asset)
            .unwrap();
        let image = crysirror_image::decode_standard(&png).unwrap();
        assert_eq!(image.rgba, vec![20, 200, 10, 255]);
    }
    #[test]
    fn image_restore_preserves_live_leases_and_rolls_back_incomplete_uploads() {
        let (tmp, mut r) = runtime(fixture::pack_scene(&fixture::image_scene()), "pck");
        start_reference_siglus(&mut r).unwrap();
        let save = r.snapshot().unwrap();
        let prepared = r.restore_plan().decode(&save).unwrap();
        let name = prepared.machines[0].uploads[0].clone();
        let owner = ClientId(1);
        let live = r.host.published_images.clone();
        let original = live.get(owner, &name).unwrap();
        assert_eq!(original.rgba.as_ref(), &[20, 200, 10, 255]);
        r.set_published_image_budget(4);
        r.restore(&save).unwrap();
        assert!(Arc::ptr_eq(
            &original.rgba,
            &live.get(owner, &name).unwrap().rgba
        ));
        assert_eq!(live.inspect()["bytes"], 4);
        r.snapshot().unwrap();

        let mut fresh = reference_siglus(
            &tmp.path().join("project.json"),
            &tmp.path().join("fresh-state"),
        );
        let before = fresh.inspect()["sessions"].clone();
        let mut corrupt = fresh.restore_plan().decode(&save).unwrap();
        corrupt.machines[0]
            .uploads
            .push("__crysirror/missing.png".to_owned());
        assert!(
            fresh
                .commit_restore(corrupt)
                .unwrap_err()
                .to_string()
                .contains("did not rebuild")
        );
        fresh.set_published_image_budget(3);
        assert!(
            fresh
                .restore(&save)
                .unwrap_err()
                .to_string()
                .contains("leases (bytes)")
        );
        assert_eq!(fresh.inspect()["sessions"], before);
        assert_eq!(fresh.host.published_images.inspect()["resources"], 0);
        assert!(fresh.host.generated.is_empty());
        assert!(fresh.assets.generated_for(owner, &name).unwrap().is_none());
        fresh.set_published_image_budget(4);
        fresh.restore(&save).unwrap();
        assert_eq!(
            fresh.host.published_images.get(owner, &name).unwrap().rgba,
            original.rgba
        );
    }

    #[test]
    fn undeclared_uploads_and_worker_images_still_block_snapshot_and_restore() {
        for worker in [false, true] {
            let (_tmp, mut r) = runtime(fixture::pack_scene(&fixture::image_scene()), "pck");
            start_reference_siglus(&mut r).unwrap();
            let save = r.snapshot().unwrap();
            let name = r.restore_plan().decode(&save).unwrap().machines[0].uploads[0].clone();
            let owner = ClientId(1);
            let extra = if worker {
                let image = r
                    .host
                    .published_image_resource(owner, &name)
                    .unwrap()
                    .unwrap();
                r.host
                    .publish_image_resource(owner, 99, image)
                    .unwrap()
                    .path
            } else {
                r.host
                    .upload_rgba(owner, 99, 1, 1, &[1, 2, 3, 255])
                    .unwrap()
            };
            assert!(r.capture_snapshot().is_err());
            assert!(r.restore(&save).is_err());
            assert!(
                r.host
                    .published_images
                    .get(owner, extra.relative())
                    .is_some()
            );
            assert!(r.host.published_images.get(owner, &name).is_some());
        }
    }

    #[test]
    fn native_gosub_return_unicode_and_branch_execute_original_instruction_paths() {
        let mut b = fixture::SceneBuilder::default();
        b.code.push(cd::GOSUB);
        b.i32(0);
        b.i32(0);
        b.string("原始 VM 🦀");
        b.int(0);
        b.code.push(cd::GOTO_FALSE);
        b.i32(1);
        b.int(-999);
        b.labels.push(b.code.len() as i32);
        b.int(42);
        b.code.push(cd::RETURN);
        b.i32(1);
        b.i32(fm::INT);
        b.labels.push(b.code.len() as i32);
        b.code.push(cd::EOF);
        let (_t, mut r) = runtime(b.finish(), "scn");
        start_reference_siglus(&mut r).unwrap();
        assert!(r.all_halted());
        let d = r.inspect();
        assert_eq!(
            d["sessions"][0]["native"]["int_stack"],
            serde_json::json!([42])
        );
        assert_eq!(
            d["sessions"][0]["native"]["str_stack"],
            serde_json::json!(["原始 VM 🦀"])
        );
    }
    #[test]
    fn unknown_native_opcode_never_reports_success() {
        let mut b = fixture::SceneBuilder::default();
        b.code.push(0xfe);
        let (_t, mut r) = runtime(b.finish(), "scn");
        assert!(start_reference_siglus(&mut r).is_err());
        assert!(r.host.engine.frame([320, 180]).unwrap().is_empty());
    }
    #[test]
    fn bad_native_header_rejected_without_panic() {
        let (_t, mut r) = runtime(vec![0; 4], "pck");
        assert!(start_reference_siglus(&mut r).is_err());
    }
    #[test]
    fn independent_siglus_clients_share_layers_without_aliasing_ids() {
        let (t, mut r) = runtime(fixture::demo_scene(), "scn");
        let mut p = r.project.clone();
        let mut c = p.clients[0].clone();
        c.name = "other".into();
        p.clients.push(c);
        let path = t.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
        r = reference_siglus(&path, &t.path().join("state2"));
        start_reference_siglus(&mut r).unwrap();
        let f = r.host.engine.frame([320, 180]).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].id, f[1].id);
        assert_ne!(f[0].owner, f[1].owner);
    }
}

/// Image metadata handle over the same scoped storage and decoder registry the
/// renderer uses; sizes are cached per handle.
struct SharedImageMetadata {
    text: crysirror_text::TextSystem,
    owner: ClientId,
    tasks: crysirror_tasks::TaskPool,
    memory: Arc<std::sync::atomic::AtomicUsize>,
    storage: Arc<dyn crysirror_core::service::ClientStorage>,
    decoders: crysirror_image::DecoderRegistry,
    prepared: ImagePreparation,
    sizes: std::sync::Mutex<BTreeMap<String, ImageFacts>>,
    pending_metadata: std::sync::Mutex<Option<(String, crysirror_tasks::Task<ImageFacts>)>>,
    ui_metadata_job: std::sync::Mutex<Option<crysirror_tasks::Task<Vec<(String, ImageFacts)>>>>,
    synchronous_image_facts: std::sync::Mutex<Option<(u64, String, ImageFacts)>>,
}
fn read_image_facts(
    asset: &str, storage: &dyn crysirror_core::service::ClientStorage,
    decoders: &crysirror_image::DecoderRegistry, cx: Option<&crysirror_resource::DecodeContext>,
    memory: &Arc<std::sync::atomic::AtomicUsize>,
) -> crysirror_core::Result<ImageFacts> {
    let path = VfsPath::new(crysirror_core::path::Mount::Asset, asset)?;
    let bytes = storage.read(&path)?;
    let decoded_bytes = match crysirror_image::encoded_dimensions_hint(&bytes) {
        Some([w, h]) => crysirror_image::rgba_len(w, h).map_err(|e| Error::Io(e.to_string()))?,
        None => crysirror_image::MAX_DECODED_BYTES,
    };
    let scratch = decoded_bytes.checked_mul(2).and_then(|n| n.checked_add(bytes.len()))
        .ok_or(Error::Limit("image metadata working set"))?;
    let _charge = crate::image_processing::Charge::new(memory.clone(), scratch)?;
    let source = |name: &str| storage.read(&VfsPath::new(crysirror_core::path::Mount::Asset, name)?);
    let image = decoders.decode_with(asset, &bytes, Some(&source), cx, None)
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(([image.width, image.height], image.rgba.chunks_exact(4).all(|p| p[3] == 255),
        *content_hash(&bytes).as_bytes(), crysirror_image::density::dpi(&bytes)))
}
impl SharedImageMetadata {
    fn publish_ui_metadata(&self) -> crysirror_core::Result<()> {
        let ready = {
            let mut slot = self.ui_metadata_job.lock().map_err(|_| Error::Io("UI metadata lock".into()))?;
            let Some(job) = slot.as_mut() else { return Ok(()); };
            match job.try_take() {
                Ok(None) => return Ok(()),
                result => {
                    *slot = None;
                    result.ok().flatten()
                }
            }
        };
        if let Some(ready) = ready {
            let mut sizes = self.sizes.lock().map_err(|_| Error::Io("image metadata lock".into()))?;
            for (name, facts) in ready {
                if sizes.len() >= 4096 { break; }
                sizes.entry(name).or_insert(facts);
            }
        }
        Ok(())
    }
    fn shared_facts(&self, asset: &str) -> crysirror_core::Result<ImageFacts> {
        match self.prepared.facts(self.owner, asset, &self.decoders, true) {
            Ok(Some(facts)) => Ok(facts),
            Ok(None) => Err(Error::Invalid("synchronous image metadata was not ready")),
            Err(Error::Limit("shared image metadata preparation capacity")) => {
                // Callbacks that cannot yield still need the original size
                // lookup when the async asset queue is saturated.
                let (revision, storage) = self.prepared.scoped_storage(self.owner).ok_or(Error::NotFound)?;
                let mut cached = self.synchronous_image_facts.lock()
                    .map_err(|_| Error::Io("image metadata lock".into()))?;
                if let Some((saved, path, facts)) = &*cached {
                    if *saved == revision && path == asset {
                        return Ok(*facts);
                    }
                }
                let facts = read_image_facts(asset, &*storage, &self.decoders, None, &self.memory)?;
                *cached = Some((revision, asset.to_owned(), facts));
                Ok(facts)
            }
            Err(error) => Err(error),
        }
    }

    fn cache_facts(&self, name: String, facts: ImageFacts) -> crysirror_core::Result<()> {
        let mut sizes = self.sizes.lock().map_err(|_| Error::Io("image metadata lock".into()))?;
        if sizes.len() >= 4096 { sizes.clear(); }
        sizes.insert(name, facts);
        Ok(())
    }
}
impl crysirror_core::service::ImageMetadata for SharedImageMetadata {
    fn begin_region_map(
        &self,
        path:&crysirror_core::path::VfsPath,
        minimum:Option<[u32;2]>,
    )->crysirror_core::Result<Box<dyn crysirror_core::region_map::RegionMapQuery>> {
        crate::region_resources::begin(self.owner,path.clone(),minimum,self.storage.clone(),self.tasks.clone(),self.memory.clone())
    }
    fn begin_packed_pixels(
        &self,
        spec: crysirror_core::image_processing::PackedImageSpec,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::begin_packed(
            self.owner,
            spec,
            self.tasks.clone(),
            self.memory.clone(),
        )
    }

    fn begin_bitmap_text(
        &self,
        input: crysirror_core::image_processing::ImageInput,
        spec: crysirror_core::image_processing::BitmapTextSpec,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::bitmap_text::begin(
            self.owner,
            input,
            spec,
            self.text.clone(),
            self.storage.clone(),
            self.decoders.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }

    fn begin_vector_scene(&self,spec:crysirror_core::vector_scene::VectorSceneSpec)->crysirror_core::Result<crysirror_core::image_processing::ImageJob>{
        crate::image_processing::vector_scene::begin(self.owner,spec,self.tasks.clone(),self.memory.clone())
    }
    fn begin_encoded_frame(
        &self,
        spec: crysirror_core::frame_image::EncodedFrameSpec,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::frame_image::begin(
            self.owner,
            spec,
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_encoded(
        &self,
        name: &str,
        bytes: Arc<[u8]>,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::encoded::begin(
            self.owner,
            name,
            bytes,
            self.storage.clone(),
            self.decoders.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_glyph_image(
        &self,
        spec: crysirror_core::image_processing::GlyphImageSpec,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::glyph::begin(
            self.owner,
            spec,
            self.text.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_glyph_image_batch(
        &self,
        spec: crysirror_core::image_processing::GlyphImageBatchSpec,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::image_processing::GlyphImageBatchQuery>>
    {
        crate::image_processing::glyph_batch::begin(
            self.owner,
            spec,
            self.text.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_styled_glyph_image(
        &self,
        spec: crysirror_core::image_processing::StyledGlyphImageSpec,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::glyph::begin_styled(
            self.owner,
            spec,
            self.text.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_encoding_info(
        &self,
        asset: &str,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::image_encoding::ImageEncodingInfoQuery>>
    {
        crate::image_encoding::begin(
            self.owner,
            asset,
            self.storage.clone(),
            self.decoders.clone(),
            self.tasks.clone(),
            self.memory.clone(),
        )
    }
    fn begin_scoped_encoding_info(
        &self,
        path: &crysirror_core::path::VfsPath,
    ) -> crysirror_core::Result<Box<dyn crysirror_core::image_encoding::ImageEncodingInfoQuery>> {
        crate::image_encoding::begin_scoped(
            self.owner, path.clone(), self.storage.clone(), self.decoders.clone(),
            self.tasks.clone(), self.memory.clone(),
        )
    }
    fn fingerprint(&self, asset: &str) -> crysirror_core::Result<[u8; 32]> {
        if shares_image_preparation(asset) {
            return Ok(self.shared_facts(asset)?.2);
        }
        self.size(asset)?;
        self.sizes
            .lock()
            .map_err(|_| Error::Io("image metadata lock".into()))?
            .get(asset)
            .map(|v| v.2)
            .ok_or(Error::NotFound)
    }

    fn begin_process(
        &self,
        input: crysirror_core::image_processing::ImageInput,
        effects: Arc<[u8]>,
    ) -> crysirror_core::Result<crysirror_core::image_processing::ImageJob> {
        crate::image_processing::begin(
            self.owner,
            input,
            effects,
            self.storage.clone(),
            self.decoders.clone(),
            self.tasks.clone(),
            self.memory.clone(),
            Some(self.prepared.clone()),
        )
    }

    fn image_dpi(&self, asset: &str) -> crysirror_core::Result<Option<[f32; 2]>> {
        if shares_image_preparation(asset) {
            return Ok(self.shared_facts(asset)?.3);
        }
        self.size(asset)?;
        self.sizes.lock().map_err(|_| Error::Io("image metadata lock".into()))?
            .get(asset).map(|v| v.3).ok_or(Error::NotFound)
    }
    fn opaque(&self, asset: &str) -> crysirror_core::Result<bool> {
        if shares_image_preparation(asset) {
            return Ok(self.shared_facts(asset)?.1);
        }
        self.size(asset)?;
        self.sizes
            .lock()
            .map_err(|_| Error::Io("image metadata lock".into()))?
            .get(asset)
            .map(|v| v.1)
            .ok_or(Error::NotFound)
    }
    fn trim_image_cache(&self, limit_bytes: usize) {
        self.prepared.trim_images(self.owner, limit_bytes);
        if limit_bytes == 0 {
            if let Ok(mut sizes) = self.sizes.lock() { sizes.clear(); }
        }
    }
    fn prepare_metadata(&self, asset: &str) -> crysirror_core::Result<bool> {
        if shares_image_preparation(asset) {
            return Ok(self.prepared.facts(self.owner, asset, &self.decoders, false)?.is_some());
        }
        self.publish_ui_metadata()?;
        if self.sizes.lock().map_err(|_| Error::Io("image metadata lock".into()))?.contains_key(asset) {
            return Ok(true);
        }
        let mut pending = self.pending_metadata.lock().map_err(|_| Error::Io("metadata task lock".into()))?;
        if let Some((_, job)) = pending.as_mut() {
            let result = job.try_take();
            if matches!(result, Ok(None)) { return Ok(false); }
            let (name, _) = pending.take().unwrap();
            let requested = name == asset;
            match result {
                Ok(Some(facts)) => self.cache_facts(name, facts)?,
                Err(error) if requested => return Err(Error::Io(error.to_string())),
                _ => {}
            }
            if requested { return Ok(true); }
        }
        let (name, storage, decoders, memory, owner) =
            (asset.to_owned(), self.storage.clone(), self.decoders.clone(), self.memory.clone(), self.owner);
        let permit = match self.tasks.reserve() {
            Ok(permit) => permit,
            Err(error) if error.is::<crysirror_tasks::CapacityExceeded>() => return Ok(false),
            Err(error) => return Err(Error::Io(error.to_string())),
        };
        let job = permit.spawn(move |cancel| {
            cancel.check()?;
            let cx = crysirror_resource::DecodeContext::new(owner).with_cancellation(cancel.clone());
            let facts = read_image_facts(&name, &*storage, &decoders, Some(&cx), &memory)?;
            cancel.check()?;
            Ok(facts)
        }).map_err(|e| Error::Io(e.to_string()))?;
        *pending = Some((asset.to_owned(), job));
        Ok(false)
    }
    fn prefetch_ui_metadata(&self, directories: &[&str]) {
        const MAX_DIRECTORIES: usize = 64;
        const MAX_IMAGES: usize = 256;
        let Ok(mut slot) = self.ui_metadata_job.lock() else { return; };
        if slot.is_some() || directories.is_empty() { return; }
        let Ok(permit) = self.tasks.reserve() else { return; };
        let mut pending: VecDeque<_> = directories.iter().take(MAX_DIRECTORIES)
            .map(|dir| (*dir).to_owned()).collect();
        let (storage, decoders, memory, owner) =
            (self.storage.clone(), self.decoders.clone(), self.memory.clone(), self.owner);
        *slot = permit.spawn(move |cancel| {
            let cx = crysirror_resource::DecodeContext::new(owner).with_cancellation(cancel.clone());
            let mut facts = Vec::new();
            let mut visited = 0;
            let mut images = 0;
            while let Some(dir) = pending.pop_front() {
                cancel.check()?;
                visited += 1;
                let Ok(children) = storage.list(crysirror_core::path::Mount::Asset, &dir) else { continue; };
                for name in children {
                    cancel.check()?;
                    let path = format!("{dir}/{name}");
                    if name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("png")) {
                        images += 1;
                        if let Ok(item) = read_image_facts(&path, &*storage, &decoders, Some(&cx), &memory) {
                            facts.push((path, item));
                        }
                        if images >= MAX_IMAGES { return Ok(facts); }
                    } else if !name.contains('.') && visited + pending.len() < MAX_DIRECTORIES {
                        pending.push_back(path);
                    }
                }
            }
            Ok(facts)
        }).ok();
    }
    fn size(&self, asset: &str) -> crysirror_core::Result<[u32; 2]> {
        if shares_image_preparation(asset) {
            return Ok(self.shared_facts(asset)?.0);
        }
        if let Some(facts) = self.sizes.lock().map_err(|_| Error::Io("image metadata lock".into()))?.get(asset) {
            return Ok(facts.0);
        }
        let facts = read_image_facts(asset,&*self.storage,&self.decoders,None,&self.memory)?;
        self.cache_facts(asset.to_owned(), facts)?;
        Ok(facts.0)
    }
}

/// The content address of a generated upload. Large inputs are hashed on
/// all cores where threads exist; the digest equals `blake3::hash`.
fn content_hash(bytes: &[u8]) -> blake3::Hash {
    #[cfg(not(any(target_arch = "wasm32", target_os = "horizon", target_os = "vita")))]
    if bytes.len() >= 1 << 20 {
        return blake3::Hasher::new().update_rayon(bytes).finalize();
    }
    blake3::hash(bytes)
}

#[cfg(test)]
#[test]
fn content_hash_matches_serial_blake3() {
    let bytes: Vec<u8> = (0..(3usize << 20) + 17).map(|i| (i * 31 % 251) as u8).collect();
    assert_eq!(content_hash(&bytes), blake3::hash(&bytes));
    assert_eq!(content_hash(&bytes[..99]), blake3::hash(&bytes[..99]));
}
