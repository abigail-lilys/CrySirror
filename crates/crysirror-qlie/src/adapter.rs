//! Thin QLIE semantic bridge. All retained images, draw trees, interpolation,
//! media clocks and audio voices are owned by CrySirror's shared services.
use crate::{
    expression::Value,
    machine::{Machine, ThreadKind},
    program::{Instruction, Program},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame, UploadedImage},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use crysirror_tasks::{Task, TaskPool};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
mod abmp_native;
mod animated_transition;
mod animation;
mod animation_clock;
mod camera;
mod clip;
mod cfg_settings;
mod capture;
mod dialogs;
mod files;
mod filters;
mod generator;
mod glyph_pictures;
mod image_native;
mod gesture_guide;
mod input_device;
mod keys;
mod math;
mod minor_kinds;
mod misc_native;
mod message;
mod native_motion;
mod native_wait;
mod objects;
mod text_statements;
mod pointer_pick;
mod render;
mod replacement;
mod reset;
mod resources;
mod save_metadata;
mod reg;
mod save_state;
mod sdat;
mod rule_prepare;
mod snd_native;
mod sound_filters;
mod sys_native;
mod native_system_data;
mod system_data;
mod theora_native;
mod thread;
mod visual;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub script: String,
    pub canvas: [u32; 2],
    pub assets: BTreeMap<String, String>,
    /// Original script parameters, distinct from the desktop host CLI flags.
    #[serde(default)]
    pub parameters: Vec<String>,
    /// The original executable in the game folder (ParamStr(0)), if found.
    #[serde(default)]
    pub executable: Option<String>,
    /// Loose asset paths in the game folder that shadow packed archive entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loose_overrides: Vec<String>,
    /// Read-only, game-relative source for an empty local SystemData profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc_system_data_path: Option<String>,
}
#[derive(Default)]
struct EmbeddedMedia {
    id: u32,
    path: String,
    native_ms: u64,
    clock_ms: u64,
}
#[derive(Default)]
struct Object {
    thread: ThreadKind,
    native_position: Option<native_motion::Position>,
    kind: String,
    layer: u32,
    created: bool,
    visible: bool,
    position: [i32; 3],
    locked: bool,
    properties: BTreeMap<String, Vec<Value>>,
    lines: Vec<String>,
    table: BTreeMap<String, String>,
    regex_rules: BTreeMap<String, regex::Regex>,
    asset: Option<String>,
    bundle: Option<resources::Bundle>,
    images: Vec<Option<UploadedImage>>,
    originals: BTreeMap<usize, UploadedImage>,
    preparing: bool,
    pending_blob: Option<(String, Arc<[u8]>)>,
    motion: usize,
    /// A button state transition found no matching motion in the bundle; the
    /// compatibility fallback chain was reported once already.
    motion_fallback_warned: bool,
    started: u64,
    offset: u64,
    children: Vec<u32>,
    published_children: Vec<serde_json::Value>,
    ui_rect: Option<[f32; 4]>,
    channel: u32,
    gain: f32,
    media: Option<u32>,
    embedded_media: BTreeMap<usize, EmbeddedMedia>,
    skip_flags: [bool; 32],
    jump_targets: BTreeMap<u8, u8>,
    animation_clocks: BTreeMap<usize, animation_clock::Clock>,
    events: BTreeMap<(usize, usize, usize), (usize, u64)>,
    // Pending publication belongs to a native channel, so a stop event can
    // cancel its decoder before it publishes a late, unwanted voice.
    audio_tickets: BTreeMap<u64, u32>,
    audio_channels: BTreeSet<u32>,
    wave_channel: Option<u32>,
    wave_multiplier: Option<f32>,
    hit_bounds: Option<[f32; 4]>,
    hit_mask: Option<crysirror_scene::ui::WidgetHitMask>,
    hit_mask_job: Option<(String, Task<crysirror_scene::ui::WidgetHitMask>)>,
    hit_mask_key: Option<Vec<(String, [[u32; 2]; 4])>>,
    hit_mask_plane_key: Option<Vec<String>>,
    hit_mask_sources: BTreeMap<String, crysirror_scene::ui::WidgetHitMask>,
    hit_mask_bounds: Option<[f32; 4]>,
    /// Last layer spec the owning bar submitted for this part. `put` cancels
    /// motions, so an unchanged part must not be re-published every frame.
    part_spec: Option<serde_json::Value>,
    /// Restored ABMP embedded-media clocks per image slot: (native sample
    /// ms, decoder clock ms). Consumed by the next decoder open so playback
    /// resumes the saved clock instead of restarting at zero.
    media_resume: BTreeMap<usize, (u64, u64)>,
    /// Restored theora decoder resume (position ms, paused) consumed by the
    /// restore Media phase.
    theora_resume: Option<(u64, bool)>,
    /// Hit-mask source planes still to rebuild from restored images.
    hit_mask_rebuild: Vec<String>,
    draw_images: BTreeMap<(usize, usize, usize), render::DrawImage>,
    button_state: (bool, bool, u32),
    ui_registered: bool,
    layer_visible: Option<bool>,
    ui_visible: Option<bool>,
    ui_enabled: Option<bool>,
    ui_bar_value: Option<u32>,
    /// Last camera parent issued for this object's anchor proxy; a repeat
    /// frame re-issues `set_parent` only when the selection changes (C30).
    anchor_parent: Option<u32>,
    message: Option<message::Message>,
    generator: Option<generator::Group>,
    capture_views: BTreeMap<usize, serde_json::Value>,
    colour: Option<[u8; 3]>,
}
#[derive(Clone, Serialize, Deserialize)]
struct StopWait {
    label: String,
    deadline: Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
enum Wait {
    Clock(u64),
    Stop(StopWait),
    FixedClock(u64),
    /// time,ms[,label]: absolute host deadline of the reader clock target.
    Time { deadline: u64, label: String },
    /// sndt,channel,ms[,label].
    Sound { channel: i32, until: i32, label: String },
    /// msg: any message of this thread still revealing.
    Message,
    /// btn[,ms].
    Button { deadline: Option<u64> },
    /// wav,channel.
    Wave { channel: i32 },
}
#[derive(Clone, Serialize, Deserialize)]
struct FrameEvent {
    depth: usize,
    wait: Option<Wait>,
    poll: Option<(usize, StopWait)>,
    scope: String,
    selection: Vec<String>,
    scope_next: usize,
}
pub struct QlieVm {
    host_thread: ThreadKind,
    suspended_host: Option<thread::HostContext>,
    cross_host: Option<thread::HostContext>,
    system_root: bool,
    system_input_active: bool,
    game_pause_ms: Option<u64>,
    /// Monotonic engine tick index for structured load instrumentation.
    frame_counter: u64,
    /// Monotonic presentation tick. The frame fingerprint salts a pending
    /// hit-mask job with it, so a frame waiting for that worker stays hot.
    frame_tick: u64,
    /// Last presented frame's input fingerprint: a matching sample skips the
    /// object traversal, the collision pass and the bar republication.
    frame_inputs: Option<u64>,
    paused_random: Option<animation_clock::RandomTable>,
    client: ClientId,
    config: Config,
    pool: TaskPool,
    boot: Option<Task<resources::Prepared>>,
    translation: crysirror_translation::qlie::Patch,
    machine: Option<Machine>,
    text: BTreeMap<String, String>,
    objects: BTreeMap<String, Object>,
    next_layer: u32,
    next_image: u32,
    load: Option<(String, Task<resources::Loaded>)>,
    image_job: Option<(String, crysirror_core::image_processing::ImageJob)>,
    /// Decoded ABMP templates and standalone blobs reused by later objects,
    /// save restore and repeated scene rebuilds.
    bundle_cache: BTreeMap<String, Arc<resources::Bundle>>,
    bundle_cache_bytes: usize,
    blob_cache: BTreeMap<String, Arc<[u8]>>,
    blob_cache_bytes: usize,
    /// Decoded image resources keyed by `(asset path, physical slot)`.
    /// Replacements use `usize::MAX` as their slot.
    image_cache: BTreeMap<(String, usize), visual::CachedImage>,
    image_cache_bytes: usize,
    image_cache_order: std::collections::VecDeque<(String, usize)>,
    /// Reference count for shared published `UploadedImage` paths across
    /// objects' `images`/`originals` slots and `image_cache`.
    published_image_refs: BTreeMap<String, usize>,
    /// Shared decoded hit-mask coverage planes keyed by published image path.
    hit_mask_plane_cache: BTreeMap<String, crysirror_scene::ui::WidgetHitMask>,
    hit_mask_plane_bytes: usize,
    hit_mask_plane_order: std::collections::VecDeque<String>,
    /// Concurrent member decodes for the object whose image is being loaded.
    image_batch: Vec<visual::ImageBatchJob>,
    image_batch_cursor: usize,
    image_batch_owner: Option<String>,
    /// Wall time the current object image load began, for the done line.
    image_batch_started: Option<u64>,
    /// Concurrent `\l` slot-override loads/decodes.
    slot_override_batch: Vec<visual::SlotOverrideJob>,
    /// In-flight nested `.b` replacement decode state for `\li,slot,"child.b"`.
    pending_nested_replace: Option<visual::PendingNestedReplace>,
    /// A `\l` slot binding is waiting for its animation bundle to finish; skip
    /// the per-frame slot scan when no binding was recorded.
    slot_overrides_dirty: bool,
    glyph_sheet: Option<glyph_pictures::SheetJob>,
    sound_scan: Option<(String, Task<f64>)>,
    /// Reader clock origins (time), game and system readers.
    script_clock: [u64; 2],
    /// msd records of non-running frames, by stack index.
    frame_waits: BTreeMap<usize, native_wait::Record>,
    /// Button clicked while a btn wait runs.
    button_clicked: Option<String>,
    thread_image: Option<(String, u32, crysirror_core::image_processing::ImageJob)>,
    pack_slots: BTreeSet<u32>,
    filter_job: Option<filters::Preparation>,
    wait: Option<Wait>,
    input: InputFrame,
    initialized: bool,
    capture: bool,
    second_capture: bool,
    // Native TImoGraphic +77==1 is a captured buffer awaiting a fade, distinct
    // from the lifetime of the engine Canvas allocation and a running fade.
    capture_waiting: bool,
    effect_priority: i32,
    effect_clock: bool,
    rule_fade: Option<(String, f32, bool)>,
    animated_fade: Option<u64>,
    audio_ticket: Option<u64>,
    audio_seek: Option<(String, u64)>,
    api_calls: u64,
    error: Option<String>,
    stop_poll: Option<(usize, StopWait)>,
    media_ids: BTreeSet<u32>,
    file_query: Option<(String, Task<(bool, Option<(String, BTreeSet<String>)>)>)>,
    file_operation: Option<files::Pending>,
    list_io: Option<files::ListIo>,
    save_query: Option<(String, Task<save_metadata::ReadOutcome>)>,
    save_slot_cache: BTreeMap<String, save_metadata::SlotCacheEntry>,
    save_slot_cache_bytes: usize,
    save_slot_cache_order: std::collections::VecDeque<String>,
    save_dir_cache: BTreeMap<String, BTreeSet<String>>,
    skip_until: u64,
    frame_event: Option<FrameEvent>,
    last_frame_event: Option<u64>,
    next_object_collection: u64,
    button_callbacks: std::collections::VecDeque<String>,
    last_tick_ms: Option<u64>,
    tick_ms: u64,
    selection: Vec<String>,
    scope_next: usize,
    read_lines: BTreeSet<(String, usize)>,
    last_read: bool,
    dialog: Option<dialogs::TextDialog>,
    choice: Option<dialogs::ChoiceDialog>,
    file_dialog: Option<dialogs::FilePending>,
    url_request: Option<misc_native::UrlRequest>,
    color_dialog: Option<dialogs::ColorDialog>,
    unavailable: BTreeSet<String>,
    random: Option<animation_clock::RandomTable>,
    math_random: Option<[crysirror_core::random::Mt19937; 2]>,
    random_seed: Option<Box<dyn crysirror_core::service::SessionSeedQuery>>,
    /// mdat/tdat memory-save stores (TImoObjectDataStackSave).
    stacks: BTreeMap<String, save_state::StackStore>,
    rebuild: Option<save_state::Rebuild>,
    /// The load being driven was rolled back to the pre-load scene: its native
    /// completion must answer ResultInt 0, never the success of the recovery.
    load_rolled_back: bool,
    save_job: Option<save_metadata::SaveJob>,
    system_data: system_data::State,
    swipe: crysirror_core::pointer_swipe::SwipeTracker,
    /// Config.txt pairs for engine settings read before cfg is first used.
    boot_settings: Option<BTreeMap<String, String>>,
    keys: keys::NativeKeys,
    /// 708048 request byte: a system label call after the input pass.
    system_request: Option<thread::Callback>,
    halt_requested: bool,
    /// sys\hdr output limiter [min, max, gain, attack, release].
    limiter: Option<[i32; 5]>,
    misc_io: Option<misc_native::MiscPending>,
    sdat_io: Option<sdat::SdatPending>,
    clip_io: Option<clip::ClipPending>,
    registry: reg::Registry,
    png_pool: BTreeSet<String>,
    gesture_guide: gesture_guide::GestureGuide,
    id_counter: u64,
    /// Process-wide native strings (sys fc, form caption).
    global_strings: BTreeMap<String, String>,
    input_device: input_device::InputDevice,
    /// Native `\ds` pointer-proximity display-space gate and touch wake/collapse
    /// latch (see `thread::DisplaySpaceState`).
    display_space: thread::DisplaySpaceState,
    /// Anchor object id -> proxy layer carrying only its transform (5D1644).
    anchor_proxies: BTreeMap<String, u32>,
    /// Transformed (filtered) sound preparation: ticket and owning object.
    audio_resource: Option<(u64, String)>,
    /// Running 6B9010 case-10 mosaic transition (its priority).
    mosaic: Option<i32>,
    rule_preparation: rule_prepare::RulePreparation,
    colour_flash: bool,
}
fn valid_asset_catalog_mapping(logical: &str, actual: &str) -> Result<bool> {
    let canonical_actual = crate::program::canonical(actual)?;
    if canonical_actual == logical {
        return Ok(true);
    }
    if !canonical_actual.is_ascii() {
        for alt in [
            crate::program::sjis_filename(&canonical_actual),
            crate::program::gbk_filename(&canonical_actual),
        ]
        .into_iter()
        .flatten()
        {
            if crate::program::canonical(&alt).ok().as_deref() == Some(logical) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
impl QlieVm {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        ensure!(
            config.canvas.iter().all(|v| *v > 0 && *v <= 8192) && config.assets.len() <= 65536,
            "QLIE config limits"
        );
        ensure!(
            config.parameters.len() <= 256 && config.parameters.iter().all(|p| p.len() <= 16384),
            "QLIE parameter budget"
        );
        VfsPath::new(Mount::Asset, &config.script)?;
        if let Some(path) = &config.pc_system_data_path {
            VfsPath::new(Mount::Asset, path).context("QLIE PC SystemData asset path")?;
        }
        for (path, value) in &config.assets {
            ensure!(
                valid_asset_catalog_mapping(path, value)?,
                "QLIE resource catalog key"
            );
            VfsPath::new(Mount::Asset, value)?;
        }
        Ok(Self {
            host_thread: ThreadKind::Game,
            suspended_host: None,
            cross_host: None,
            system_root: false,
            system_input_active: false,
            game_pause_ms: None,
            frame_counter: 0,
            frame_tick: 0,
            frame_inputs: None,
            paused_random: None,
            client,
            config,
            pool: TaskPool::new("qlie-resource", 4, 32)?,
            boot: None,
            translation: Default::default(),
            machine: None,
            text: BTreeMap::new(),
            objects: BTreeMap::new(),
            next_layer: 2,
            next_image: 0,
            load: None,
            image_job: None,
            bundle_cache: BTreeMap::new(),
            bundle_cache_bytes: 0,
            blob_cache: BTreeMap::new(),
            blob_cache_bytes: 0,
            image_cache: BTreeMap::new(),
            image_cache_bytes: 0,
            image_cache_order: std::collections::VecDeque::new(),
            published_image_refs: BTreeMap::new(),
            hit_mask_plane_cache: BTreeMap::new(),
            hit_mask_plane_bytes: 0,
            hit_mask_plane_order: std::collections::VecDeque::new(),
            image_batch: Vec::new(),
            image_batch_cursor: 0,
            image_batch_owner: None,
            image_batch_started: None,
            slot_override_batch: Vec::new(),
            pending_nested_replace: None,
            slot_overrides_dirty: false,
            glyph_sheet: None,
            sound_scan: None,
            script_clock: [0; 2],
            frame_waits: BTreeMap::new(),
            button_clicked: None,
            thread_image: None,
            pack_slots: BTreeSet::new(),
            filter_job: None,
            wait: None,
            input: InputFrame::default(),
            initialized: false,
            capture: false,
            second_capture: false,
            capture_waiting: false,
            effect_priority: 65535,
            effect_clock: false,
            rule_fade: None,
            animated_fade: None,
            audio_ticket: None,
            audio_seek: None,
            api_calls: 0,
            error: None,
            stop_poll: None,
            media_ids: BTreeSet::new(),
            file_query: None,
            file_operation: None,
            list_io: None,
            save_query: None,
            save_slot_cache: BTreeMap::new(),
            save_slot_cache_bytes: 0,
            save_slot_cache_order: std::collections::VecDeque::new(),
            save_dir_cache: BTreeMap::new(),
            skip_until: 0,
            frame_event: None,
            last_frame_event: None,
            next_object_collection: 0,
            button_callbacks: std::collections::VecDeque::new(),
            last_tick_ms: None,
            tick_ms: 0,
            selection: vec![],
            scope_next: 0,
            read_lines: BTreeSet::new(),
            last_read: false,
            dialog: None,
            choice: None,
            file_dialog: None,
            url_request: None,
            color_dialog: None,
            unavailable: BTreeSet::new(),
            random: None,
            math_random: None,
            random_seed: None,
            stacks: BTreeMap::new(),
            rebuild: None,
            load_rolled_back: false,
            save_job: None,
            system_data: Default::default(),
            swipe: Default::default(),
            boot_settings: None,
            keys: Default::default(),
            system_request: None,
            halt_requested: false,
            limiter: None,
            misc_io: None,
            sdat_io: None,
            clip_io: None,
            registry: Default::default(),
            png_pool: BTreeSet::new(),
            gesture_guide: Default::default(),
            id_counter: 0,
            global_strings: BTreeMap::new(),
            input_device: Default::default(),
            display_space: Default::default(),
            anchor_proxies: BTreeMap::new(),
            audio_resource: None,
            mosaic: None,
            rule_preparation: Default::default(),
            colour_flash: false,
        })
    }
    fn submit(&mut self, h: &mut dyn HostServices, batch: serde_json::Value) -> Result<()> {
        h.submit_engine(self.client, 1, &serde_json::to_vec(&batch)?)?;
        self.api_calls += 1;
        Ok(())
    }
    /// Absorb a failed asset acquisition or decode: the native object keeps its
    /// identity but stays empty, the story continues, and the gap is reported
    /// once in the engine log and retained for `diagnostics`.
    pub(super) fn degrade_asset(&mut self, kind: &str, path: &str, error: impl std::fmt::Display) {
        let gap = format!("{kind}/{path}");
        if self.unavailable.insert(gap) {
            log::warn!("QLIE {kind} '{path}' unavailable, continuing without it: {error}");
        }
    }
    /// Asset loads keep the requested name when the packed catalog has no
    /// stored spelling for it: the worker reports the absence and the caller
    /// degrades the object locally instead of ending the run.
    fn resolve(&self, m: &Machine, name: &str) -> Result<String> {
        if let Some(actual) = self.resolve_catalog(m, name)? {
            return Ok(actual);
        }
        crate::program::canonical(name)
            .with_context(|| format!("QLIE resource name {name} at {}", m.frame.path))
    }
    /// Catalog mapping only (composed kana, case or storage spelling). `fexs`
    /// needs this strict form to answer whether the pack owns the name.
    fn resolve_catalog(&self, m: &Machine, name: &str) -> Result<Option<String>> {
        for logical in self.resource_candidates(m, name)? {
            if let Some(actual) = self.config.assets.get(&logical) {
                return Ok(Some(actual.clone()));
            }
        }
        Ok(None)
    }
    fn continuation_pending(&self) -> bool {
        self.load.is_some()
            || self.image_job.is_some()
            || !self.image_batch.is_empty()
            || !self.slot_override_batch.is_empty()
            || self.pending_nested_replace.is_some()
            || self.glyph_sheet.is_some()
            || self.sound_scan.is_some()
            || self.thread_image.is_some()
            || self.filter_job.is_some()
            || self.audio_ticket.is_some()
            || self.audio_seek.is_some()
            || self.audio_resource.is_some()
            || self.file_query.is_some()
            || self.save_query.is_some()
            || self.file_operation.is_some()
            || self.list_io.is_some()
            || self.misc_io.is_some()
            || self.url_request.is_some()
            || self.sdat_io.is_some()
            || self.clip_io.is_some()
            || self.rule_preparation.is_pending()
            || self.save_job.is_some()
            || self.rebuild.is_some()
            || self.objects.values().any(|o| o.preparing)
    }
    fn wait_yield(&self, now: u64) -> Option<VmYield> {
        self.wait.as_ref().map(|wait| match wait {
            Wait::Clock(t) | Wait::FixedClock(t) => VmYield::WaitUntil((*t).min(now + 1)),
            Wait::Stop(_) => VmYield::WaitUntil(now + 1),
            Wait::Button { deadline: Some(t) } => VmYield::WaitUntil((*t).min(now + 1)),
            Wait::Time { deadline, .. } => VmYield::WaitUntil((*deadline).min(now + 1)),
            _ => VmYield::WaitUntil(now + 1),
        })
    }
    fn resolve_movie_catalog(&self, m: &Machine, name: &str) -> Result<Option<String>> {
        if let Some(actual) = self.resolve_catalog(m, name)? {
            return Ok(Some(actual));
        }
        if name.is_empty() {
            return Ok(None);
        }
        // Native standalone movie loaders (BIMAN 513464/517F14) and \fexs
        // (6D8434) search the installed movie directory in addition to FilePack
        // resources. The script's path manager remains ordered; no arbitrary
        // basename match.
        let mut candidates: Vec<String> = ["GameData/Movie", "Movie"]
            .into_iter()
            .filter_map(|directory| crate::program::canonical(&format!("{directory}/{name}")).ok())
            .collect();
        // Chinese repacks transcode filenames between CP932 and GBK across
        // scripts/archives/loose folders; after exact/resource candidates miss,
        // try standalone movie folders under transcoded spellings too.
        if !name.is_ascii() {
            for transcoded in [
                crate::program::gbk_filename(name),
                crate::program::sjis_filename(name),
            ]
            .into_iter()
            .flatten()
            {
                for base in ["GameData/Movie", "Movie"] {
                    if let Ok(logical) = crate::program::canonical(&format!("{base}/{transcoded}")) {
                        candidates.push(logical);
                    }
                }
            }
        }
        for logical in candidates {
            if let Some(actual) = self.config.assets.get(&logical) {
                return Ok(Some(actual.clone()));
            }
        }
        Ok(None)
    }
    fn resolve_movie(&self, m: &Machine, name: &str) -> Result<String> {
        if let Some(actual) = self.resolve_movie_catalog(m, name)? {
            return Ok(actual);
        }
        crate::program::canonical(name)
            .with_context(|| format!("QLIE movie name {name} at {}", m.frame.path))
    }
    /// A process halt ends any System reader too: reset the input owner and
    /// the paused game clocks so a later boot in the same host starts clean
    /// (audit E5; the thrd 0 path resets separately).
    pub(super) fn reset_system_input_on_halt(&mut self) {
        if self.system_input_active {
            self.system_input_active = false;
            self.game_pause_ms = None;
            self.paused_random = None;
        }
    }
    fn pending_system_button(&self) -> bool {
        self.button_callbacks
            .front()
            .and_then(|id| self.objects.get(id))
            .is_some_and(|object| {
                object
                    .properties
                    .get("us")
                    .and_then(|values| values.get(2))
                    .map(Value::text)
                    .is_none_or(|file| !file.eq_ignore_ascii_case("self"))
            })
    }
    fn consume_engine_reset(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<bool> {
        if !self
            .system_request
            .as_ref()
            .is_some_and(|cb| cb.action == "engine_reset")
        {
            return Ok(false);
        }
        let callback = self.system_request.take().unwrap();
        self.reset_engine(h, m, &callback.label, &callback.file)?;
        Ok(true)
    }
    fn run(&mut self, h: &mut dyn HostServices, budget: u32) -> Result<VmYield> {
        if self.random.is_none() {
            use crysirror_core::service::{SessionSeedSource, SessionSeedState};
            if self.random_seed.is_none() {
                self.random_seed =
                    Some(h.begin_session_seed(self.client, SessionSeedSource::Os { words: 1 })?);
            }
            match self.random_seed.as_mut().unwrap().poll()? {
                SessionSeedState::Pending => return Ok(VmYield::WaitUntil(h.now_ms() + 1)),
                SessionSeedState::Ready(seed) => {
                    ensure!(
                        seed.client == self.client && seed.words.len() == 1,
                        "QLIE random seed ownership"
                    );
                    self.random = Some(animation_clock::RandomTable::new(seed.words[0]));
                    self.math_random = Some(core::array::from_fn(|_| {
                        crysirror_core::random::Mt19937::new(seed.words[0])
                    }));
                    self.random_seed = None;
                }
                SessionSeedState::Failed(error) => bail!("QLIE random seed: {error}"),
                SessionSeedState::Cancelled => bail!("QLIE random seed cancelled"),
            }
        }
        if self.machine.is_none() {
            if self.boot.is_none() {
                let storage = h.storage(self.client)?;
                let assets = self.config.assets.clone();
                self.boot = Some(
                    self.pool
                        .spawn(move |cancel| resources::prepare(storage, &assets, &cancel))?,
                );
            }
            let Some(prepared) = self.boot.as_mut().unwrap().try_take()? else {
                return Ok(VmYield::WaitUntil(h.now_ms() + 1));
            };
            self.machine = Some(Machine::new(prepared.programs, &self.config.script)?);
            self.translation = prepared.translation;
            self.text = prepared.text;
            self.pack_slots = prepared.pack_slots;
            self.boot = None;
            return Ok(VmYield::BudgetExhausted);
        }
        if !self.system_data.loaded {
            // 6E633C -> 6D5904 loads SystemData before startup.s executes.
            let mut m = self.machine.take().unwrap();
            let ready = self.poll_system_data_boot(h, &mut m);
            self.machine = Some(m);
            if !ready? {
                return Ok(VmYield::WaitUntil(h.now_ms() + 1));
            }
        }
        if !self.initialized {
            self.submit(h,json!({"layers":[{"op":"put","layer":{"id":1,"rect":[0,0,self.config.canvas[0],self.config.canvas[1]],"transform":{"z":1000,"canvas_projection":{"plane":1000,"near":50,"far":5000,"near_clamp":true,"affine_uv":true}},"paint":{"kind":"solid","color":[0,0,0,0]}}}]}))?;
            self.put_thread_ui_root(h, ThreadKind::Game)?;
            self.script_clock = [h.now_ms(); 2];
            self.initialized = true;
        }
        if !(self.rebuild.is_some() && self.host_thread == ThreadKind::Game) {
            self.update_visuals(h)?;
        }
        let mut m = self.machine.take().unwrap();
        // A scheduler quantum can end after a pure control transfer, before
        // the next syscall has refreshed the host's selected-object cache.
        self.selection = m.frame.selection.clone();
        m.scope = self
            .selection
            .get(self.scope_next)
            .or_else(|| self.selection.first())
            .cloned()
            .unwrap_or_default();
        let result = (|| {
            if self.consume_engine_reset(h, &mut m)? {
                return Ok(VmYield::WaitUntil(h.now_ms() + 1));
            }
            // A save load initiated on GameThread replaces `m.frame` as soon as
            // `begin_restore` runs, so subsequent ticks can no longer retry the
            // original `dat\l` instruction. Drive the rebuild queue here before
            // dispatching events or executing the resumed continuation.
            if self.rebuild.is_some() && m.thread_kind() == ThreadKind::Game {
                if !self.poll_load_rebuild(h, &mut m)? {
                    return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                }
                self.update_visuals(h)?;
                self.selection = m.frame.selection.clone();
                m.scope = self
                    .selection
                    .get(self.scope_next)
                    .or_else(|| self.selection.first())
                    .cloned()
                    .unwrap_or_default();
            }
            if m.executed >= self.next_object_collection && m.object_types.len() > 256 {
                self.collect_objects(h, &mut m)?;
                self.next_object_collection = m.executed.saturating_add(16384);
            }
            let system_button_pending = self.pending_system_button();
            let system_request_pending = self.system_request.is_some();
            // A queued button callback or scripted system request must not wait
            // behind the frame-event budget: at most one dispatch happens per
            // millisecond, and the per-frame event is due again on every one of
            // them, so `eve:onframe` would own every slot while it sits pending.
            let priority_due = system_button_pending
                || !self.button_callbacks.is_empty()
                || system_request_pending;
            if (self.frame_event.is_none() || system_button_pending || system_request_pending)
                && self.cross_host.is_none()
                && dispatch_slot_open(priority_due, self.last_frame_event == Some(h.now_ms()))
                && !self.continuation_pending()
            {
                // A pending button callback outranks the per-frame event. Both
                // share the single "once per millisecond" dispatch slot below,
                // so draining the per-frame event first starves a system button
                // for as long as `eve:onframe` stays registered: the click only
                // surfaced when some later input happened to consume the slot
                // on a millisecond the frame event had already run. Serving the
                // click first keeps `Wait::Stop` + `eve:onframe` responsive.
                let callback = if let Some(id) = self.button_callbacks.pop_front() {
                    if let Some(o) = self.objects.get(&id) {
                        for i in 0..4 {
                            m.thread_globals_mut().insert(
                                format!("resultbtnstr[{i}]"),
                                o.properties
                                    .get("us")
                                    .and_then(|v| v.get(i))
                                    .cloned()
                                    .unwrap_or(Value::Text(String::new())),
                            );
                            m.thread_globals_mut().insert(
                                format!("resultbtnint[{i}]"),
                                o.properties
                                    .get("ui")
                                    .and_then(|v| v.get(i))
                                    .cloned()
                                    .unwrap_or(Value::Int(0)),
                            );
                        }
                        let strings = o.properties.get("us").cloned().unwrap_or_default();
                        let label = strings.get(1).map(Value::text).unwrap_or_default();
                        let file = strings
                            .get(2)
                            .map(Value::text)
                            .filter(|s| !s.is_empty() && s != "self")
                            .unwrap_or_else(|| {
                                o.properties
                                    .get("callback_file")
                                    .and_then(|v| v.first())
                                    .map(Value::text)
                                    .unwrap_or_default()
                            });
                        Some(thread::Callback {
                            action: strings
                                .first()
                                .map(Value::text)
                                .unwrap_or_default()
                                .to_ascii_lowercase(),
                            label,
                            file,
                            same_reader: strings
                                .get(2)
                                .map(Value::text)
                                .is_some_and(|v| v.eq_ignore_ascii_case("self")),
                        })
                    } else {
                        None
                    }
                } else if let Some(callback) = self.system_request.take() {
                    self.dispatch_system_request(h, &mut m, callback)?;
                    self.scope_next = 0;
                    m.scope.clear();
                    None
                } else if let Some(callback) = self.key_callback(&m)? {
                    Some(callback)
                } else if let Some(callback) = self.due_timer(&m) {
                    Some(callback)
                } else {
                    self.objects
                        .get(&Self::builtin("sys", m.thread_kind()))
                        .and_then(|o| o.properties.get("eve:onframe"))
                        .map(|event| thread::Callback {
                            action: String::new(),
                            label: event.first().map(Value::text).unwrap_or_default(),
                            file: event.get(1).map(Value::text).unwrap_or_default(),
                            same_reader: true,
                        })
                };
                if let Some(callback) = callback.filter(thread::Callback::has_entry) {
                    self.dispatch_callback(h, &mut m, callback)?;
                }
            }
            if !self.continuation_pending() {
                if let Some(yielded) = self.poll_wait(h, &mut m)? {
                    return Ok(yielded);
                }
            }
            for _ in 0..budget {
                let Some(ins) = m.current()? else {
                    if m.return_call()? {
                        self.apply_frame_wait(h, &mut m)?;
                        self.finish_thread_call(h, &m)?;
                        if let Some(yielded) = self.finish_frame_event(h, &mut m)? {
                            return Ok(yielded);
                        }
                        if let Some((depth, label)) = &self.stop_poll {
                            if m.stack.len() == *depth {
                                self.wait = Some(Wait::Stop(label.clone()));
                                self.stop_poll = None;
                                return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                            }
                        }
                        if let Some(yielded) = self.wait_yield(h.now_ms()) {
                            return Ok(yielded);
                        }
                        continue;
                    }
                    if self.consume_engine_reset(h, &mut m)? {
                        return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                    }
                    if let Some(callback) = self.system_request.take() {
                        self.dispatch_system_request(h, &mut m, callback)?;
                        self.selection = m.frame.selection.clone();
                        self.scope_next = 0;
                        m.scope = self.selection.first().cloned().unwrap_or_default();
                        continue;
                    }
                    self.reset_system_input_on_halt();
                    return Ok(VmYield::Halted);
                };
                let context = format!(
                    "QLIE {}:{} pc={} \\{} {:?}",
                    m.frame.path, ins.line, m.frame.pc, ins.op, ins.args
                );
                if m.control(&ins).with_context(|| context.clone())? {
                    self.apply_frame_wait(h, &mut m)?;
                    self.finish_thread_call(h, &m)?;
                    if let Some(yielded) = self.finish_frame_event(h, &mut m)? {
                        return Ok(yielded);
                    }
                    if let Some((depth, label)) = &self.stop_poll {
                        if m.stack.len() == *depth {
                            self.wait = Some(Wait::Stop(label.clone()));
                            self.stop_poll = None;
                            return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                        }
                    }
                    if let Some(yielded) = self.wait_yield(h.now_ms()) {
                        return Ok(yielded);
                    }
                    continue;
                }
                let before = (m.frame.path.clone(), m.frame.pc);
                let done = self
                    .native(h, &mut m, &ins)
                    .with_context(|| context.clone())?;
                if !done {
                    return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                }
                if m.frame.path == before.0 && m.frame.pc == before.1 {
                    m.frame.pc += 1;
                }
                m.executed += 1;
                if self.halt_requested {
                    self.reset_system_input_on_halt();
                    return Ok(VmYield::Halted);
                }
                if self.consume_engine_reset(h, &mut m)? {
                    return Ok(VmYield::WaitUntil(h.now_ms() + 1));
                }
                if let Some(yielded) = self.wait_yield(h.now_ms()) {
                    return Ok(yielded);
                }
            }
            Ok(VmYield::BudgetExhausted)
        })();
        let persisted = self.persist_system_data(h, &m, false);
        self.machine = Some(m);
        persisted?;
        result
    }
    /// 70A3CC applies the engine settings and the input thread's masks to
    /// the device each frame: gesture mask = MouseGestureEnable & inp\mge,
    /// swipe buttons = SwipeEnable & inp\swe (the setting alone without an
    /// input object), SwipeIntense and SwipePermitFrame. TouchDeviceMode only
    /// selects the Windows pointer source (5C7D48) and has no host analogue.
    fn advance_swipe(&mut self, now: u64) {
        use crysirror_core::{pointer_swipe::SwipeButtons, service::buttons as B};
        let input = self
            .objects
            .get(&Self::builtin("inp", self.input_thread()))
            .map(|o| (o.properties.get("swe").cloned().unwrap_or_default(), o.properties.get("mge").cloned()));
        let gesture_setting = self.engine_setting("mge");
        let swipe_setting = self.engine_setting("swe");
        let (buttons, inertia, gesture) = match &input {
            Some((swe, mge)) => {
                let int = |i: usize, default: i32| {
                    swe.get(i).and_then(|v| v.integer().ok()).unwrap_or(default)
                };
                let mge = mge
                    .as_ref()
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
                    .unwrap_or(0);
                (swipe_setting & int(0, 0), int(1, 1) > 0, gesture_setting & mge)
            }
            None => (swipe_setting, false, gesture_setting),
        };
        self.swipe.config.buttons = (7 & buttons) as u8;
        self.swipe.config.inertia = inertia;
        self.swipe.config.intensity = self.engine_setting("swi");
        self.swipe.config.permit_frames = self.engine_setting("swp");
        let down = self.input.buttons_down;
        let held = u8::from(down & B::MOUSE_LEFT != 0)
            | (u8::from(down & B::MOUSE_RIGHT != 0) << 1)
            | (u8::from(down & B::MOUSE_MIDDLE != 0) << 2);
        // 5C7798: a modifier held with a plain button is a different code.
        let held = if down & (B::SHIFT | B::CTRL | B::ALT) != 0 { 0 } else { held };
        self.swipe.step(
            [self.input.pointer_x, self.input.pointer_y],
            SwipeButtons(held),
            self.tick_ms.min(u64::from(u32::MAX)) as u32,
        );
        self.advance_keys(now, (7 & gesture) as u8);
    }
    /// 6AA598: an enabled timer whose group intersects its reader's System
    /// input mask accumulates elapsed time; each due interval calls its label.
    fn advance_timers(&mut self) {
        let delta = self.tick_ms.min(i32::MAX as u64) as i32;
        let masks: [i32; 2] = [ThreadKind::Game, ThreadKind::System].map(|thread| {
            self.objects
                .get(&Self::builtin("sys", thread))
                .and_then(|s| s.properties.get("in"))
                .and_then(|v| v.first())
                .and_then(|v| v.integer().ok())
                .unwrap_or(0xFFFFFFF)
        });
        let paused = self.game_pause_ms.is_some() && self.system_input_active;
        for o in self.objects.values_mut().filter(|o| o.kind == "timer") {
            let get = |o: &Object, key: &str, default: i32| {
                o.properties
                    .get(key)
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
                    .unwrap_or(default)
            };
            let group = get(o, "timer/in", 255);
            let active = o.properties.contains_key("timer/enabled")
                && group & masks[usize::from(o.thread == ThreadKind::System)] != 0
                && !(paused && o.thread == ThreadKind::Game);
            if !active {
                o.properties.remove("timer/acc");
                continue;
            }
            let acc = get(o, "timer/acc", 0).saturating_add(delta);
            o.properties.insert("timer/acc".into(), vec![Value::Int(acc)]);
        }
    }
    fn due_timer(&mut self, m: &Machine) -> Option<thread::Callback> {
        let thread = m.thread_kind();
        let (id, label, file) = self.objects.iter().find_map(|(id, o)| {
            if o.kind != "timer" || o.thread != thread {
                return None;
            }
            let get = |key: &str| {
                o.properties
                    .get(key)
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
            };
            let interval = get("timer/interval").unwrap_or(0);
            let acc = get("timer/acc")?;
            (acc >= interval).then(|| {
                let text = |key: &str| {
                    o.properties
                        .get(key)
                        .and_then(|v| v.first())
                        .map(Value::text)
                        .unwrap_or_default()
                };
                (id.clone(), text("timer/label"), text("timer/file"))
            })
        })?;
        let o = self.objects.get_mut(&id).unwrap();
        let interval = o
            .properties
            .get("timer/interval")
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0);
        let acc = o
            .properties
            .get("timer/acc")
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0);
        // One call per dispatch opportunity; the remainder stays pending.
        let rest = if interval >= 1 { acc - interval } else { 0 };
        o.properties
            .insert("timer/acc".into(), vec![Value::Int(rest.min(interval.max(1) * 256))]);
        // 6AA528 only dispatches an @@ label.
        if !label.starts_with("@@") {
            return None;
        }
        Some(thread::Callback {
            action: String::new(),
            label,
            file,
            same_reader: true,
        })
    }
    fn key_callback(&self, m: &Machine) -> Result<Option<thread::Callback>> {
        let Some(keys) = self
            .objects
            .get(&Self::builtin("skey", m.thread_kind()))
            .filter(|o| !o.locked)
        else {
            return Ok(None);
        };
        let locks = self
            .objects
            .get(&Self::builtin("sys", m.thread_kind()))
            .and_then(|o| o.properties.get("lk"))
            .and_then(|v| v.first())
            .map(Value::integer)
            .transpose()?
            .unwrap_or(0);
        for (key, binding) in &keys.properties {
            let Ok(code) = key.parse::<i32>() else {
                continue;
            };
            let label = binding.get(1).map(Value::text).unwrap_or_default();
            let action = binding
                .first()
                .map(Value::text)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let lock = match action.as_str() {
                "save" => 4,
                "load" => 8,
                "config" => 16,
                "log" => 32,
                "view" => 64,
                "auto" => 128,
                "skip" => 256,
                "jump" => 512,
                "menu" => 1024,
                "reset" => 2048,
                _ => 0,
            };
            if locks & lock != 0 {
                continue;
            }
            // 6CB09C: the first registration whose code is active in its
            // 5C8074 mode is dispatched. Click/KeyClick/SkipClick bindings
            // have no script entry; native input/wait policy consumes them.
            if code & 0xffff == 0x120 {
                continue;
            } // Gestures have a separate enabled-provider check.
            if !self.native_key_active(code)? {
                continue;
            }
            // skey.a's fourth argument is numeric policy, not a filename.
            // Only the fifth argument selects the callback module. "self"
            // resolves at registration; an empty module keeps native lookup.
            let file = binding.get(3).map(Value::text).unwrap_or_default();
            let same_reader = file.eq_ignore_ascii_case("self");
            let file = if same_reader {
                keys.properties
                    .get(&format!("source/{code}"))
                    .and_then(|v| v.first())
                    .map(Value::text)
                    .unwrap_or_default()
            } else {
                file
            };
            let callback = thread::Callback {
                action,
                label,
                file,
                same_reader,
            };
            if callback.has_entry() {
                return Ok(Some(callback));
            }
        }
        Ok(None)
    }
    fn poll_wait(&mut self, h: &mut dyn HostServices, m: &mut Machine) -> Result<Option<VmYield>> {
        if let Some(wait) = self.wait.take() {
            let pressed = self.input.buttons_pressed != 0;
            let skip = self.input.buttons_down & crysirror_core::service::buttons::CTRL != 0;
            match wait {
                Wait::Clock(t) if h.now_ms() < t && !pressed && !skip => {
                    self.wait = Some(Wait::Clock(t));
                    return Ok(Some(VmYield::WaitUntil(t.min(h.now_ms() + 1))));
                }
                Wait::FixedClock(t) if h.now_ms() < t => {
                    self.wait = Some(Wait::FixedClock(t));
                    return Ok(Some(VmYield::WaitUntil(t.min(h.now_ms() + 1))));
                }
                wait @ (Wait::Time { .. }
                | Wait::Sound { .. }
                | Wait::Message
                | Wait::Button { .. }
                | Wait::Wave { .. }) => {
                    if let Some(wait) = self.poll_native_wait(h, m, wait, pressed)? {
                        self.wait = Some(wait);
                        return Ok(Some(VmYield::WaitUntil(h.now_ms() + 1)));
                    }
                }
                Wait::Stop(stop) => {
                    if stop.deadline.is_some_and(|t| h.now_ms() >= t) {
                        m.thread_globals_mut()
                            .insert("resultstopint".into(), Value::Int(0));
                        return Ok(None);
                    }
                    self.stop_poll = Some((m.stack.len(), stop.clone()));
                    m.frame.pc = m
                        .frame
                        .pc
                        .checked_sub(1)
                        .context("QLIE stop continuation")?;
                    m.jump(&stop.label, None, Some(vec![]), false)?;
                }
                _ => {}
            }
        }
        Ok(None)
    }
    fn finish_frame_event(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<Option<VmYield>> {
        if self
            .frame_event
            .as_ref()
            .is_some_and(|e| e.depth == m.stack.len())
        {
            let event = self.frame_event.take().unwrap();
            self.wait = event.wait;
            self.stop_poll = event.poll;
            m.scope = event.scope;
            self.selection = event.selection;
            self.scope_next = event.scope_next;
            return self.poll_wait(h, m);
        }
        Ok(None)
    }
    fn native(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool> {
        m.arm_result_clear();
        let result = self.native_inner(h, m, ins);
        m.disarm_result_clear();
        result
    }
    fn native_inner(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool> {
        self.selection = m.frame.selection.clone();
        m.scope = self
            .selection
            .get(self.scope_next)
            .or_else(|| self.selection.first())
            .cloned()
            .unwrap_or_default();
        let a = &ins.args;
        // 6D648C statements precede object dispatch.
        if self.wait_statement(h, m, &ins.op, a)? || self.text_statement(m, &ins.op, a)? {
            return Ok(true);
        }
        match ins.op.as_str() {
            "thrd" | "srct" | "tsub" => return self.thread_instruction(h, m, ins),
            "vget" | "vset" => {
                ensure!(a.len() == 2, "QLIE cross-thread object value ABI");
                let (destination, source) = if ins.op == "vget" {
                    (m.value(&m.key(&a[0])?)?, m.game_value(&m.game_key(&a[1])?)?)
                } else {
                    (m.game_value(&m.game_key(&a[0])?)?, m.eval(&a[1])?)
                };
                self.copy_native_value_object(h, m, &destination.text(), &source.text())?;
            }
            "scp" => {
                ensure!(a.len() <= 16, "QLIE object selection ABI");
                // Native `\scp` (0x6d7884) evaluates target expressions on the
                // active `\srct` source thread while recording the resulting
                // selection on the executing thread's frame.
                let use_game_source = m.thread_kind() == ThreadKind::System
                    && m.source_thread_kind() == ThreadKind::Game;
                let mut selection = Vec::new();
                for name in a {
                    if name.trim().is_empty() {
                        continue;
                    }
                    let (key, value) = if use_game_source {
                        let key = m.game_key(name)?;
                        let value = m.game_value(&key)?;
                        (key, value)
                    } else {
                        let key = m.key(name)?;
                        let value = m.value(&key)?;
                        (key, value)
                    };
                    let id = value.text();
                    ensure!(
                        m.object_types.contains_key(&id),
                        "QLIE scope is not an object: {key}"
                    );
                    selection.push(id);
                }
                m.scope = selection.first().cloned().unwrap_or_default();
                m.frame.selection = selection.clone();
                self.selection = selection;
                self.scope_next = 0;
            }
            "wait" => {
                let duration = m
                    .eval(a.first().context("QLIE fixed wait duration")?)?
                    .integer()?
                    .max(0) as u64;
                self.wait = Some(Wait::FixedClock(h.now_ms().saturating_add(duration)));
            }
            "skip" => {
                ensure!(a.len() <= 1, "QLIE clock skip ABI");
                let duration = a
                    .first()
                    .map(|v| m.eval(v))
                    .transpose()?
                    .map(|v| v.integer())
                    .transpose()?
                    .unwrap_or(0);
                let duration = u64::try_from(duration)?;
                ensure!(duration <= 86_400_000, "QLIE clock skip limit");
                self.submit(
                    h,
                    json!({"layers":[{"op":"advance_time","delta_ms":duration}]}),
                )?;
                for o in self
                    .objects
                    .values_mut()
                    .filter(|o| o.thread == self.host_thread)
                {
                    if o.visible {
                        o.offset = o.offset.saturating_add(duration);
                    }
                    if let Some(position) = &mut o.native_position {
                        position.advance_clock(duration);
                    }
                }
                self.skip_until = h.now_ms().saturating_add(1);
            }
            "clk" => {
                let n = a
                    .first()
                    .map(|v| m.eval(v)?.integer())
                    .transpose()?
                    .unwrap_or(0);
                let duration = n.max(0) as u64;
                self.wait = Some(Wait::Clock(h.now_ms().saturating_add(duration)));
            }
            "draw" | "zero" => {
                self.update_visuals(h)?;
                self.wait = Some(Wait::Clock(h.now_ms() + 1));
            }
            "stop" => {
                let label = m.eval_label(a.first().context("QLIE stop handler")?)?;
                let duration = a
                    .get(1)
                    .map(|v| m.eval(v)?.integer())
                    .transpose()?
                    .unwrap_or(0);
                m.thread_globals_mut()
                    .insert("resultstopint".into(), Value::Int(0));
                self.wait = Some(Wait::Stop(StopWait {
                    label,
                    deadline: (duration > 0).then(|| h.now_ms().saturating_add(duration as u64)),
                }));
            }
            "play" => {
                m.thread_globals_mut()
                    .insert("resultstopint".into(), Value::Int(1));
                self.wait = None;
                self.stop_poll = None;
            }
            "derr" => bail!(
                "QLIE script error: {}",
                a.first()
                    .map(|s| m.eval(s).map(|v| v.text()))
                    .transpose()?
                    .unwrap_or_default()
            ),

            "del" => self.delete(h, m, a)?,
            "fexs" => {
                let name = m
                    .eval(a.first().context("QLIE file-existence path")?)?
                    .text();
                // An unset variable name answers "not present", as the native
                // file manager does; invalid paths still fail visibly below.
                // Native 6D8434 also probes GameData\Movie\<name> after the
                // path manager misses.
                if self
                    .resolve_movie_catalog(m, &name)
                    .is_ok_and(|actual| actual.is_some())
                {
                    m.result(0, Value::Int(1));
                } else {
                    let path = crate::program::canonical(&name)?;
                    if self.file_query.is_none() {
                        if let Some(cached) = self.save_slot_cache.get(&path) {
                            let found = !matches!(cached, save_metadata::SlotCacheEntry::Missing);
                            m.result(0, Value::Int(i32::from(found)));
                            return Ok(true);
                        }
                        let (dir, leaf) = save_metadata::split_save_dir(&path);
                        if self
                            .save_dir_cache
                            .get(dir)
                            .is_some_and(|names| !names.contains(leaf))
                        {
                            self.remember_save_slot(&path, save_metadata::SlotCacheEntry::Missing);
                            m.result(0, Value::Int(0));
                            return Ok(true);
                        }
                        let storage = h.storage(self.client)?;
                        let source = path.clone();
                        let want_dir_list = !self.save_dir_cache.contains_key(dir);
                        let (dir_owned, leaf_owned) = (dir.to_owned(), leaf.to_owned());
                        self.file_query = Some((
                            path.clone(),
                            self.pool.spawn(move |cancel| {
                                cancel.check()?;
                                let found = storage
                                    .metadata(Mount::Save, &source)?
                                    .is_some_and(|s| !s.is_directory);
                                let dir_listing = if want_dir_list {
                                    save_metadata::list_save_dir_filtered(
                                        storage.as_ref(),
                                        &dir_owned,
                                        &leaf_owned,
                                        found,
                                    )
                                } else {
                                    None
                                };
                                Ok((found, dir_listing))
                            })?,
                        ));
                    }
                    let (expected, job) = self.file_query.as_mut().unwrap();
                    ensure!(expected == &path, "QLIE file-existence completion identity");
                    let Some((found, dir_listing)) = job.try_take()? else {
                        return Ok(false);
                    };
                    self.file_query = None;
                    if let Some((dir, names)) = dir_listing {
                        self.save_dir_cache.insert(dir, names);
                    }
                    if !found {
                        self.remember_save_slot(&path, save_metadata::SlotCacheEntry::Missing);
                    }
                    m.result(0, Value::Int(i32::from(found)));
                }
            }
            "copy" | "cpy" | "len" => {
                let text = m.eval(a.first().context("QLIE string argument")?)?.text();
                let units = text.encode_utf16().collect::<Vec<_>>();
                if ins.op == "len" {
                    m.result(0, Value::Int(i32::try_from(units.len())?));
                } else {
                    ensure!(a.len() == 3, "QLIE copy ABI");
                    let start = m.eval(&a[1])?.integer()?.max(1) as usize - 1;
                    let length = m.eval(&a[2])?.integer()?.max(0) as usize;
                    let start = start.min(units.len());
                    let end = start.saturating_add(length).min(units.len());
                    m.result_text(
                        0,
                        String::from_utf16(&units[start..end])
                            .context("QLIE copy splits UTF16 surrogate")?,
                    );
                }
            }
            "zenc" => {
                let text = m.eval(a.first().context("QLIE full-width text")?)?.text();
                m.result_text(0, crysirror_text::width::to_full_width(&text));
            }
            "efn" | "cfe" => {
                let path = m.eval(a.first().context("QLIE path operation")?)?.text();
                let output = if ins.op == "efn" {
                    path.rsplit(['\\', '/']).next().unwrap_or("").to_owned()
                } else {
                    let extension = m
                        .eval(a.get(1).context("QLIE replacement extension")?)?
                        .text();
                    let start = path.rfind(['\\', '/']).map(|i| i + 1).unwrap_or(0);
                    let dot = path[start..]
                        .rfind('.')
                        .map(|i| i + start)
                        .unwrap_or(path.len());
                    format!("{}{extension}", &path[..dot])
                };
                m.result_text(0, output);
            }
            "bsub" => {
                // BIMAN titles call the bundled BREGEXP.DLL BSubst form
                // `\bsub,"s/pattern/replacement/flags",target`; early titles also
                // pass `{s/pattern/replacement/flags}`, and the older
                // three-field (text, pattern, replacement) form is retained.
                let (text, regex, replacement, global) = if a.len() == 2 {
                    let command = if let Some(inner) = unwrap_brace_literal(&a[0]) {
                        inner.to_owned()
                    } else {
                        m.eval(&a[0])?.text()
                    };
                    let text = m.eval(&a[1])?.text();
                    let (regex, replacement, global) =
                        crate::bregexp::substitution(&command)?;
                    (text, regex, replacement, global)
                } else {
                    ensure!(a.len() == 3, "QLIE regex replacement ABI");
                    let text = m.eval(&a[0])?.text();
                    let pattern = m.eval(&a[1])?.text();
                    let replacement = m.eval(&a[2])?.text();
                    let regex = regex::RegexBuilder::new(&pattern)
                        .size_limit(1024 * 1024)
                        .build()?;
                    (text, regex, replacement, true)
                };
                let result = if global {
                    regex.replace_all(&text, replacement.as_str()).into_owned()
                } else {
                    regex.replace(&text, replacement.as_str()).into_owned()
                };
                ensure!(result.len() <= 1024 * 1024, "QLIE regex output limit");
                m.result_text(0, result);
            }
            "min" | "max" => {
                let values = a
                    .iter()
                    .map(|v| m.eval(v)?.integer())
                    .collect::<Result<Vec<_>>>()?;
                let value = if ins.op == "min" {
                    values.into_iter().min()
                } else {
                    values.into_iter().max()
                }
                .context("QLIE min/max arguments")?;
                m.result(0, Value::Int(value));
            }
            "pos" => {
                ensure!(a.len() == 2, "QLIE substring position ABI");
                let needle = m.eval(&a[0])?.text();
                let text = m.eval(&a[1])?.text();
                let position = if needle.is_empty() {
                    0
                } else {
                    text.find(&needle)
                        .map(|at| text[..at].encode_utf16().count() + 1)
                        .unwrap_or(0)
                };
                m.result(0, Value::Int(i32::try_from(position)?));
            }
            "lowc" | "upc" => {
                ensure!(a.len() == 1, "QLIE string case ABI");
                let text = m.eval(&a[0])?.text();
                m.result_text(
                    0,
                    if ins.op == "lowc" {
                        text.to_lowercase()
                    } else {
                        text.to_uppercase()
                    },
                );
            }
            "elen" => {
                ensure!(a.len() == 1, "QLIE scalar length ABI");
                m.result(
                    0,
                    Value::Int(i32::try_from(m.eval(&a[0])?.text().chars().count())?),
                );
            }
            "epos" => {
                ensure!(a.len() == 2, "QLIE scalar position ABI");
                let needle = m.eval(&a[0])?.text();
                let text = m.eval(&a[1])?.text();
                let position = if needle.is_empty() {
                    0
                } else {
                    text.find(&needle)
                        .map(|byte| text[..byte].chars().count() + 1)
                        .unwrap_or(0)
                };
                m.result(0, Value::Int(i32::try_from(position)?));
            }
            "ecpy" => {
                ensure!(a.len() == 3, "QLIE scalar substring ABI");
                let text = m.eval(&a[0])?.text();
                let start = m.eval(&a[1])?.integer()?.max(1) as usize - 1;
                let length = m.eval(&a[2])?.integer()?;
                let length = if length < 1 {
                    text.len()
                } else {
                    length as usize
                };
                m.result_text(0, text.chars().skip(start).take(length).collect::<String>());
            }
            "lexs" => {
                ensure!(a.len() == 1, "QLIE label existence ABI");
                let label = m.eval_label(&a[0])?;
                m.result(0, Value::Int(i32::from(m.source_label_exists(&label)?)));
            }
            "char" => {
                ensure!(a.len() == 1, "QLIE UTF16 character ABI");
                let unit = m.eval(&a[0])?.integer()? as u16;
                let character = char::from_u32(u32::from(unit))
                    .context("QLIE isolated UTF16 surrogate character")?;
                m.result_text(0, character.to_string());
            }
            "trim" => {
                let text = m.eval(a.first().context("QLIE trim argument")?)?.text();
                m.result_text(0, text.trim());
            }
            "swap" => {
                ensure!(a.len() == 2, "QLIE swap ABI");
                let first = m.eval(&a[0])?;
                let second = m.eval(&a[1])?;
                m.assign(&a[0], second)?;
                m.assign(&a[1], first)?;
            }
            "fmt" => {
                // 6D85FD / 6B044E: `\fmt` formats `(format, value)` pairs via
                // Delphi `SysUtils.Format` (WideFormatBuf), swallowing per-pair
                // conversion errors and clearing all result slots before writing
                // `ResultStr[0]`.
                let mut output = String::new();
                for pair in a.chunks_exact(2) {
                    if pair[0].trim().is_empty() {
                        continue;
                    }
                    let format = m.eval(&pair[0])?.text();
                    let value = m.eval(&pair[1])?;
                    if let Some(piece) =
                        format_native_fmt_pair(&format, &value, FMT_OUTPUT_LIMIT - output.len())?
                    {
                        output.push_str(&piece);
                    }
                }
                m.clear_results();
                m.result_text(0, output);
            }
            "rep" | "div" => {
                ensure!(a.len() >= 2, "QLIE string operation ABI");
                let first = m.eval(&a[0])?.text();
                let second = m.eval(&a[1])?.text();
                if ins.op == "rep" {
                    let replacement = a
                        .get(2)
                        .map(|v| m.eval(v).map(|v| v.text()))
                        .transpose()?
                        .unwrap_or_default();
                    m.result_text(0, first.replace(&second, &replacement));
                } else {
                    ensure!(a.len() <= 5, "QLIE split ABI");
                    let strip_space = a
                        .get(2)
                        .map(|v| m.eval(v)?.integer())
                        .transpose()?
                        .unwrap_or(0)
                        == 1;
                    let raw = a
                        .get(3)
                        .map(|v| m.eval(v)?.integer())
                        .transpose()?
                        .unwrap_or(0)
                        == 1;
                    let default = a
                        .get(4)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| m.eval(s)?.integer())
                        .transpose()?;
                    let values = crate::program::split_native(&second, &first, strip_space, raw);
                    m.clear_results();
                    if let Some(default) = default {
                        for i in 0..16 {
                            m.result(
                                i,
                                Value::Int(
                                    values
                                        .get(i)
                                        .and_then(|v| crate::expression::parse_integer(v))
                                        .unwrap_or(default),
                                ),
                            );
                        }
                    } else {
                        m.result(0, Value::Int(i32::try_from(values.len())?));
                    }
                    for (i, s) in values.into_iter().take(16).enumerate() {
                        m.result_text(i, s);
                    }
                }
            }
            // 6D648C: dthm and ddlg are explicit release-build no-ops.
            "dthm" | "ddlg" => {}
            // 6D648C/68B02C bmat,text,pattern: native reads argument 2 again
            // as the mode integer, so mode 1 (all matches) is selected only
            // when the pattern itself evaluates to 1. Mode 0 returns the
            // first match's groups; a failed match has no groups.
            "bmat" => {
                ensure!(a.len() >= 2, "QLIE regex match ABI");
                let (text, regex, all) = if let Some(inner) = unwrap_brace_literal(&a[0]) {
                    let (regex, global) = crate::bregexp::match_pattern(inner)?;
                    (m.eval(&a[1])?.text(), regex, global)
                } else {
                    let first = m.eval(&a[0])?.text();
                    if let Some((regex, global)) = (a.len() == 2 && first.starts_with(['m', '/']))
                        .then(|| crate::bregexp::match_pattern(&first).ok())
                        .flatten()
                    {
                        (m.eval(&a[1])?.text(), regex, global)
                    } else {
                        let pattern_value = m.eval(&a[1])?;
                        let pattern = pattern_value.text();
                        let all = crate::expression::parse_integer(&pattern) == Some(1);
                        let regex = regex::RegexBuilder::new(&pattern)
                            .size_limit(1024 * 1024)
                            .build()?;
                        (first, regex, all)
                    }
                };
                let found: Vec<String> = if all {
                    regex
                        .find_iter(&text)
                        .map(|m| m.as_str().to_owned())
                        .collect()
                } else {
                    regex
                        .captures(&text)
                        .map(|c| {
                            c.iter()
                                .map(|g| g.map(|g| g.as_str().to_owned()).unwrap_or_default())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                m.result(0, Value::Int(i32::try_from(found.len())?));
                for (i, s) in found.into_iter().take(16).enumerate() {
                    m.result_text(i, s);
                }
            }
            "stid" | "fint" => {
                let s = m.eval(a.first().context("QLIE stid")?)?.text();
                let fallback = a
                    .get(1)
                    .map(|s| m.eval(s)?.integer())
                    .transpose()?
                    .unwrap_or(0);
                m.result(
                    0,
                    Value::Int(crate::expression::parse_integer(&s).unwrap_or(fallback)),
                );
            }
            "exop" => {
                let source = m.eval(a.first().context("QLIE dynamic commands")?)?.text();
                m.inject(&source, BTreeMap::new())?;
            }
            "text" | "blank" => return self.expand_line(m, ins),
            op if op.starts_with('^') => {
                return self.expand_line(m, ins);
            }
            _ => {
                if self.selection.len() <= 1 {
                    return self.object_method(h, m, ins);
                }
                // Native 6D1B24 dispatches every selected object in order.
                // Query handlers reset their own result-bank cursor (6EA550),
                // so the final selected object owns the observable results;
                // this is not an aggregate result-packing operation.
                // A dispatched method can replace or clear the host selection
                // (thread/state installs). Re-read it every step instead of
                // indexing a cached vector: an emptied selection leaves the
                // scope empty and ends the dispatch instead of panicking.
                while let Some(scope) = self.selection.get(self.scope_next).cloned() {
                    m.scope = scope;
                    if !self.object_method(h, m, ins)? {
                        return Ok(false);
                    }
                    self.scope_next += 1;
                }
                m.scope = self.selection.first().cloned().unwrap_or_default();
                self.scope_next = 0;
                return Ok(true);
            }
        }
        Ok(true)
    }
}
impl VmAdapter for QlieVm {
    fn preparation_pending(&self) -> bool {
        self.machine.is_none() && self.error.is_none()
    }
    fn presentation_pending(&self) -> bool {
        self.load.is_some()
            || self.image_job.is_some()
            || !self.image_batch.is_empty()
            || !self.slot_override_batch.is_empty()
            || self.thread_image.is_some()
            || self.filter_job.is_some()
            || self.rule_preparation.is_pending()
    }
    fn engine_id(&self) -> &'static str {
        "qlie"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if let Some(error) = &self.error {
            return Err(Error::Io(error.clone()));
        }
        self.input = input;
        let new_tick = self.last_tick_ms != Some(h.now_ms());
        self.filter_input(h.now_ms(), new_tick);
        self.update_display_space_input();
        if new_tick {
            self.tick_ms = self
                .last_tick_ms
                .map(|t| h.now_ms().saturating_sub(t))
                .unwrap_or(0);
            self.last_tick_ms = Some(h.now_ms());
            self.advance_timers();
            self.advance_swipe(h.now_ms());
            if let Err(e) = self.advance_cursor(h).and_then(|_| self.advance_gesture_guide(h)) {
                self.error = Some(format!("{e:#}"));
                return Err(Error::Io(format!("{e:#}")));
            }
        }
        if self.halt_requested {
            self.reset_system_input_on_halt();
            return Ok(VmYield::Halted);
        }
        self.run(h, budget).map_err(|e| {
            self.error = Some(format!("{e:#}"));
            Error::Io(format!("{e:#}"))
        })
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("QLIE VM/resource checkpoint"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("QLIE VM/resource checkpoint"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let messages = self.objects.iter().filter(|(_,o)|(o.created&&o.visible)||o.message.is_some())
            .map(|(id,o)|json!({"id":id,"kind":o.kind,"thread":o.thread.native_name(),"layer":o.layer,
                "asset":o.asset,"visible":o.visible,"created":o.created,"has_message":o.message.is_some(),
                "text_layer":o.message.as_ref().map(|m|m.layer),
                "text_created":o.message.as_ref().map(|m|m.created),
                "text_parent":o.message.as_ref().and_then(|m|m.bound_parent),
                "images":o.bundle.as_ref().map(|b|b.images.iter().map(|i|json!({
                    "slot":i.slot,"name":i.name,"native_name":i.metadata["native_name"]})).collect::<Vec<_>>())}))
            .collect::<Vec<_>>();
        serde_json::to_vec(&json!({"vm":"qlie","thread":self.machine.as_ref().map(|m|m.thread_kind().native_name()),"source_thread":self.machine.as_ref().map(|m|m.source_thread_kind().native_name()),"game_paused":self.suspended_host.is_some(),"module":self.machine.as_ref().map(|m|&m.frame.path),"pc":self.machine.as_ref().map(|m|m.frame.pc),"line":self.machine.as_ref().and_then(|m|m.current().ok().flatten().map(|i|i.line)),"instructions":self.machine.as_ref().map(|m|m.executed),"call_depth":self.machine.as_ref().map(|m|m.stack.len()),"callers":self.machine.as_ref().map(|m|m.stack.iter().map(|f|json!({"module":f.path,"pc":f.pc,"line":m.programs.get(&f.path).and_then(|p|p.code.get(f.pc)).map(|i|i.line)})).collect::<Vec<_>>()),"objects":self.objects.len(),"visual_objects":messages,"unavailable_capabilities":self.unavailable,"engine_api_calls":self.api_calls,"interactive_objects":self.objects.iter().filter(|(_,o)|o.ui_registered&&o.visible).map(|(id,o)|json!({"id":id,"layer":o.layer,"asset":o.asset,"variables":self.machine.as_ref().map(|m|m.global_bindings().filter(|(_,v)|v.text()==*id).map(|(k,_)|k.clone()).collect::<Vec<_>>())})).collect::<Vec<_>>(),"error":self.error})).unwrap_or_default()
    }
}
struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "QLIE requires original scripts");
        Ok(Box::new(QlieVm::new(
            client,
            serde_json::from_value(spec.config.clone())?,
        )?))
    }
}
const FMT_OUTPUT_LIMIT: usize = 1024 * 1024;

/// Formats one `(format, value)` pair following native `\fmt` (`6D85FD`) and
/// Delphi `SysUtils.WideFormatBuf` (`417170`): `%[index:][-][width][.prec]type`
/// with UTF-16 code-unit string widths/precisions, uppercase hex (`x`/`X`),
/// and integer zero-padding precision clamped at `<= 16`.
///
/// Returns `Ok(None)` when a conversion raises `EConvertError` in native
/// Delphi (missing argument index or unsupported conversion letter), which
/// native `\fmt` catches and skips. Returns `Err` only on budget overflow.
fn format_native_fmt_pair(format: &str, value: &Value, max_bytes: usize) -> Result<Option<String>> {
    fn parse_uint(
        chars: &[char],
        at: &mut usize,
        next_arg: &mut usize,
        value: &Value,
        negative_as_unlimited: bool,
    ) -> Result<usize> {
        if chars.get(*at) == Some(&'*') {
            *at += 1;
            if *next_arg < 1 {
                *next_arg += 1;
                let n = value.integer()?;
                if n < 0 {
                    return Ok(if negative_as_unlimited { usize::MAX } else { 0 });
                }
                return Ok(n as usize);
            }
            return Ok(0);
        }
        let mut n = 0usize;
        while let Some(&ch) = chars.get(*at) {
            if !ch.is_ascii_digit() {
                break;
            }
            n = n
                .checked_mul(10)
                .and_then(|v| v.checked_add((ch as u8 - b'0') as usize))
                .context("QLIE format field overflow")?;
            *at += 1;
        }
        Ok(n)
    }

    let chars = format.chars().collect::<Vec<_>>();
    let mut out = String::new();
    let mut at = 0usize;
    let mut next_arg = 0usize;

    while at < chars.len() {
        let ch = chars[at];
        if ch != '%' {
            ensure!(
                out.len()
                    .checked_add(ch.len_utf8())
                    .is_some_and(|n| n <= max_bytes),
                "QLIE formatted output exceeds budget"
            );
            out.push(ch);
            at += 1;
            continue;
        }
        at += 1;
        if at >= chars.len() {
            break;
        }
        if chars[at] == '%' {
            ensure!(
                out.len().checked_add(1).is_some_and(|n| n <= max_bytes),
                "QLIE formatted output exceeds budget"
            );
            out.push('%');
            at += 1;
            continue;
        }

        let mut left;
        let width;
        loop {
            if at >= chars.len() {
                return Ok(Some(out));
            }
            left = if chars[at] == '-' {
                at += 1;
                if at >= chars.len() {
                    return Ok(Some(out));
                }
                true
            } else {
                false
            };
            let number = parse_uint(&chars, &mut at, &mut next_arg, value, false)?;
            if at >= chars.len() {
                return Ok(Some(out));
            }
            if chars[at] == ':' {
                next_arg = number;
                at += 1;
                continue;
            }
            width = number;
            break;
        }

        let precision = if chars[at] == '.' {
            at += 1;
            if at >= chars.len() {
                return Ok(Some(out));
            }
            let prec = parse_uint(&chars, &mut at, &mut next_arg, value, true)?;
            if at >= chars.len() {
                return Ok(Some(out));
            }
            if prec == usize::MAX {
                None
            } else {
                Some(prec)
            }
        } else {
            None
        };

        let conversion = chars[at].to_ascii_uppercase();
        at += 1;

        if next_arg >= 1 {
            return Ok(None);
        }
        next_arg += 1;

        match conversion {
            'S' => {
                let text = value.text();
                let (slice, utf16_len) = match precision {
                    Some(limit) => {
                        let mut units = 0usize;
                        let mut byte_end = 0usize;
                        for c in text.chars() {
                            let len16 = c.len_utf16();
                            if units.saturating_add(len16) > limit {
                                break;
                            }
                            units += len16;
                            byte_end += c.len_utf8();
                        }
                        (&text[..byte_end], units)
                    }
                    None => (text.as_str(), text.encode_utf16().count()),
                };
                let pad = width.saturating_sub(utf16_len);
                ensure!(
                    out.len()
                        .checked_add(slice.len())
                        .and_then(|n| n.checked_add(pad))
                        .is_some_and(|n| n <= max_bytes),
                    "QLIE formatted output exceeds budget"
                );
                if !left {
                    for _ in 0..pad {
                        out.push(' ');
                    }
                }
                out.push_str(slice);
                if left {
                    for _ in 0..pad {
                        out.push(' ');
                    }
                }
            }
            'D' | 'U' | 'X' => {
                let n = value.integer()?;
                let min_digits = precision.filter(|&p| p <= 16).unwrap_or(0);
                let (negative, digits) = match conversion {
                    'D' => (n < 0, n.unsigned_abs().to_string()),
                    'U' => (false, (n as u32).to_string()),
                    'X' => (false, format!("{:X}", n as u32)),
                    _ => unreachable!(),
                };
                let zeroes = min_digits.saturating_sub(digits.len());
                let body_len = usize::from(negative) + zeroes + digits.len();
                let pad = width.saturating_sub(body_len);
                ensure!(
                    out.len()
                        .checked_add(body_len)
                        .and_then(|n| n.checked_add(pad))
                        .is_some_and(|n| n <= max_bytes),
                    "QLIE formatted output exceeds budget"
                );
                if !left {
                    for _ in 0..pad {
                        out.push(' ');
                    }
                }
                if negative {
                    out.push('-');
                }
                for _ in 0..zeroes {
                    out.push('0');
                }
                out.push_str(&digits);
                if left {
                    for _ in 0..pad {
                        out.push(' ');
                    }
                }
            }
            _ => return Ok(None),
        }
    }

    Ok(Some(out))
}

fn unwrap_brace_literal(raw: &str) -> Option<&str> {
    raw.trim().strip_prefix('{')?.strip_suffix('}')
}

/// Whether the single per-millisecond dispatch slot may run this pass.
///
/// The per-frame event is due again on every millisecond it has not just run
/// on, so it would otherwise take the slot unconditionally and a queued button
/// callback would never reach the front while `eve:onframe` stays registered.
/// A pending click therefore opens the slot even when the frame event already
/// ran within this millisecond (6A1xxx: the native dispatcher services the
/// button before the frame callback).
fn dispatch_slot_open(button_due: bool, frame_event_ran_this_ms: bool) -> bool {
    button_due || !frame_event_ran_this_ms
}
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("qlie", Arc::new(Factory))
}

/// Visual clock after restore: animation time resumes from the saved instant
/// (the saved seek head becomes the restored offset, `restore_motion_timeline`).
pub(super) fn restore_clock(saved_ms: u64, host_ms: u64) -> u64 {
    let _ = host_ms;
    saved_ms
}

#[cfg(test)]
mod hardening_determinism_tests {
    use super::{restore_clock, QlieVm, VmAdapter};
    use super::animation_clock::RandomTable;

    #[test]
    fn test_hardening_random_rings_separated() {
        let _ = <QlieVm as VmAdapter>::step;
        // Frame jitter (ring 0) and time-driven delays (ring 1) keep their own
        // cursors over one table: consuming one ring must not advance the other.
        let mut isolated = RandomTable::new(7);
        let first = isolated.sample_ring(0x7fff_ffff, 0);
        let second = isolated.sample_ring(0x7fff_ffff, 0);
        let mut shared = RandomTable::new(7);
        assert_eq!(shared.sample_ring(0x7fff_ffff, 0), first);
        let _ = shared.sample_ring(0x7fff_ffff, 1);
        assert_eq!(shared.sample_ring(0x7fff_ffff, 0), second, "ring 1 must not advance ring 0");
    }

    #[test]
    fn test_hardening_restore_clock_aligned() {
        let _ = <QlieVm as VmAdapter>::step;
        assert_eq!(restore_clock(1_000, 5_000), 1_000);
    }
}

#[cfg(test)]
mod dispatch_slot_tests {
    use super::dispatch_slot_open;

    /// `Wait::Stop` + `eve:onframe` used to starve system buttons: the frame
    /// event is due on every millisecond, consumed the slot, and the queued
    /// click only surfaced on a later pointer event. A pending button has to
    /// open the slot even inside a millisecond the frame event already used.
    #[test]
    fn pending_button_outranks_a_frame_event_that_already_ran() {
        assert!(dispatch_slot_open(true, true));
        assert!(dispatch_slot_open(true, false));
    }

    /// With no click queued the frame event keeps its once-per-millisecond
    /// cadence; otherwise it would spin on every scheduler pass.
    #[test]
    fn frame_event_keeps_its_millisecond_cadence() {
        assert!(dispatch_slot_open(false, false));
        assert!(!dispatch_slot_open(false, true));
    }

    #[test]
    fn valid_asset_catalog_mapping_accepts_canonical_and_encoding_aliases_only() {
        use super::valid_asset_catalog_mapping;
        assert!(valid_asset_catalog_mapping("startup.s", "Startup.s").unwrap());
        assert!(valid_asset_catalog_mapping(
            "scenario/本編/w00_op_01.s",
            "scenario/杮曇/w00_op_01.s"
        )
        .unwrap());
        assert!(valid_asset_catalog_mapping("movie/儘僑.ogv", "Movie/ロゴ.ogv").unwrap());
        assert!(!valid_asset_catalog_mapping("a.s", "b.s").unwrap());
    }

    fn test_vm() -> super::QlieVm {
        super::QlieVm::new(
            crysirror_core::state::ClientId(1),
            super::Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: std::collections::BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn continuation_pending_covers_preparing_objects_and_rebuild() {
        let mut vm = test_vm();
        assert!(!vm.continuation_pending());

        vm.objects.insert(
            "eff".into(),
            super::Object {
                preparing: true,
                ..Default::default()
            },
        );
        assert!(vm.continuation_pending());
        vm.objects.clear();
        assert!(!vm.continuation_pending());

        struct NoopHost;
        impl crysirror_core::service::FileSystem for NoopHost {
            fn read(
                &mut self,
                _: crysirror_core::state::ClientId,
                _: &crysirror_core::path::VfsPath,
            ) -> crysirror_core::Result<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(
                &mut self,
                _: crysirror_core::state::ClientId,
                _: &crysirror_core::path::VfsPath,
                _: &[u8],
            ) -> crysirror_core::Result<()> {
                unreachable!()
            }
        }
        impl crysirror_core::service::HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(
                &mut self,
                _: crysirror_core::state::ClientId,
                _: &[crysirror_core::state::Command],
            ) -> crysirror_core::Result<()> {
                Ok(())
            }
        }
        let mut host = NoopHost;
        vm.rebuild = Some(super::save_state::Rebuild::default());
        assert!(vm.continuation_pending());
        vm.cancel_rebuild(&mut host);
        assert!(!vm.continuation_pending());
    }

    #[test]
    fn wait_yield_covers_active_waits_for_return_and_control_paths() {
        use crysirror_core::vm::VmYield;
        let mut vm = test_vm();
        assert!(matches!(vm.wait_yield(100), None));

        vm.wait = Some(super::Wait::Clock(150));
        assert!(matches!(vm.wait_yield(100), Some(VmYield::WaitUntil(101))));

        vm.wait = Some(super::Wait::Time {
            deadline: 105,
            label: String::new(),
        });
        assert!(matches!(vm.wait_yield(100), Some(VmYield::WaitUntil(101))));

        vm.wait = Some(super::Wait::Stop(super::StopWait {
            label: "@@stop".into(),
            deadline: None,
        }));
        assert!(matches!(vm.wait_yield(100), Some(VmYield::WaitUntil(101))));
    }

    #[test]
    fn empty_scp_clears_selection_and_skips_empty_slots() {
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
        }

        let program = Arc::new(
            crate::program::Program::parse("startup.s", b"@@top\n\t\\scp,,a,\n\t\\scp\n").unwrap(),
        );
        let mut machine =
            super::Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let obj_id = "object/game/1".to_owned();
        machine.object_types.insert(obj_id.clone(), "list".into());
        machine.globals.insert("a".into(), super::Value::Text(obj_id.clone()));

        let mut vm = test_vm();
        let mut host = NoopHost;

        assert!(vm.native(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(machine.scope, obj_id);
        assert_eq!(machine.frame.selection, vec![obj_id.clone()]);
        assert_eq!(vm.selection, vec![obj_id]);
        assert_eq!(vm.scope_next, 0);

        vm.scope_next = 1;
        assert!(vm.native(&mut host, &mut machine, &program.code[1]).unwrap());
        assert!(machine.scope.is_empty());
        assert!(machine.frame.selection.is_empty());
        assert!(vm.selection.is_empty());
        assert_eq!(vm.scope_next, 0);
    }

    #[test]
    fn bmat_brace_match_and_fint_parse_decimal_and_hex() {
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
        }

        let src = b"@@top
\t\\gvar,str,s
\t\\cal,s=\"A1\"
\t\\bmat,{m/[a-zA-Z]\\d/k},s
\t\\fint,\"$FFFFFFFF\",0
\t\\fint,\"bad\",77
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            super::Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = test_vm();
        let mut host = NoopHost;

        assert!(machine.control(&program.code[0]).unwrap());
        assert!(machine.control(&program.code[1]).unwrap());
        assert!(vm.native(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), super::Value::Int(1));
        assert_eq!(
            machine.value("ResultStr[0]").unwrap(),
            super::Value::Text("A1".into())
        );

        assert!(vm.native(&mut host, &mut machine, &program.code[3]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), super::Value::Int(-1));

        assert!(vm.native(&mut host, &mut machine, &program.code[4]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), super::Value::Int(77));
    }

    #[test]
    fn fexs_finds_standalone_movie_under_movie_directories() {
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let prog = Arc::new(
            crate::program::Program::parse(
                "avg/movie.s",
                b"@@top\n\t\\fexs,\"intro_op.ogv\"\n\t\\fexs,\"ending.ogv\"\n",
            )
            .unwrap(),
        );
        let mut machine = super::Machine::new(
            BTreeMap::from([("avg/movie.s".into(), prog.clone())]),
            "avg/movie.s",
        )
        .unwrap();
        let mut vm = test_vm();
        vm.config.assets.insert(
            "gamedata/movie/intro_op.ogv".into(),
            "GameData/movie/intro_op.ogv".into(),
        );
        vm.config.assets.insert(
            "movie/ending.ogv".into(),
            "Movie/ending.ogv".into(),
        );
        let mut host = NoopHost;

        assert!(vm.native(&mut host, &mut machine, &prog.code[0]).unwrap());
        assert_eq!(
            machine.value("resultint[0]").unwrap().integer().unwrap(),
            1
        );
        machine.result(0, super::Value::Int(0));
        assert!(vm.native(&mut host, &mut machine, &prog.code[1]).unwrap());
        assert_eq!(
            machine.value("resultint[0]").unwrap().integer().unwrap(),
            1
        );
    }

    #[test]
    fn skip_and_clk_accept_an_omitted_duration() {
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let src = b"@@top
\t\\skip
\t\\clk
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            super::Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = test_vm();
        let mut host = NoopHost;
        assert!(vm.native(&mut host, &mut machine, &program.code[0]).unwrap());
        assert!(vm.native(&mut host, &mut machine, &program.code[1]).unwrap());
    }

    #[test]
    fn native_label_statements_and_object_methods_preserve_hyphenated_labels() {
        use super::{Object, Wait};
        use crate::expression::Value;
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let src = b"@@top
\t\\lexs,@@sec-01@
\t\\lexs,@@sec-02
\t\\stop,@@stop-01@
\t\\time,500,@@time-01@
\t\\sr,@@sr-01@
\t\\eve,\"OnFrame\",@@frame-01@
\t\\r,@@reset-01@,\"startup.s\"
\t\\l,@@timer-01@,\"startup.s\"
@@sec-01@
@@sec-02
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine = super::Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let mut vm = test_vm();
        vm.objects.insert(
            "sys".into(),
            Object {
                kind: "sys".into(),
                ..Default::default()
            },
        );
        vm.objects.insert(
            "tm".into(),
            Object {
                kind: "timer".into(),
                ..Default::default()
            },
        );
        let mut host = NoopHost;

        assert!(vm.native(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));
        assert!(vm.native(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));

        assert!(vm.native(&mut host, &mut machine, &program.code[2]).unwrap());
        match &vm.wait {
            Some(Wait::Stop(stop)) => assert_eq!(stop.label, "@@stop-01@"),
            _ => panic!("expected Stop wait"),
        }
        vm.wait = None;

        assert!(vm.native(&mut host, &mut machine, &program.code[3]).unwrap());
        match &vm.wait {
            Some(Wait::Time { label, .. }) => assert_eq!(label, "@@time-01@"),
            _ => panic!("expected Time wait"),
        }
        vm.wait = None;

        machine.scope = "sys".into();
        vm.selection = vec!["sys".into()];
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert_eq!(
            vm.objects["sys"].properties.get("sr"),
            Some(&vec![Value::Text("@@sr-01@".into())])
        );
        assert!(vm.object_method(&mut host, &mut machine, &program.code[5]).unwrap());
        assert_eq!(
            vm.objects["sys"]
                .properties
                .get("eve:onframe")
                .and_then(|v| v.first()),
            Some(&Value::Text("@@frame-01@".into()))
        );
        assert!(vm.object_method(&mut host, &mut machine, &program.code[6]).unwrap());
        assert_eq!(
            vm.system_request.as_ref().map(|r| r.label.as_str()),
            Some("@@reset-01@")
        );

        machine.object_types.insert("tm".into(), "timer".into());
        machine.scope = "tm".into();
        vm.selection = vec!["tm".into()];
        assert!(vm.object_method(&mut host, &mut machine, &program.code[7]).unwrap());
        assert_eq!(
            vm.objects["tm"].properties.get("timer/label"),
            Some(&vec![Value::Text("@@timer-01@".into())])
        );
    }

    #[test]
    fn fmt_supports_unicode_string_fields_delphi_numbers_and_pair_semantics() {
        use super::{format_native_fmt_pair, FMT_OUTPUT_LIMIT};
        use crate::expression::Value;
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let src = concat!(
            "\u{feff}@@top\n",
            "\t\\fmt,\"%d/\",2,\"%d\",5\n",
            "\t\\fmt,\"%5s\",ResultStr[0]\n",
            "\t\\fmt,\"%-5s\",\"あい\"\n",
            "\t\\fmt,\"%5.2s\",\"あいうえ\"\n",
            "\t\\fmt,\"%.0s\",\"abc\"\n",
            "\t\\fmt,\"[c,$FF%.6x]\",6699\n",
            "\t\\fmt,\"%3d%%\",5\n",
            "\t\\fmt,\"%.2d\",-5,\"|%.0d\",0,\"|%u\",-1\n",
            "\t\\fmt,\"plain.b\",\"unused\"\n",
            "\t\\fmt,\"lone_arg\"\n",
            "\t\\fmt,\"%0:s-%0:S\",\"ab\"\n",
            "\t\\fmt,\"%d/%d\",1,\"ok=%d\",7\n",
        );
        let program = Arc::new(crate::program::Program::parse("startup.s", src.as_bytes()).unwrap());
        let mut machine = super::Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let mut vm = test_vm();
        let mut host = NoopHost;

        let run_fmt = |vm: &mut super::QlieVm,
                       host: &mut NoopHost,
                       machine: &mut super::Machine,
                       idx: usize|
         -> String {
            assert!(vm.native(host, machine, &program.code[idx]).unwrap());
            machine.value("ResultStr[0]").unwrap().text()
        };

        // Prior ResultInt[0] must be cleared by `\fmt` after args are evaluated.
        machine.result(0, Value::Int(99));
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 0), "2/5");
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(0));

        // Reads previous ResultStr[0] ("2/5") before clearing results.
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 1), "  2/5");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 2), "あい   ");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 3), "   あい");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 4), "");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 5), "[c,$FF001A2B]");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 6), "  5%");
        assert_eq!(
            run_fmt(&mut vm, &mut host, &mut machine, 7),
            "-05|0|4294967295"
        );
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 8), "plain.b");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 9), "");
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 10), "ab-ab");
        // First pair ("%d/%d", 1) fails conversion (missing 2nd arg) and is skipped; second pair succeeds.
        assert_eq!(run_fmt(&mut vm, &mut host, &mut machine, 11), "ok=7");

        // Direct unit checks for edge cases: negative zero-padding, i32::MIN,
        // UTF-16 surrogate pair boundary, and budget enforcement.
        assert_eq!(
            format_native_fmt_pair("%.2d", &Value::Int(-5), FMT_OUTPUT_LIMIT).unwrap(),
            Some("-05".into())
        );
        assert_eq!(
            format_native_fmt_pair("%.0d", &Value::Int(0), FMT_OUTPUT_LIMIT).unwrap(),
            Some("0".into())
        );
        assert_eq!(
            format_native_fmt_pair("%d", &Value::Int(i32::MIN), FMT_OUTPUT_LIMIT).unwrap(),
            Some("-2147483648".into())
        );
        assert_eq!(
            format_native_fmt_pair("%-5.2s", &Value::Text("😀a".into()), FMT_OUTPUT_LIMIT).unwrap(),
            Some("😀   ".into())
        );
        assert_eq!(
            format_native_fmt_pair("%5.1s", &Value::Text("😀a".into()), FMT_OUTPUT_LIMIT).unwrap(),
            Some("     ".into())
        );
        assert!(format_native_fmt_pair("%2000000s", &Value::Text("a".into()), FMT_OUTPUT_LIMIT).is_err());
    }
}
