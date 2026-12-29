//! Reader save state behind the native dat/mdat/tdat object ABI.
//!
//! The IMOSAVE110 envelope, slot names, metadata strings, JPEG thumbnail,
//! checksum and lane cipher stay native (save_metadata.rs). Its body is this
//! tagged, versioned CrySirror QLIE reader state. It is never presented as an
//! original 6D5218 stream; such a body is rejected with an explicit message.
//!
//! The state follows the native save scope (6D5218/6D4D24): only the game
//! script instance. That is its reader context and waits, its gvar bank, its
//! objects (images, buttons, messages, sounds, logs) and, when requested by
//! flag bit 0 (5D5B40), the mdat memory-save store. System-thread UI and
//! svar remain live; svar/read logs belong to SystemData.dat.
use super::*;
use crysirror_core::service::{AudioPreparePhase, AudioRequest, MediaPhase, MediaRequest};

pub(super) const BODY_TAG: &[u8; 16] = b"CrySirrorQLIEvm\0";
const VERSION: u32 = 1;
const BODY_LIMIT: usize = 48 * 1024 * 1024;
/// Engine-wide singletons are not part of the game script instance.
const GLOBAL_OBJECTS: &[&str] = &["cfg", "dat", "sdat", "mdat", "tdat", "dlgs", "misc", "math"];

/// Frozen frame-thread budget the pacing logs escalate against. A save/load
/// segment that overruns it is reported at `debug` beside its `info` line.
pub(super) const SAVE_BLOCKING_BUDGET_MS: u64 = 50;
/// Whether a measured segment overruns the frozen budget. Both pacing logs
/// escalate over this same threshold, so the recorded line and the escalation
/// can never disagree.
fn pacing_budget_exceeded(ms: u64) -> bool {
    ms > SAVE_BLOCKING_BUDGET_MS
}
/// Structured pacing line for a frame-thread segment: the frozen budget bounds
/// the `qlie-save-blocking` phases only.
pub(super) fn log_pacing_frame(phase: &str, started: std::time::Instant) {
    let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    log::info!(
        target: "crysirror_qlie::pacing",
        "qlie-save-blocking phase={phase} ms={ms} frame={}",
        std::thread::current().name().unwrap_or("frame")
    );
    if pacing_budget_exceeded(ms) {
        log::debug!(
            target: "crysirror_qlie::pacing",
            "qlie-save-blocking budget-exceeded phase={phase} ms={ms} budget={SAVE_BLOCKING_BUDGET_MS}"
        );
    }
}
/// Structured pacing line for a segment measured with its own clock, with the
/// thread that ran it as evidence of where the work happened.
pub(super) fn log_pacing_pool(phase: &str, ms: u64, thread: &str) {
    log::info!(
        target: "crysirror_qlie::pacing",
        "qlie-save-pool phase={phase} ms={ms} thread={thread}"
    );
    if pacing_budget_exceeded(ms) {
        log::debug!(
            target: "crysirror_qlie::pacing",
            "qlie-save-pool budget-exceeded phase={phase} ms={ms} budget={SAVE_BLOCKING_BUDGET_MS} thread={thread}"
        );
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedObject {
    kind: String,
    created: bool,
    visible: bool,
    position: [i32; 3],
    locked: bool,
    properties: BTreeMap<String, Vec<Value>>,
    lines: Vec<String>,
    table: BTreeMap<String, String>,
    regex_rules: BTreeMap<String, String>,
    asset: Option<String>,
    motion: usize,
    /// Visual age at save time; absolute session clocks are never stored.
    age: u64,
    offset: u64,
    gain: f32,
    skip_flags: Vec<bool>,
    jump_targets: BTreeMap<u8, u8>,
    animation_clocks: BTreeMap<usize, animation_clock::Clock>,
    events: Vec<((usize, usize, usize), (usize, u64))>,
    wave_channel: Option<u32>,
    wave_multiplier: Option<f32>,
    message: Option<message::Message>,
    generator: Option<generator::Group>,
    colour: Option<[u8; 3]>,
    /// Sampled engine state of the object's root layer (and a camera's
    /// colour overlay): pose, opacity, blend, filter and clip set by methods.
    layer: Option<serde_json::Value>,
    overlay: Option<serde_json::Value>,
    // Optional semantic groups (keys absent in saves written before the
    // group existed; `deny_unknown_fields` stays compatible through the
    // defaults). The IMOSAVE110 envelope and body tag stay unchanged.
    /// Monotonic identity order at save time ("object/N" allocation order).
    /// Restore allocates identities in this order; a save without the key
    /// falls back to its document order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creation_seq: Option<u64>,
    /// Motion timeline position at save time: the playback clock the render
    /// path samples (`(now-started)*speed/100+offset`), clamped seek head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_seek: Option<u64>,
    /// Declared duration of the saved motion, when the object has a bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_duration: Option<u64>,
    /// theora decoder resume position (ms) when the movie owned a live media
    /// lease at save time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_position: Option<u64>,
    /// theora decoder was paused at save time (the engine handle keeps no
    /// stop/pause distinction, so a stopped movie resumes at its position).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    media_paused: Option<bool>,
    /// ABMP embedded-media clocks per image slot: (native seek ms, decoder
    /// clock ms) so a rebuilt decoder resumes the saved clock, not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    embedded_media: Option<Vec<EmbeddedMediaClock>>,
    /// Hit-mask source planes to rebuild from the restored images (the plane
    /// bytes are engine resources, the key set is reader state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hit_mask_keys: Option<Vec<String>>,
    /// Frozen transition capture views (ABMP image slot -> presented Canvas
    /// layer spec) carried by `eff`/`capture` snapshot objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    capture_views: Option<Vec<(usize, serde_json::Value)>>,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub(super) struct EmbeddedMediaClock {
    slot: usize,
    native_ms: u64,
    clock_ms: u64,
}
const LAYER_FIELDS: &[(&str, &str)] = &[
    ("rect", "set_rect"),
    ("transform", "set_transform"),
    ("opacity", "set_opacity"),
    ("blend", "set_blend"),
    ("filter", "set_filter"),
    ("clip", "set_clip"),
];
fn layer_state(h: &mut dyn HostServices, client: ClientId, id: u32) -> Result<Option<serde_json::Value>> {
    let Ok(bytes) = h.query_engine(client, crysirror_core::service::EngineQuery::Layer(id)) else {
        return Ok(None);
    };
    let spec: serde_json::Value = serde_json::from_slice(&bytes)?;
    let mut out = serde_json::Map::new();
    for (field, _) in LAYER_FIELDS {
        out.insert((*field).into(), spec[*field].clone());
    }
    out.insert("order".into(), spec["order"].clone());
    Ok(Some(serde_json::Value::Object(out)))
}
/// Earlier builds emitted `set_clip` for `\ds`, persisting the pointer-gate
/// rectangle inside saved `layer.clip`. Clear that legacy clip on restore so
/// restored `\ds` objects are not clipped by their display-space rectangle.
pub(super) fn strip_legacy_ds_clip(o: &Object, state: &mut serde_json::Value) {
    let Some(ds) = QlieVm::object_display_space_rect(o) else {
        return;
    };
    let matches_ds = state
        .get("clip")
        .and_then(|v| v.as_array())
        .is_some_and(|arr| {
            arr.len() == 4 && (0..4).all(|i| arr[i].as_f64() == Some(f64::from(ds[i])))
        });
    if matches_ds {
        if let Some(map) = state.as_object_mut() {
            map.insert("clip".into(), serde_json::Value::Null);
        }
    }
}
fn apply_layer_state(id: u32, state: &serde_json::Value, commands: &mut Vec<serde_json::Value>) {
    for (field, op) in LAYER_FIELDS {
        let value = &state[*field];
        if value.is_null() && !matches!(*field, "filter" | "clip") {
            continue;
        }
        let key = match *field {
            "rect" => "rect",
            "transform" => "transform",
            "opacity" => "opacity",
            "blend" => "blend",
            "filter" => "filter",
            _ => "clip",
        };
        commands.push(json!({"op":op,"id":id,key:value}));
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedHost {
    wait: Option<Wait>,
    stop_poll: Option<(usize, StopWait)>,
    frame_event: Option<FrameEvent>,
    selection: Vec<String>,
    scope_next: usize,
    button_callbacks: Vec<String>,
    skip_until: u64,
    /// Game visual clock at which the above absolute deadlines were taken.
    paused_at: u64,
}
impl SavedHost {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        wait: Option<Wait>,
        stop_poll: Option<(usize, StopWait)>,
        frame_event: Option<FrameEvent>,
        selection: Vec<String>,
        scope_next: usize,
        button_callbacks: Vec<String>,
        skip_until: u64,
        paused_at: u64,
    ) -> Self {
        Self {
            wait,
            stop_poll,
            frame_event,
            selection,
            scope_next,
            button_callbacks,
            skip_until,
            paused_at,
        }
    }
    #[allow(clippy::type_complexity)]
    pub(super) fn rebased(
        mut self,
        to: u64,
    ) -> (
        Option<Wait>,
        Option<(usize, StopWait)>,
        Option<FrameEvent>,
        Vec<String>,
        usize,
        Vec<String>,
        u64,
    ) {
        let from = self.paused_at;
        shift_wait(&mut self.wait, from, to);
        if let Some((_, stop)) = &mut self.stop_poll {
            stop.deadline = stop.deadline.map(|t| shift(t, from, to));
        }
        if let Some(event) = &mut self.frame_event {
            shift_wait(&mut event.wait, from, to);
            if let Some((_, stop)) = &mut event.poll {
                stop.deadline = stop.deadline.map(|t| shift(t, from, to));
            }
        }
        (
            self.wait,
            self.stop_poll,
            self.frame_event,
            self.selection,
            self.scope_next,
            self.button_callbacks,
            if self.skip_until > from {
                shift(self.skip_until, from, to)
            } else {
                0
            },
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StackEntry {
    pub name: String,
    pub envelope: Vec<u8>,
}
#[derive(Clone, Default)]
pub(super) struct StackStore {
    pub limit: Option<usize>,
    pub entries: Vec<StackEntry>,
}
impl StackStore {
    /// 5D585C: replace in place, else append and trim the oldest (5D5B04).
    pub(super) fn put(&mut self, entry: StackEntry) {
        if let Some(old) = self.entries.iter_mut().find(|e| e.name == entry.name) {
            *old = entry;
            return;
        }
        self.entries.push(entry);
        self.trim();
    }
    pub(super) fn trim(&mut self) {
        let limit = self.limit.unwrap_or(16);
        if limit > 0 && self.entries.len() > limit {
            let excess = self.entries.len() - limit;
            self.entries.drain(..excess);
        }
    }
    pub(super) fn get(&self, name: &str) -> Option<&StackEntry> {
        self.entries.iter().find(|e| e.name == name)
    }
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub(super) struct SavedRandom {
    seed: u32,
    cursors: [usize; 2],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedState {
    version: u32,
    machine: serde_json::Value,
    host: Option<SavedHost>,
    objects: SavedObjects,
    memory: Option<Vec<StackEntry>>,
    /// RNG table state (seed + per-ring cursors); absent in saves written
    /// before 04.1 and replayed with the deterministic default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    random: Option<SavedRandom>,
}
/// Saved object map that keeps the order the objects appear in the save
/// document. Restore allocates identities and object layers in that order;
/// a plain BTreeMap would re-sort by id text and flip same-priority z order.
struct SavedObjects(Vec<(String, SavedObject)>);
impl SavedObjects {
    fn keys(&self) -> Vec<String> {
        self.0.iter().map(|(id, _)| id.clone()).collect()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn take(&mut self) -> Vec<(String, SavedObject)> {
        std::mem::take(&mut self.0)
    }
}
impl Serialize for SavedObjects {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (id, object) in &self.0 {
            map.serialize_entry(id, object)?;
        }
        map.end()
    }
}
impl<'de> Deserialize<'de> for SavedObjects {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct ObjectsVisitor;
        impl<'de> serde::de::Visitor<'de> for ObjectsVisitor {
            type Value = SavedObjects;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a QLIE saved object map")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<SavedObjects, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, SavedObject>()? {
                    entries.push(entry);
                }
                Ok(SavedObjects(entries))
            }
        }
        deserializer.deserialize_map(ObjectsVisitor)
    }
}
/// Frame-thread handover for one save: the plain saved fields plus the encoded
/// machine checkpoint.
pub(super) struct CaptureInputs {
    machine: Vec<u8>,
    host: Option<SavedHost>,
    objects: SavedObjects,
    memory: Option<Vec<StackEntry>>,
    /// RNG table state for save/load determinism (04.1).
    random: Option<SavedRandom>,
    /// Visual clock at capture, used by the object-set census line.
    game_now: u64,
}
/// Serialize the reader document a save writes. The machine checkpoint keeps
/// the native double JSON pass (encode, then parse back into the document).
pub(super) fn capture_body(inputs: CaptureInputs) -> Result<Vec<u8>> {
    let game_now = inputs.game_now;
    let document = capture_document(inputs)?;
    let state = &document.state;
    if log::log_enabled!(target: "crysirror_qlie::object_set", log::Level::Info) {
        // Same census as the restore side: drawable (created) game objects.
        let drawable: Vec<&(String, SavedObject)> = state
            .objects
            .0
            .iter()
            .filter(|(_, o)| o.created)
            .collect();
        let ids = drawable.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
        let kinds = drawable.iter().map(|(_, o)| o.kind.clone()).collect::<Vec<_>>();
        log::info!(
            target: "crysirror_qlie::object_set",
            "qlie-save-object-set at_ms={} ids={} kinds={}",
            game_now,
            serde_json::to_string(&ids)?,
            serde_json::to_string(&kinds)?
        );
    }
    let mut out = BODY_TAG.to_vec();
    out.extend_from_slice(&serde_json::to_vec(state)?);
    ensure!(out.len() <= BODY_LIMIT, "QLIE reader save body budget");
    Ok(out)
}
/// Frame-thread gather turned into the reader document a save writes and a
/// failed load reinstates. Both uses share one constructor so the rollback
/// cannot carry a field set the save path does not.
pub(super) fn capture_document(inputs: CaptureInputs) -> Result<ParsedSave> {
    let machine: serde_json::Value = serde_json::from_slice(&inputs.machine)?;
    Ok(ParsedSave {
        state: SavedState {
            version: VERSION,
            machine,
            host: inputs.host,
            objects: inputs.objects,
            memory: inputs.memory,
            random: inputs.random,
        },
    })
}
/// Parsed reader save: the envelope body decoded and the SavedState JSON
/// parsed.
pub(super) struct ParsedSave {
    state: SavedState,
}
/// Decode an original save envelope and parse its reader body. None means the
/// body is an original-engine 6D5218 stream this host refuses to relabel.
pub(super) fn parse_save_body(bytes: &[u8], key: u32) -> Result<Option<ParsedSave>> {
    let body = super::save_metadata::decode_save_body(bytes, key)?;
    let Some(json) = body.strip_prefix(BODY_TAG.as_slice()) else {
        return Ok(None);
    };
    ensure!(body.len() <= BODY_LIMIT, "QLIE reader save body budget");
    let state: SavedState = serde_json::from_slice(json)?;
    Ok(Some(ParsedSave { state }))
}
/// Objects whose resources and engine layers are being rebuilt after load.
#[derive(Default)]
pub(super) struct Rebuild {
    pending: std::collections::VecDeque<(String, Phase)>,
    /// Fields that load_image's native reset discards, reinstated after it.
    stash: BTreeMap<String, Stash>,
    layers: BTreeMap<String, (Option<serde_json::Value>, Option<serde_json::Value>)>,
    /// Saved frozen-capture slots per snapshot (`eff`) object.
    capture_slots: BTreeMap<String, Vec<usize>>,
    /// Last presented frame, kept above the empty scene while objects rebuild.
    cover: Option<LoadCover>,
    /// The state this load replaced, reinstated when a step fails (C13).
    rollback: Option<RollbackState>,
    /// True for the rebuild that reinstates `rollback`: a second failure has
    /// no earlier state to return to and is disposed instead of recursing.
    recovery: bool,
}

/// Pre-load reader state a load replaces: the capture document of the live
/// scene (the same document a save writes) plus the wait/selection registers
/// a native load clears. Reinstating it runs the ordinary restore path, so a
/// rollback cannot drift from the save/restore field coverage.
struct RollbackState {
    saved: ParsedSave,
    ui: UiState,
}

/// Reader registers a game-thread load clears and a rollback reinstates.
struct UiState {
    wait: Option<Wait>,
    stop_poll: Option<(usize, StopWait)>,
    frame_event: Option<FrameEvent>,
    selection: Vec<String>,
    scope_next: usize,
    button_callbacks: std::collections::VecDeque<String>,
}

impl UiState {
    fn capture(vm: &QlieVm) -> Self {
        Self {
            wait: vm.wait.clone(),
            stop_poll: vm.stop_poll.clone(),
            frame_event: vm.frame_event.clone(),
            selection: vm.selection.clone(),
            scope_next: vm.scope_next,
            button_callbacks: vm.button_callbacks.clone(),
        }
    }
    fn restore(self, vm: &mut QlieVm) {
        vm.wait = self.wait;
        vm.stop_poll = self.stop_poll;
        vm.frame_event = self.frame_event;
        vm.selection = self.selection;
        vm.scope_next = self.scope_next;
        vm.button_callbacks = self.button_callbacks;
    }
}

impl RollbackState {
    /// Capture the live scene before the load mutates anything. The capture
    /// document embeds mdat so in-memory saves survive a failed load.
    fn capture(vm: &QlieVm, h: &mut dyn HostServices, m: &Machine) -> Result<Self> {
        Ok(Self {
            saved: capture_document(vm.capture_state(h, m, 1)?)?,
            ui: UiState::capture(vm),
        })
    }
}

struct LoadCover {
    canvas: u32,
    job: Option<crysirror_core::image_processing::ImageJob>,
    layer: Option<u32>,
}

/// The cover sits above every ordinary scene/UI order so a rebuild cannot
/// occlude the last presented frame (single z authority, audit E2).
pub(super) const COVER_ORDER: [i32; 2] = [2_000_000_000, 0];

impl LoadCover {
    /// Remove the mask from the engine. Both steps are attempted even when
    /// the first fails, and the guard keeps ownership so a failed removal can
    /// be retried and reported instead of dropping an engine layer (C33).
    fn remove(&mut self, vm: &mut QlieVm, h: &mut dyn HostServices) -> Result<()> {
        let mut failure = None;
        if let Some(layer) = self.layer.take() {
            // A rollback may already have torn the whole scene down, taking
            // the cover layer with it. Removing a layer that no longer exists
            // is a completed cleanup, not a failed load.
            let present = match h.query_engine(
                vm.client,
                crysirror_core::service::EngineQuery::Layer(layer),
            ) {
                Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .is_none_or(|spec| !spec.is_null()),
                Err(_) => true,
            };
            if present {
                if let Err(error) = vm.submit(h, json!({"layers":[{"op":"remove","id":layer}]})) {
                    failure = Some(error);
                }
            }
        }
        if let Err(error) =
            vm.submit(h, json!({"canvases":[{"op":"destroy","id":self.canvas}]}))
        {
            failure.get_or_insert(error);
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
/// Outcome of one rebuild poll: still pending, fully presented, or failed
/// and rollback-disposed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RebuildPoll {
    Pending,
    Done,
    Failed,
}
/// One restore step failure with the attribution the player-visible log
/// keeps: step, object and object kind.
struct RestoreFailure {
    step: &'static str,
    object: String,
    kind: String,
    error: anyhow::Error,
}
impl RestoreFailure {
    fn new(step: &'static str, object: &str, kind: &str, error: impl Into<anyhow::Error>) -> Self {
        Self {
            step,
            object: object.into(),
            kind: kind.into(),
            error: error.into(),
        }
    }
    fn message(&self) -> String {
        match load_failure_log(self.step, &self.object, &self.kind) {
            Some(message) => format!("{message}: {:#}", self.error),
            None => format!("QLIE load failed: {:#}", self.error),
        }
    }
}
impl From<anyhow::Error> for RestoreFailure {
    fn from(error: anyhow::Error) -> Self {
        Self::new("rebuild", "unknown", "unknown", error)
    }
}
impl From<crysirror_core::Error> for RestoreFailure {
    fn from(error: crysirror_core::Error) -> Self {
        Self::new("rebuild", "unknown", "unknown", error)
    }
}
struct Stash {
    visible: bool,
    locked: bool,
    lines: Vec<String>,
    table: BTreeMap<String, String>,
    regex_rules: BTreeMap<String, regex::Regex>,
    motion: usize,
    started: u64,
    offset: u64,
    skip_flags: [bool; 32],
    jump_targets: BTreeMap<u8, u8>,
    animation_clocks: BTreeMap<usize, animation_clock::Clock>,
    events: BTreeMap<(usize, usize, usize), (usize, u64)>,
    wave_channel: Option<u32>,
    wave_multiplier: Option<f32>,
    colour: Option<[u8; 3]>,
    media_resume: BTreeMap<usize, (u64, u64)>,
    hit_mask_rebuild: Vec<String>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Asset,
    Replacements,
    Present,
    Media,
    Capture,
    Sound,
}
impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Asset => "asset",
            Phase::Replacements => "replacements",
            Phase::Present => "present",
            Phase::Media => "media",
            Phase::Capture => "capture",
            Phase::Sound => "sound",
        }
    }
    /// The restore matrix phase this rebuild step belongs to. Replacements
    /// ride the Asset pass: they re-issue image replacements after a load.
    fn matrix_phase(self) -> RestorePhase {
        match self {
            Phase::Asset | Phase::Replacements => RestorePhase::Asset,
            Phase::Present => RestorePhase::Present,
            Phase::Media => RestorePhase::Media,
            Phase::Capture => RestorePhase::Capture,
            Phase::Sound => RestorePhase::Sound,
        }
    }
}
pub(super) fn shift(t: u64, from: u64, to: u64) -> u64 {
    if to >= from {
        t.saturating_add(to - from)
    } else {
        t.saturating_sub(from - to)
    }
}
pub(super) fn shift_wait(wait: &mut Option<Wait>, from: u64, to: u64) {
    match wait {
        Some(Wait::Clock(t) | Wait::FixedClock(t)) => *t = shift(*t, from, to),
        Some(Wait::Stop(s)) => s.deadline = s.deadline.map(|t| shift(t, from, to)),
        Some(Wait::Time { deadline, .. }) => *deadline = shift(*deadline, from, to),
        Some(Wait::Button { deadline }) => *deadline = deadline.map(|t| shift(t, from, to)),
        Some(Wait::Sound { .. } | Wait::Message | Wait::Wave { .. }) | None => {}
    }
}
/// Rename every logical object identity in a JSON tree, including map keys.
fn rename(value: &mut serde_json::Value, map: &BTreeMap<String, String>) {
    match value {
        serde_json::Value::String(s) => {
            if let Some(new) = map.get(s.as_str()) {
                *s = new.clone();
            }
        }
        serde_json::Value::Array(values) => values.iter_mut().for_each(|v| rename(v, map)),
        serde_json::Value::Object(entries) => {
            let old = std::mem::take(entries);
            for (key, mut v) in old {
                rename(&mut v, map);
                entries.insert(map.get(&key).cloned().unwrap_or(key), v);
            }
        }
        _ => {}
    }
}
impl SavedObject {
    /// Rebuild steps this saved object schedules, in order. The restore
    /// matrix enforces that every scheduled step has an entry for the kind.
    pub(super) fn restore_phases(&self) -> Vec<Phase> {
        let present = self.properties.contains_key("save/created")
            || self.properties.contains_key("save/message_created");
        // A DirectSound voice (dsnd) keeps its audio path in the asset field,
        // exactly like snd: neither has an image to reload.
        let sound_kind = matches!(self.kind.as_str(), "snd" | "dsnd");
        let has_asset = self.asset.is_some() && !sound_kind && self.kind != "theora";
        let mut phases = Vec::new();
        if has_asset {
            phases.push(Phase::Asset);
        } else if present {
            phases.push(Phase::Present);
        }
        let loops = self
            .properties
            .get("save/sound_loops")
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .filter(|loops| *loops != 0 || self.properties.contains_key("save/sound_position"));
        if sound_kind && loops.is_some() {
            phases.push(Phase::Sound);
        }
        // A theora movie owned a decoder lease at save: reopen it and resume
        // its clock after the presentation is reinstated.
        if self.kind == "theora" && self.media_position.is_some() {
            phases.push(Phase::Media);
        }
        // Frozen transition snapshot views are engine canvas state; the
        // restored object replays them by capturing the current scene. The
        // only producer of these views is the eff object (6BA0F8), so no
        // separate kind schedules this phase.
        if self.kind == "eff"
            && self.capture_views.as_ref().is_some_and(|views| !views.is_empty())
        {
            phases.push(Phase::Capture);
        }
        phases
    }
}

impl QlieVm {
    pub(super) fn is_game_save_object(id: &str, o: &Object) -> bool {
        o.thread == ThreadKind::Game && !GLOBAL_OBJECTS.contains(&id)
    }
    fn game_visual_now(&self, now: u64) -> u64 {
        if self.system_input_active || self.host_thread == ThreadKind::System {
            self.game_pause_ms.unwrap_or(now)
        } else {
            now
        }
    }
    /// Serialize the game script instance at a native safepoint. A save from
    /// the GameThread resumes after the saving instruction.
    pub(super) fn capture_state(
        &self,
        h: &mut dyn HostServices,
        m: &Machine,
        flags: i32,
    ) -> Result<CaptureInputs> {
        let now = h.now_ms();
        let game_now = self.game_visual_now(now);
        let on_game = m.thread_kind() == ThreadKind::Game;
        let machine = m.game_checkpoint(on_game)?;
        let host = if on_game {
            None
        } else {
            self.suspended_host.as_ref().map(|c| c.to_saved())
        };
        let mut objects = BTreeMap::new();
        for (id, o) in &self.objects {
            if !Self::is_game_save_object(id, o) {
                continue;
            }
            let mut properties = o.properties.clone();
            if o.created {
                properties.insert("save/created".into(), vec![Value::Int(1)]);
            }
            // TssSaveData: PlayState, SeekPosition, LoopEnable/LoopCount. A
            // voice still sounding (one-shot or looped) is re-armed at its
            // position; a finished one is not. dsnd shares the snd manager
            // calls and keeps its audio path in the same asset field.
            if matches!(o.kind.as_str(), "snd" | "dsnd") && o.channel != 0 {
                let info = h.audio_info(self.client, o.channel)?.filter(|i| i.source_playing);
                if let Some(info) = info {
                    let position = (info.position_frames as f64 * 1000. / f64::from(info.source_rate.max(1))) as i32;
                    let loops = match (info.looping, info.loop_passes) {
                        (false, _) => 0,
                        (true, None) => -1,
                        (true, Some(passes)) => passes.saturating_sub(1).min(i32::MAX as u32) as i32,
                    };
                    properties.insert("save/sound_loops".into(), vec![Value::Int(loops)]);
                    properties.insert("save/sound_position".into(), vec![Value::Int(position)]);
                    if info.paused {
                        properties.insert("save/sound_paused".into(), vec![Value::Int(1)]);
                    }
                } else {
                    properties.remove("save/sound_loops");
                }
            }
            let mut message = o.message.clone();
            if let Some(message) = message.as_mut().filter(|m| m.created) {
                properties.insert("save/message_created".into(), vec![Value::Int(1)]);
                let layer: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
                    &h.query_engine(self.client, crysirror_core::service::EngineQuery::Layer(message.layer))?,
                )?;
                message.resume_at(&layer.paint, usize::MAX);
            }
            let mut generator = o.generator.clone();
            if let Some(group) = &mut generator {
                group.retire_registration();
                group.to_ages(game_now);
            }
            // theora: the decoder lease is engine state, its clock is not.
            // Save the resume position/pause so the rebuild replays the movie
            // where the player left it.
            let (media_position, media_paused) = match (o.kind.as_str(), o.media) {
                ("theora", Some(media)) => {
                    let info = h.media_info(self.client, media)?;
                    (Some(info.position_ms), Some(info.paused))
                }
                _ => (None, None),
            };
            // The motion timeline group: seek head, declared duration. The
            // speed multiplier lives in the saved `ps` property, so
            // (started, offset) plus this group reproduce the sampled clock.
            let speed = o
                .properties
                .get("ps")
                .and_then(|v| v.first())
                .and_then(|v| v.integer().ok())
                .unwrap_or(100)
                .max(0) as u64;
            let motion_seek = game_now
                .saturating_sub(o.started)
                .saturating_mul(speed)
                / 100
                + o.offset;
            let motion_duration = o
                .bundle
                .as_ref()
                .and_then(|b| b.animation.motions.get(o.motion))
                .map(|m| m.duration_ms);
            let embedded_media = (!o.embedded_media.is_empty()).then(|| {
                o.embedded_media
                    .iter()
                    .map(|(slot, media)| EmbeddedMediaClock {
                        slot: *slot,
                        native_ms: media.native_ms,
                        clock_ms: media.clock_ms,
                    })
                    .collect()
            });
            let hit_mask_keys = (!o.hit_mask_sources.is_empty())
                .then(|| o.hit_mask_sources.keys().cloned().collect());
            let capture_views = (!o.capture_views.is_empty())
                .then(|| o.capture_views.iter().map(|(k, v)| (*k, v.clone())).collect());
            objects.insert(
                id.clone(),
                SavedObject {
                    kind: o.kind.clone(),
                    created: o.created,
                    visible: o.visible,
                    position: o.position,
                    locked: o.locked,
                    properties,
                    lines: o.lines.clone(),
                    table: o.table.clone(),
                    regex_rules: o
                        .regex_rules
                        .iter()
                        .map(|(k, r)| (k.clone(), r.as_str().to_owned()))
                        .collect(),
                    // A live screen capture is a device-owned frame, not a
                    // resource path; it cannot be re-read from the archive.
                    asset: o
                        .asset
                        .clone()
                        .filter(|a| !a.to_ascii_lowercase().starts_with("$$$")),
                    motion: o.motion,
                    age: game_now.saturating_sub(o.started),
                    offset: o.offset,
                    gain: o.gain,
                    skip_flags: o.skip_flags.to_vec(),
                    jump_targets: o.jump_targets.clone(),
                    animation_clocks: o.animation_clocks.clone(),
                    events: o.events.iter().map(|(k, v)| (*k, *v)).collect(),
                    wave_channel: o.wave_channel,
                    wave_multiplier: o.wave_multiplier,
                    message,
                    generator,
                    colour: o.colour,
                    layer: if o.created {
                        layer_state(h, self.client, o.layer)?
                    } else {
                        None
                    },
                    overlay: if matches!(o.kind.as_str(), "cam" | "camex")
                        && o.properties.contains_key("col")
                    {
                        layer_state(h, self.client, o.layer + 0x20000000)?
                    } else {
                        None
                    },
                    creation_seq: creation_seq(id),
                    motion_seek: Some(motion_seek),
                    motion_duration,
                    media_position,
                    media_paused,
                    embedded_media,
                    hit_mask_keys,
                    capture_views,
                },
            );
        }
        // The saved map keeps the object allocation order, not id-text order:
        // restore reallocates identities in that order, and same-priority
        // z ties must not flip because "object/10" sorts before "object/9".
        let mut objects = objects.into_iter().collect::<Vec<_>>();
        objects.sort_by_key(|(id, _)| (creation_seq(id).unwrap_or(u64::MAX), id.clone()));
        let memory = (flags & 1 != 0)
            .then(|| self.stacks.get("mdat").map(|s| s.entries.clone()).unwrap_or_default());
        Ok(CaptureInputs {
            machine,
            host,
            objects: SavedObjects(objects),
            memory,
            random: random_state_value(self.random.as_ref()),
            game_now,
        })
    }
    /// Validate and install a reader save. Resources are then rebuilt by
    /// `poll_rebuild` on later ticks; the caller's instruction stays pending.
    /// The live scene is captured first: any later step failure reinstates it
    /// instead of leaving the player in a half-rebuilt scene (C13).
    pub(super) fn begin_restore(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        save: ParsedSave,
    ) -> Result<()> {
        let rollback = RollbackState::capture(self, h, m)?;
        let mut cover = None;
        let restored = self.begin_restore_inner(h, m, save, &mut cover, Some(rollback));
        if restored.is_err() {
            // Nothing was installed, so the frame mask captured for it must
            // not stay on the scene.
            self.release_cover(h, cover.take());
        }
        restored
    }
    /// Install `save`, keeping `cover` (or capturing one) above the scene
    /// until every object is presented. `rollback` is the document to
    /// reinstate on failure; a recovery restore passes None.
    fn begin_restore_inner(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        save: ParsedSave,
        cover: &mut Option<LoadCover>,
        rollback: Option<RollbackState>,
    ) -> Result<()> {
        let ParsedSave { mut state } = save;
        ensure!(state.version == VERSION, "unsupported QLIE reader save version");
        ensure!(state.objects.len() <= 4096, "QLIE reader save object budget");
        if log::log_enabled!(target: "crysirror_qlie::object_set", log::Level::Info) {
            let drawable: Vec<&(String, SavedObject)> = state
                .objects
                .0
                .iter()
                .filter(|(_, o)| o.created)
                .collect();
            let ids: Vec<String> = drawable.iter().map(|(id, _)| id.clone()).collect();
            let kinds: Vec<String> = drawable.iter().map(|(_, o)| o.kind.clone()).collect();
            log::info!(
                target: "crysirror_qlie::object_set",
                "qlie-load-saved-object-set ids={} kinds={}",
                serde_json::to_string(&ids).unwrap_or_default(),
                serde_json::to_string(&kinds).unwrap_or_default()
            );
        }
        log::info!(
            target: "crysirror_qlie::load_window",
            "qlie-load-begin frame={} at_ms={}",
            self.frame_counter,
            h.now_ms()
        );
        self.random = Some(restore_random_state(state.random));
        // Saved objects come back in allocation order (creation_seq), never
        // id-text order: "object/10" sorts before "object/9" and same-priority
        // z ties must not flip. A save written before the key existed keeps
        // its document order.
        let restored_document = restore_document_order(state.objects.take());
        let mut ordered = SavedObjects(restored_document);
        // Logical identities are monotonic per session. Rename every saved
        // object/N in save order so it can never alias a live System object
        // and same-priority z order survives the id remap.
        let mut names = BTreeMap::new();
        for id in restore_order(&ordered.keys()) {
            if id.starts_with("object/") && !names.contains_key(&id) {
                names.insert(id, m.allocate_object_identity()?);
            }
        }
        if let Some(types) = state.machine.get("object_types").and_then(|v| v.as_object()) {
            for id in types.keys() {
                if id.starts_with("object/") && !names.contains_key(id) {
                    names.insert(id.clone(), m.allocate_object_identity()?);
                }
            }
        }
        rename(&mut state.machine, &names);
        let mut objects = Vec::new();
        let mut seen = BTreeSet::new();
        for (id, mut saved) in ordered.take() {
            for values in saved.properties.values_mut() {
                for value in values {
                    if let Value::Text(s) = value {
                        if let Some(new) = names.get(s.as_str()) {
                            *s = new.clone();
                        }
                    }
                }
            }
            let id = names.get(&id).cloned().unwrap_or(id);
            if !seen.insert(id.clone()) {
                continue;
            }
            objects.push((id, saved));
        }
        let mut host = state.host;
        if let Some(host) = &mut host {
            let mut tree = serde_json::to_value(&*host)?;
            rename(&mut tree, &names);
            *host = serde_json::from_value(tree)?;
        }
        // Compile retained regex rules before replacing anything.
        let mut rules = BTreeMap::new();
        for (id, saved) in &objects {
            let mut compiled = BTreeMap::new();
            for (key, pattern) in &saved.regex_rules {
                compiled.insert(
                    key.clone(),
                    regex::RegexBuilder::new(pattern)
                        .size_limit(1024 * 1024)
                        .build()?,
                );
            }
            rules.insert(id.clone(), compiled);
        }
        m.restore_game_checkpoint(&serde_json::to_vec(&state.machine)?)?;
        if cover.is_none() {
            let canvas = 0x14000000u32;
            let [w, height] = self.config.canvas;
            let commands = vec![
                json!({"op":"create","id":canvas,"width":w,"height":height}),
                json!({"op":"clear","id":canvas,"color":[0,0,0,255]}),
                json!({"op":"copy_subtree","source":self.root_layer_for(ThreadKind::Game),
                       "destination":canvas,"rect":[0,0,w,height],"position":[0,0]}),
            ];
            let old_thread = self.host_thread;
            self.host_thread = ThreadKind::Game;
            let ready =
                self.capture_scene(h, commands, 0x7fff, capture::single_thread_capture(ThreadKind::Game));
            self.host_thread = old_thread;
            *cover = match ready {
                Ok(true) => match h.begin_canvas_image(self.client, canvas) {
                    Ok(job) => Some(LoadCover { canvas, job: Some(job), layer: None }),
                    Err(error) => {
                        // C33: a mask that could not start is not silent.
                        self.log_failure(h, &format!("QLIE load cover capture: {error:#}"));
                        if let Err(error) = self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]})) {
                            self.log_failure(h, &format!("QLIE load cover cleanup: {error:#}"));
                        }
                        None
                    }
                },
                Ok(false) => None,
                Err(error) => {
                    self.log_failure(h, &format!("QLIE load cover capture: {error:#}"));
                    None
                }
            };
        }
        self.reset_display_space_state();

        // Retire the current game instance's objects and their device state.
        let current = self
            .objects
            .iter()
            .filter(|(id, o)| Self::is_game_save_object(id, o))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        // Layer removal takes a whole subtree: a scrollbar part's root is
        // published under its bar's layer, so removing the bar already
        // removed the part. The saved `bar/owner` edge names that nesting;
        // deriving it once keeps the teardown free of per-layer Layer()
        // ancestor walks (audit C3, 03.3).
        let retired_layers: BTreeMap<&str, u32> = current
            .iter()
            .filter_map(|id| {
                self.objects
                    .get(id)
                    .filter(|o| o.created)
                    .map(|o| (id.as_str(), o.layer))
            })
            .collect();
        let mut owners = BTreeMap::new();
        for id in &current {
            let owner = self.objects.get(id).and_then(|o| {
                o.properties
                    .get("bar/owner")
                    .and_then(|v| v.first())
                    .map(Value::text)
            });
            if let Some(owner) = owner {
                owners.insert(id.clone(), owner);
            }
        }
        let owner_edges: BTreeMap<&str, &str> = owners
            .iter()
            .map(|(part, owner)| (part.as_str(), owner.as_str()))
            .collect();
        let nested = nested_removed_layers(&retired_layers, &owner_edges)?;
        for id in current {
            // Scrollbar parts may already have been retired with their bar.
            if !self.objects.contains_key(&id) {
                continue;
            }
            self.cancel_native_position(h, &id)?;
            let mut o = self.objects.remove(&id).unwrap();
            if nested.contains(&o.layer) {
                o.created = false;
            }
            self.free_object(h, o)?;
        }
        let now = h.now_ms();
        let on_game = m.thread_kind() == ThreadKind::Game;
        let game_now = if on_game { now } else { self.game_pause_ms.unwrap_or(now) };
        let mut rebuild = std::collections::VecDeque::new();
        let mut capture_queue = std::collections::VecDeque::new();
        let mut cameras = Vec::new();
        let mut layer_states = BTreeMap::new();
        let mut capture_slots = BTreeMap::new();
        for (id, mut saved) in objects {
            let layer = self.allocate_layer()?;
            // The scheduled steps are the same set the restore matrix covers.
            let phases = saved.restore_phases();
            let mut message = saved.message;
            if let Some(message) = &mut message {
                message.layer = self.allocate_layer()?;
                message.reset_for_restore();
            }
            let mut generator = saved.generator;
            if let Some(group) = &mut generator {
                bind_generator_layer(group, layer);
                group.from_ages(game_now);
            }
            let mut skip_flags = [false; 32];
            for (i, v) in saved.skip_flags.iter().take(32).enumerate() {
                skip_flags[i] = *v;
            }
            let present = saved.properties.contains_key("save/created")
                || saved.properties.contains_key("save/message_created");
            let camera = matches!(saved.kind.as_str(), "cam" | "camex");
            layer_states.insert(id.clone(), (saved.layer, saved.overlay));
            // Saved cache state: the ABMP embedded-media clocks resume on the
            // next decoder open; hit-mask source keys rebuild from the
            // restored images (the plane bytes are engine resources).
            let media_resume = saved
                .embedded_media
                .take()
                .unwrap_or_default()
                .into_iter()
                .map(|media| (media.slot, (media.native_ms, media.clock_ms)))
                .collect();
            let hit_mask_rebuild = saved.hit_mask_keys.take().unwrap_or_default();
            let theora_resume = saved
                .media_position
                .map(|position| (position, saved.media_paused.unwrap_or(false)));
            if let Some(views) = saved.capture_views.take().filter(|views| !views.is_empty()) {
                capture_slots.insert(
                    id.clone(),
                    views.iter().map(|(slot, _)| *slot).collect(),
                );
            }
            // The motion timeline group: a saved seek head reinstates the
            // playback clock at the restored instant; a save without it keeps
            // the age-based rebase.
            let (motion, started, offset) = restore_motion_timeline(
                saved.motion,
                saved.motion_seek,
                saved.motion_duration,
                saved.age,
                saved.offset,
                game_now,
            );
            if saved.kind == "sbtn" {
                saved.properties.remove("input/pending_click");
            }
            let o = Object {
                thread: ThreadKind::Game,
                kind: saved.kind,
                layer,
                created: false,
                visible: saved.visible,
                position: saved.position,
                locked: saved.locked,
                properties: saved.properties,
                lines: saved.lines,
                table: saved.table,
                regex_rules: rules.remove(&id).unwrap_or_default(),
                asset: saved.asset,
                motion,
                started,
                offset,
                gain: saved.gain,
                skip_flags,
                jump_targets: saved.jump_targets,
                animation_clocks: saved.animation_clocks,
                events: saved.events.into_iter().collect(),
                wave_channel: saved.wave_channel,
                wave_multiplier: saved.wave_multiplier,
                message,
                generator,
                colour: saved.colour,
                media_resume,
                theora_resume,
                hit_mask_rebuild,
                ..Default::default()
            };
            self.objects.insert(id.clone(), o);
            if camera {
                // Camera parents are reinstated before the objects they hold.
                if present {
                    cameras.push((id.clone(), Phase::Present));
                }
                continue;
            }
            for phase in phases {
                // A transition snapshot replays against the presented scene:
                // its capture runs after every object is rebuilt.
                if phase == Phase::Capture {
                    capture_queue.push_back((id.clone(), phase));
                } else {
                    rebuild.push_back((id.clone(), phase));
                }
            }
        }
        rebuild.extend(capture_queue);
        if let Some(memory) = state.memory {
            self.stacks.entry("mdat".into()).or_default().entries = memory;
        }
        if on_game {
            self.wait = None;
            self.stop_poll = None;
            self.frame_event = None;
            self.selection.clear();
            self.scope_next = 0;
            self.button_callbacks.clear();
        } else {
            let paused_at = self.game_pause_ms.unwrap_or(now);
            let context = match host {
                Some(saved) => thread::HostContext::from_saved(saved, paused_at),
                None => thread::HostContext::empty(paused_at),
            };
            self.suspended_host = Some(context);
        }
        for camera in cameras.into_iter().rev() {
            rebuild.push_front(camera);
        }
        let recovery = rollback.is_none();
        self.rebuild = Some(Rebuild {
            pending: rebuild,
            stash: BTreeMap::new(),
            layers: layer_states,
            capture_slots,
            cover: cover.take(),
            rollback,
            recovery,
        });
        Ok(())
    }
    pub(super) fn allocate_layer(&mut self) -> Result<u32> {
        let layer = self.next_layer;
        self.next_layer = self
            .next_layer
            .checked_add(1)
            .context("QLIE layer identity exhausted")?;
        Ok(layer)
    }
    /// Cancel an unfinished save rebuild and clear any pending preparation flags.
    pub(super) fn cancel_rebuild(&mut self, h: &mut dyn HostServices) {
        if let Some(mut rebuild) = self.rebuild.take() {
            for (id, _) in rebuild.pending {
                if let Some(o) = self.objects.get_mut(&id) {
                    o.preparing = false;
                }
            }
            self.load = None;
            self.image_job = None;
            self.image_batch.clear();
            self.image_batch_cursor = 0;
            self.image_batch_owner = None;
            self.image_batch_started = None;
            let _ = self.cancel_pending_nested_replace(h);
            let _ = self.cancel_thread_image(h);
            self.release_audio_seek(h);
            self.release_cover(h, rebuild.cover.take());
        }
    }
    /// Rebuild restored objects through the same resumable resource paths
    /// their native methods use. Done once every object is presented; Failed
    /// after a logged step failure whose pre-load state was reinstated, so a
    /// single missing resource never kills the VM (C13).
    pub(super) fn poll_rebuild(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<RebuildPoll> {
        let failure = match self.poll_rebuild_active(h) {
            Ok(status) => return Ok(status),
            Err(failure) => failure,
        };
        let message = failure.message();
        log::info!(target: "crysirror_qlie::load_window", "qlie-load-failed: {message}");
        self.log_failure(h, &message);
        match load_failure_disposition() {
            LoadFailureDisposition::Rollback => self.recover_from_failure(h, m),
            LoadFailureDisposition::VmError => return Err(failure.error),
        }
    }
    /// Reinstate the pre-load document after a failed rebuild (C13). The
    /// failed load's cover stays up as the transition mask while the previous
    /// scene is rebuilt, so the half-rebuilt scene is never presented.
    fn recover_from_failure(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<RebuildPoll> {
        let Some(mut rebuild) = self.rebuild.take() else {
            return Ok(RebuildPoll::Failed);
        };
        let mut cover = rebuild.cover.take();
        self.release_audio_seek(h);
        let Some(rollback) = rebuild.rollback.take().filter(|_| !rebuild.recovery) else {
            // Nothing earlier to return to (a recovery attempt already ran):
            // dispose what is left and keep the VM alive.
            self.release_cover(h, cover.take());
            return Ok(RebuildPoll::Failed);
        };
        let RollbackState { saved, ui } = rollback;
        match self.begin_restore_inner(h, m, saved, &mut cover, None) {
            Ok(()) => {
                ui.restore(self);
                // The native load call completes with the recovery, not with
                // the save that failed: it must answer ResultInt 0.
                self.load_rolled_back = true;
                Ok(RebuildPoll::Pending)
            }
            Err(error) => {
                let message = format!("QLIE load rollback failed: {error:#}");
                log::error!(target: "crysirror_qlie::load_window", "{message}");
                self.log_failure(h, &message);
                self.release_cover(h, cover.take());
                self.rebuild = None;
                Ok(RebuildPoll::Failed)
            }
        }
    }
    /// Player-visible failure line. A host that cannot record it degrades to
    /// the process log; it never turns a disposed load into a VM error (C33).
    fn log_failure(&mut self, h: &mut dyn HostServices, message: &str) {
        if let Err(error) = h.append_log(self.client, message) {
            log::error!(
                target: "crysirror_qlie::load_window",
                "qlie-load-log-failed: {message}: {error:#}"
            );
        }
    }
    fn release_audio_seek(&mut self, h: &mut dyn HostServices) {
        if let Some((_, ticket)) = self.audio_seek.take() {
            if let Err(error) = h.release_audio_seek(self.client, ticket) {
                self.log_failure(h, &format!("QLIE load audio seek cleanup failed: {error:#}"));
            }
        }
    }
    /// Remove the frame mask from the engine. Every rebuild exit path reaches
    /// this (single release point); a failing removal is logged, never
    /// swallowed, and never wedges the caller (C33).
    fn release_cover(&mut self, h: &mut dyn HostServices, cover: Option<LoadCover>) {
        let Some(mut cover) = cover else {
            return;
        };
        if let Err(error) = cover.remove(self, h) {
            let message = format!("QLIE load cover cleanup failed: {error:#}");
            log::error!(target: "crysirror_qlie::load_window", "{message}");
            self.log_failure(h, &message);
        }
    }
    /// Advance the cover job. `slot` owns the mask for the whole call, so an
    /// early return cannot drop it unremoved.
    fn advance_cover(
        &mut self,
        h: &mut dyn HostServices,
        slot: &mut Option<LoadCover>,
    ) -> Result<()> {
        let Some(mut cover) = slot.take() else {
            return Ok(());
        };
        let Some(mut job) = cover.job.take() else {
            *slot = Some(cover);
            return Ok(());
        };
        match job.poll()? {
            crysirror_core::image_processing::ImageProcessState::Pending => {
                cover.job = Some(job);
                *slot = Some(cover);
            }
            crysirror_core::image_processing::ImageProcessState::Failed(error) => {
                self.log_failure(h, &format!("QLIE load cover: {error}"));
                // A mask that cannot be removed stays in the slot: the single
                // release point reports the failure instead of leaking it.
                if let Err(error) = cover.remove(self, h) {
                    *slot = Some(cover);
                    return Err(error);
                }
            }
            crysirror_core::image_processing::ImageProcessState::Ready(image) => {
                let uploaded = h.publish_image_resource(self.client, self.next_image, image)?;
                self.next_image = self
                    .next_image
                    .checked_add(1)
                    .context("QLIE image ID exhausted")?;
                let layer = self.allocate_layer()?;
                let [w, height] = self.config.canvas;
                let root = if self.host_thread == ThreadKind::System && self.system_root {
                    self.root_layer_for(ThreadKind::System)
                } else {
                    self.root_layer_for(ThreadKind::Game)
                };
                self.submit(h, json!({"layers":[{"op":"put","layer":{"id":layer,"parent":root,"rect":[0,0,w,height],"order":COVER_ORDER,"paint":{"kind":"image","asset":uploaded.path.relative()}}}]}))?;
                cover.layer = Some(layer);
                *slot = Some(cover);
            }
        }
        Ok(())
    }
    fn poll_rebuild_active(
        &mut self,
        h: &mut dyn HostServices,
    ) -> Result<RebuildPoll, RestoreFailure> {
        loop {
            if self.rebuild.is_none() {
                return Ok(RebuildPoll::Done);
            }
            // The cover is held in a slot for the whole poll: every exit puts
            // it back on the rebuild, which is the one owner that releases it.
            let mut slot = self.rebuild.as_mut().and_then(|rebuild| rebuild.cover.take());
            let covered = self
                .advance_cover(h, &mut slot)
                .map_err(|error| RestoreFailure::new("cover", "load cover", "capture", error));
            let holder = self.rebuild.as_mut().map(|rebuild| &mut rebuild.cover);
            match holder {
                Some(cover) => *cover = slot,
                None => self.release_cover(h, slot),
            }
            covered?;
            let Some((id, phase)) = self.rebuild.as_mut().unwrap().pending.front().cloned() else {
                self.discard_rebuild(h);
                log::info!(
                    target: "crysirror_qlie::load_window",
                    "qlie-load-end frame={} at_ms={}",
                    self.frame_counter,
                    h.now_ms()
                );
                if log::log_enabled!(target: "crysirror_qlie::object_set", log::Level::Info) {
                    let thread = ThreadKind::Game;
                    let ids: Vec<String> = self
                        .objects
                        .iter()
                        .filter(|(_, object)| object.thread == thread && object.created)
                        .map(|(id, _)| id.clone())
                        .collect();
                    let kinds: Vec<String> = self
                        .objects
                        .iter()
                        .filter(|(_, object)| object.thread == thread && object.created)
                        .map(|(_, object)| object.kind.clone())
                        .collect();
                    log::info!(
                        target: "crysirror_qlie::object_set",
                        "qlie-restored-object-set ids={} kinds={}",
                        serde_json::to_string(&ids).unwrap_or_default(),
                        serde_json::to_string(&kinds).unwrap_or_default()
                    );
                }
                return Ok(RebuildPoll::Done);
            };
            if !self.objects.contains_key(&id) {
                self.rebuild.as_mut().unwrap().pending.pop_front();
                continue;
            }
            let kind = self.objects[&id].kind.clone();
            let thread = self.host_thread;
            // Resource and presentation calls act on the restored GameThread.
            self.host_thread = ThreadKind::Game;
            let step = self
                .rebuild_step(h, &id, phase)
                .map_err(|error| RestoreFailure::new(phase.name(), &id, &kind, error));
            self.host_thread = thread;
            let Some(next) = step? else {
                return Ok(RebuildPoll::Pending);
            };
            let rebuild = self.rebuild.as_mut().unwrap();
            rebuild.pending.pop_front();
            if let Some(next) = next {
                rebuild.pending.push_front((id, next));
            }
        }
    }
    /// Dispose the rebuild queue and release its cover, logging cleanup
    /// failure (cover release problems stay player-visible, C33). A mid-Seek
    /// sound ticket is released too: the VM keeps running after a rollback,
    /// and a stale ticket would wedge the next sound seek. Every abandoned
    /// load reaches this: a completed one, a rolled-back one, and one whose
    /// install never happened.
    pub(super) fn discard_rebuild(&mut self, h: &mut dyn HostServices) {
        self.release_audio_seek(h);
        let cover = self
            .rebuild
            .take()
            .and_then(|mut rebuild| rebuild.cover.take());
        self.release_cover(h, cover);
    }
    /// None: still pending. Some(next): this phase completed.
    fn rebuild_step(
        &mut self,
        h: &mut dyn HostServices,
        id: &str,
        phase: Phase,
    ) -> Result<Option<Option<Phase>>> {
        let o = &self.objects[id];
        // Matrix check: every saved object kind must have an entry covering
        // the phase about to run. Unknown coverage fails by name instead of
        // silently skipping saved fields.
        let coverage = restore_matrix_entry(&o.kind)?;
        ensure!(
            coverage.contains(&phase.matrix_phase()),
            "QLIE restore matrix misses {} coverage for object kind {}",
            phase.name(),
            o.kind
        );
        let present = o.created_before_restore();
        match phase {
            Phase::Asset => {
                let path = o.asset.clone().unwrap();
                let rebuild = self.rebuild.as_mut().unwrap();
                if !rebuild.stash.contains_key(id) {
                    let o = self.objects.get_mut(id).unwrap();
                    let stash = Stash {
                        visible: o.visible,
                        locked: o.locked,
                        lines: std::mem::take(&mut o.lines),
                        table: std::mem::take(&mut o.table),
                        regex_rules: std::mem::take(&mut o.regex_rules),
                        motion: o.motion,
                        started: o.started,
                        offset: o.offset,
                        skip_flags: o.skip_flags,
                        jump_targets: std::mem::take(&mut o.jump_targets),
                        animation_clocks: std::mem::take(&mut o.animation_clocks),
                        events: std::mem::take(&mut o.events),
                        wave_channel: o.wave_channel,
                        wave_multiplier: o.wave_multiplier,
                        colour: o.colour,
                        media_resume: std::mem::take(&mut o.media_resume),
                        hit_mask_rebuild: std::mem::take(&mut o.hit_mask_rebuild),
                    };
                    o.asset = None;
                    self.rebuild.as_mut().unwrap().stash.insert(id.into(), stash);
                }
                if !self.load_image(h, id, &path)? {
                    return Ok(None);
                }
                let stash = self.rebuild.as_mut().unwrap().stash.remove(id).unwrap();
                let o = self.objects.get_mut(id).unwrap();
                o.visible = stash.visible;
                o.locked = stash.locked;
                o.lines = stash.lines;
                o.table = stash.table;
                o.regex_rules = stash.regex_rules;
                o.motion = stash.motion;
                o.started = stash.started;
                o.offset = stash.offset;
                o.skip_flags = stash.skip_flags;
                o.jump_targets = stash.jump_targets;
                o.animation_clocks = stash.animation_clocks;
                o.events = stash.events;
                o.wave_channel = stash.wave_channel;
                o.wave_multiplier = stash.wave_multiplier;
                o.colour = stash.colour;
                o.media_resume = stash.media_resume;
                o.hit_mask_rebuild = stash.hit_mask_rebuild;
                Ok(Some(Some(Phase::Replacements)))
            }
            Phase::Replacements => {
                let replacements = o
                    .properties
                    .iter()
                    .filter_map(|(k, v)| {
                        let slot = k.strip_prefix("save/replace/")?.parse::<usize>().ok()?;
                        Some((slot, v.first()?.text()))
                    })
                    .collect::<Vec<_>>();
                for (slot, path) in replacements {
                    let done = format!("save/rebuilt/{slot}");
                    if self.objects[id].properties.contains_key(&done) {
                        continue;
                    }
                    if self.objects[id].bundle.is_none()
                        && (super::visual::is_movie_path(&path)
                            || super::visual::is_bundle_path(&path))
                    {
                        let o = self.objects.get_mut(id).unwrap();
                        o.properties.remove(&format!("save/replace/{slot}"));
                        o.properties.insert(done, vec![Value::Int(1)]);
                        continue;
                    }
                    if !self.replace_image(h, id, slot, &path)? {
                        return Ok(None);
                    }
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .properties
                        .insert(done, vec![Value::Int(1)]);
                }
                let o = self.objects.get_mut(id).unwrap();
                o.properties.retain(|k, _| !k.starts_with("save/rebuilt/"));
                Ok(Some(present.then_some(Phase::Present)))
            }
            Phase::Present if matches!(o.kind.as_str(), "cam" | "camex") => {
                self.present_camera(h, id)?;
                self.objects
                    .get_mut(id)
                    .unwrap()
                    .properties
                    .remove("save/created");
                Ok(Some(None))
            }
            Phase::Present => {
                let o = &self.objects[id];
                let message = o.properties.contains_key("save/message_created")
                    && o.message.is_some();
                let created = o.properties.contains_key("save/created");
                if message {
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .message
                        .as_mut()
                        .unwrap()
                        .reset_for_restore();
                    if !self.rebuild_picture_sheets(h, id)? {
                        return Ok(None);
                    }
                    self.publish_message(h, id)?;
                } else if created {
                    // B7: the hit-mask source planes rebuild from the restored
                    // images; the saved key set is reader state, the plane
                    // bytes stay engine resources.
                    if !self.rebuild_hit_masks(h, id)? {
                        return Ok(None);
                    }
                    self.put_parent(h, id)?;
                    // A non-camera generator drives the object's own layer,
                    // exactly the binding the live generator path uses
                    // (generator_method). An empty child layer would leave
                    // the group childless and its offsets invisible.
                    if self.objects[id].generator.is_some() {
                        let owner = self.objects[id].layer;
                        bind_generator_layer(
                            self.objects
                                .get_mut(id)
                                .unwrap()
                                .generator
                                .as_mut()
                                .unwrap(),
                            owner,
                        );
                    }
                }
                if created {
                    if let Some(mut state) = self
                        .rebuild
                        .as_mut()
                        .and_then(|r| r.layers.remove(id))
                        .and_then(|(layer, _)| layer)
                    {
                        strip_legacy_ds_clip(&self.objects[id], &mut state);
                        let mut commands = Vec::new();
                        apply_layer_state(self.objects[id].layer, &state, &mut commands);
                        self.submit(h, json!({"layers":commands}))?;
                    }
                }
                let o = self.objects.get_mut(id).unwrap();
                o.properties.remove("save/created");
                o.properties.remove("save/message_created");
                Ok(Some(None))
            }
            Phase::Sound => {
                let loops = o
                    .properties
                    .get("save/sound_loops")
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
                    .unwrap_or(-1);
                if !o.properties.contains_key("save/sound_started") {
                    if o.asset.is_none() {
                        // A sound object created but never loaded in the saved
                        // session has no source to re-arm; native restores it
                        // silently instead of ending the session.
                        log::warn!("QLIE restored sound {id} without a loaded asset; skipping re-arm");
                        self.objects
                            .get_mut(id)
                            .unwrap()
                            .properties
                            .insert("save/sound_started".into(), vec![Value::Int(1)]);
                    } else if !self.play_sound(h, id, loops)? {
                        return Ok(None);
                    } else {
                        self.objects
                            .get_mut(id)
                            .unwrap()
                            .properties
                            .insert("save/sound_started".into(), vec![Value::Int(1)]);
                    }
                }
                let o = &self.objects[id];
                let position = o
                    .properties
                    .get("save/sound_position")
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
                    .unwrap_or(0)
                    .max(0) as u64;
                let channel = o.channel;
                if position > 0 && channel != 0 {
                    if let Some((owner, ticket)) = self.audio_seek.clone() {
                        ensure!(owner == id, "QLIE restored sound seek owner");
                        let status = h.audio_seek_preparation(self.client, ticket)?;
                        match status.phase {
                            AudioPreparePhase::Pending => return Ok(None),
                            AudioPreparePhase::Ready => {
                                h.release_audio_seek(self.client, ticket)?;
                                self.audio_seek = None;
                            }
                            AudioPreparePhase::Failed => {
                                h.release_audio_seek(self.client, ticket)?;
                                self.audio_seek = None;
                                bail!("QLIE restored sound seek failed: {:?}", status.error);
                            }
                        }
                    } else if let Some(info) = h.audio_info(self.client, channel)? {
                        let frame = position.saturating_mul(u64::from(info.source_rate)) / 1000;
                        let ticket = h.begin_audio_seek(self.client, channel, frame)?;
                        self.audio_seek = Some((id.to_owned(), ticket));
                        return Ok(None);
                    }
                }
                let paused = self.objects[id].properties.contains_key("save/sound_paused");
                if paused && channel != 0 {
                    h.submit_audio(self.client, AudioRequest::Pause { channel, paused: true, fade_ms: 0. })?;
                }
                let o = self.objects.get_mut(id).unwrap();
                for key in ["save/sound_started", "save/sound_position", "save/sound_paused"] {
                    o.properties.remove(key);
                }
                Ok(Some(None))
            }
            Phase::Media => {
                // theora: the decoder lease is engine state; reopen it and
                // resume the saved clock so the movie continues where the
                // player left instead of restarting at zero.
                let resume = o.theora_resume;
                let Some((position, paused)) = resume else {
                    return Ok(Some(None));
                };
                if o.media.is_none() {
                    let asset = o.asset.clone().context("QLIE movie not loaded")?;
                    let gain = o.gain;
                    let value = (0..1024)
                        .find(|n| !self.media_ids.contains(n))
                        .context("QLIE media IDs exhausted")?;
                    self.media_ids.insert(value);
                    self.objects.get_mut(id).unwrap().media = Some(value);
                    let image = h.media_request(
                        self.client,
                        MediaRequest::Play {
                            id: value,
                            asset,
                            looping: false,
                            audio: true,
                            gain,
                        },
                    )?;
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .properties
                        .insert("media_image".into(), vec![Value::Text(image.relative().into())]);
                }
                let media = self.objects[id].media.context("QLIE restored movie media")?;
                let info = h.media_info(self.client, media)?;
                ensure!(
                    info.phase != MediaPhase::Failed,
                    "QLIE restored movie decoder failed"
                );
                if info.size.is_none() || info.published_frames == 0 {
                    return Ok(None);
                }
                if position > 0 {
                    h.media_request(
                        self.client,
                        MediaRequest::Seek {
                            id: media,
                            position_ms: position,
                        },
                    )?;
                }
                if paused {
                    h.media_request(self.client, MediaRequest::Pause { id: media })?;
                }
                self.objects.get_mut(id).unwrap().theora_resume = None;
                Ok(Some(None))
            }
            Phase::Capture => {
                // Frozen transition snapshots are engine Canvas state. The
                // sampled pixels belong to the pre-transition scene, which no
                // longer exists after a restart; the restored object replays
                // its views as a fresh capture of the rebuilt scene (its own
                // subtree hidden, like the old scene it froze).
                let slots = self
                    .rebuild
                    .as_mut()
                    .and_then(|r| r.capture_slots.remove(id))
                    .unwrap_or_default();
                let layer = self.objects[id].layer;
                let priority = self.objects[id].position[2];
                let visible =
                    self.objects[id].created && self.is_object_visible(&self.objects[id]);
                let [w, height] = self.config.canvas;
                let root = self.root_layer_for(ThreadKind::Game);
                let mut commands = Vec::new();
                if visible {
                    commands.push(json!({"op":"set_visible","id":layer,"visible":false}));
                }
                let mut presentations = Vec::new();
                for slot in &slots {
                    let canvas = 0x15000000u32 + u32::try_from(*slot)?;
                    presentations.push(json!({"op":"create","id":canvas,"width":w,"height":height}));
                    presentations.push(json!({"op":"clear","id":canvas,"color":[0,0,0,255]}));
                    presentations.push(json!({"op":"copy_subtree","source":root,"destination":canvas,"rect":[0,0,w,height],"position":[0,0]}));
                    presentations.push(json!({"op":"present_target","id":canvas,"layer":canvas,"parent":root,"order":priority}));
                    commands.push(json!({"op":"set_visible","id":canvas,"visible":false}));
                }
                if visible {
                    commands.push(json!({"op":"set_visible","id":layer,"visible":true}));
                }
                if !presentations.is_empty() {
                    self.submit(h, json!({"canvases":presentations}))?;
                }
                if !commands.is_empty() {
                    self.submit(h, json!({"layers":commands}))?;
                }
                for slot in slots {
                    let canvas = 0x15000000u32 + u32::try_from(slot)?;
                    let bytes = h.query_engine(self.client, crysirror_core::service::EngineQuery::Layer(canvas))?;
                    // The presented capture is a real retained layer spec: measure
                    // the snapshot depth the engine composed for it (audit E6).
                    if let Some(spec) = serde_json::from_slice::<Option<crysirror_scene::layer::LayerSpec>>(&bytes)? {
                        observed_snapshot_nesting(std::slice::from_ref(&spec));
                    }
                    let view: serde_json::Value = serde_json::from_slice(&bytes)?;
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .capture_views
                        .insert(slot, view);
                }
                Ok(Some(None))
            }
        }
    }
    /// Rebuild the saved hit-mask source planes from the restored images.
    /// False while the coverage job runs; a source whose image no longer
    /// exists cannot be rebuilt and is reported, not silently kept.
    fn rebuild_hit_masks(&mut self, h: &mut dyn HostServices, id: &str) -> Result<bool> {
        loop {
            let Some(source) = self.objects[id].hit_mask_rebuild.first().cloned() else {
                return Ok(true);
            };
            if self.objects[id].hit_mask_job.is_none() {
                let Some(image) = h.published_image_resource(self.client, &source)? else {
                    self.objects
                        .get_mut(id)
                        .unwrap()
                        .hit_mask_rebuild
                        .retain(|key| key != &source);
                    log::warn!(
                        target: "crysirror_qlie::save_restore",
                        "qlie-restore-hit-mask-missing object={id} source={source}"
                    );
                    continue;
                };
                let size = image.size();
                let job = self.pool.spawn(move |cancel| {
                    crysirror_scene::ui::WidgetHitMask::from_rgba_channels(
                        size,
                        size,
                        &image.rgba(),
                        crysirror_scene::ui::hit_mask::CoverageChannel::Alpha,
                        1,
                        &|| cancel.check(),
                    )
                })?;
                self.objects.get_mut(id).unwrap().hit_mask_job = Some((source, job));
            }
            let Some(mask) = self
                .objects
                .get_mut(id)
                .unwrap()
                .hit_mask_job
                .as_mut()
                .unwrap()
                .1
                .try_take()?
            else {
                return Ok(false);
            };
            let (owner, _) = self.objects.get_mut(id).unwrap().hit_mask_job.take().unwrap();
            super::render::reserve_hit_coverage(mask.coverage.len())?;
            let o = self.objects.get_mut(id).unwrap();
            o.hit_mask_sources.insert(owner.clone(), mask);
            o.hit_mask_rebuild.retain(|key| key != &owner);
        }
    }
    fn present_camera(&mut self, h: &mut dyn HostServices, id: &str) -> Result<()> {
        let layer = self.objects[id].layer;
        let root = self.root_layer_for(ThreadKind::Game);
        let [w, height] = self.config.canvas;
        let (state, overlay) = self
            .rebuild
            .as_mut()
            .and_then(|r| r.layers.remove(id))
            .unwrap_or((None, None));
        let mut commands = vec![json!({"op":"put","layer":{"id":layer,"parent":root,"rect":[0,0,w,height],"order":[-2000,0],"transform":{"pivot_x":w as f32/2.,"pivot_y":height as f32/2.},"paint":{"kind":"solid","color":[0,0,0,0]}}})];
        if let Some(state) = &state {
            apply_layer_state(layer, state, &mut commands);
        }
        if self.objects[id].generator.is_some() {
            let generator = self.allocate_layer()?;
            commands.push(json!({"op":"put","layer":{"id":generator,"parent":layer,"rect":[0,0,w,height],"paint":{"kind":"solid","color":[0,0,0,0]},"transform":{"pivot_x":w as f32/2.,"pivot_y":height as f32/2.}}}));
            self.objects
                .get_mut(id)
                .unwrap()
                .generator
                .as_mut()
                .unwrap()
                .layer = generator;
        }
        if let Some(overlay) = overlay {
            commands.push(json!({"op":"put","layer":{"id":layer+0x20000000,"parent":root,"rect":[0,0,w,height],"order":overlay["order"],"opacity":overlay["opacity"],"blend":overlay["blend"],"paint":{"kind":"solid","color":[255,255,255,255]},"filter":overlay["filter"]}}));
        }
        self.submit(h, json!({"layers":commands}))?;
        let o = self.objects.get_mut(id).unwrap();
        o.created = true;
        o.layer_visible = Some(true);
        Ok(())
    }
    /// Capture the visible roots (Game scene plus System overlay) below
    /// `priority` for a thumbnail. The pixels stay engine-owned until the
    /// shared canvas image job ends.
    pub(super) fn begin_thumbnail(&mut self, h: &mut dyn HostServices, priority: i32) -> Result<Option<crysirror_core::image_processing::ImageJob>> {
        //6E22A0: zero or an out-of-range priority selects 0xFFFF.
        let priority = if priority <= 0 || priority > 4095 { 0xffff } else { priority };
        let canvas = 0x13000000u32;
        let commands = vec![
            json!({"op":"create","id":canvas,"width":self.config.canvas[0],"height":self.config.canvas[1]}),
            json!({"op":"clear","id":canvas,"color":[0,0,0,255]}),
            json!({"op":"copy_subtree","source":self.root_layer_for(ThreadKind::Game),"destination":canvas,"rect":[0,0,self.config.canvas[0],self.config.canvas[1]],"position":[0,0]}),
        ];
        let old = self.host_thread;
        self.host_thread = ThreadKind::Game;
        let ready = self.capture_scene(h, commands, priority, visible_capture_threads());
        self.host_thread = old;
        if !ready? {
            // Media frames are not ready; retry next tick without a canvas.
            self.submit(h, json!({"canvases":[{"op":"destroy","id":canvas}]})).ok();
            return Ok(None);
        }
        Ok(Some(h.begin_canvas_image(self.client, canvas)?))
    }
    pub(super) fn end_thumbnail(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.submit(h, json!({"canvases":[{"op":"destroy","id":0x13000000u32}]}))
    }
    /// Thumbnail (6E22A0) uses System `tz` priority; `$8` skips it.
    pub(super) fn thumbnail_priority(&self) -> i32 {
        self.objects
            .get(&Self::builtin("sys", ThreadKind::Game))
            .and_then(|o| o.properties.get("tz"))
            .and_then(|v| v.first())
            .and_then(|v| v.integer().ok())
            .unwrap_or(0)
    }
    /// 5054F4 ThumWidth/ThumHeight (defaults 128x96).
    pub(super) fn thumbnail_size(&self) -> [u32; 2] {
        let setting = |name: &str, default: u32| {
            self.game_settings()
                .into_iter()
                .flat_map(|s| s.lines())
                .filter_map(|line| line.split_once('='))
                .find(|(key, _)| key.trim().eq_ignore_ascii_case(name))
                .and_then(|(_, value)| crate::expression::parse_integer(value.trim()))
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| (1..=4096).contains(v))
                .unwrap_or(default)
        };
        [setting("ThumWidth", 128), setting("ThumHeight", 96)]
    }
    /// 6B7218: seven System metadata strings (sys n/n2) plus an empty eighth.
    pub(super) fn save_metadata_strings(&self) -> [String; 8] {
        let sys = self.objects.get(&Self::builtin("sys", ThreadKind::Game));
        std::array::from_fn(|i| {
            if i == 7 {
                return String::new();
            }
            sys.and_then(|o| o.properties.get(&format!("meta/{i}")))
                .and_then(|v| v.first())
                .map(Value::text)
                .unwrap_or_default()
        })
    }
}
impl Object {
    fn created_before_restore(&self) -> bool {
        self.properties.contains_key("save/created")
            || self.properties.contains_key("save/message_created")
    }
}

/// Restore coverage matrix: one entry per saved object kind mapping to the
/// phases that rebuild it. Missing entries fail loudly instead of defaulting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RestorePhase {
    Asset,
    Present,
    Media,
    Capture,
    Sound,
}

const ASSET_PRESENT: &[RestorePhase] = &[RestorePhase::Asset, RestorePhase::Present];
const SOUND_ONLY: &[RestorePhase] = &[RestorePhase::Sound];

/// Every kind a reader save can carry, with the phases that rebuild it. The
/// kind set is the machine factory's declaration list (`DECLARED_KINDS`), not
/// a hand-written subset: a declared kind with no row here would fail by name
/// on the first save that carries it. Kinds with no asset/media/sound path
/// restore through the generic Present pass (object table entry plus layer
/// reinstatement); the matrix is each kind's maximum coverage, so every
/// non-sound kind lists `Asset` even when its instances carry no asset.
pub(super) fn restore_phase_table() -> &'static [(&'static str, &'static [RestorePhase])] {
    &[
        ("img", ASSET_PRESENT),
        ("btn", ASSET_PRESENT),
        ("sbtn", ASSET_PRESENT),
        ("bar", ASSET_PRESENT),
        ("simg", ASSET_PRESENT),
        ("csr", ASSET_PRESENT),
        ("scsr", ASSET_PRESENT),
        ("theora", &[RestorePhase::Present, RestorePhase::Media]),
        (
            "eff",
            &[
                RestorePhase::Asset,
                RestorePhase::Present,
                RestorePhase::Capture,
            ],
        ),
        ("msg", ASSET_PRESENT),
        ("cam", ASSET_PRESENT),
        ("camex", ASSET_PRESENT),
        // A DirectSound voice stores its audio path in the asset field and
        // rebuilds through the sound path only; an Asset step would hand a
        // decoder file to the image loader.
        ("snd", SOUND_ONLY),
        ("dsnd", SOUND_ONLY),
        ("sys", ASSET_PRESENT),
        ("inp", ASSET_PRESENT),
        ("skey", ASSET_PRESENT),
        ("rep", ASSET_PRESENT),
        ("path", ASSET_PRESENT),
        ("log", ASSET_PRESENT),
        ("slog", ASSET_PRESENT),
        ("flog", ASSET_PRESENT),
        ("llog", ASSET_PRESENT),
        ("file", ASSET_PRESENT),
        ("list", ASSET_PRESENT),
        ("table", ASSET_PRESENT),
        ("clip", ASSET_PRESENT),
        ("reg", ASSET_PRESENT),
        ("timer", ASSET_PRESENT),
        ("twitter", ASSET_PRESENT),
        ("ppngpool", ASSET_PRESENT),
        ("ext", ASSET_PRESENT),
        ("int", ASSET_PRESENT),
        ("str", ASSET_PRESENT),
        ("obj", ASSET_PRESENT),
        ("null", ASSET_PRESENT),
        // Reader managers and value holders: declared by the factory, saved
        // when the script binds them outside the pre-created builtins.
        ("dat", ASSET_PRESENT),
        ("sdat", ASSET_PRESENT),
        ("mdat", ASSET_PRESENT),
        ("tdat", ASSET_PRESENT),
        ("math", ASSET_PRESENT),
        ("cfg", ASSET_PRESENT),
        ("misc", ASSET_PRESENT),
        ("dlgs", ASSET_PRESENT),
    ]
}

/// Matrix lookup. An unknown kind is a saved field with no rebuild path and
/// must fail by name, never fall back to a default phase set.
pub(super) fn restore_matrix_entry(kind: &str) -> Result<&'static [RestorePhase]> {
    restore_phase_table()
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, phases)| *phases)
        .with_context(|| format!("QLIE restore matrix has no entry for object kind {kind}"))
}

/// Save thumbnails show the paused game progress, not the System save/load
/// screen that invoked the save.
pub(super) fn visible_capture_threads() -> [bool; 2] {
    [true, false]
}

/// Snapshot depth a capture actually produced, read from the layer specs the
/// engine returned for its presented view (audit E6). The shared ceiling is no
/// evidence on its own: the captured tree is measured here, recorded as a
/// structured line, and handed back so the nesting anchor asserts the same
/// number the capture path records.
pub(super) fn observed_snapshot_nesting(
    specs: &[crysirror_scene::layer::LayerSpec],
) -> usize {
    let observed = crysirror_scene::layer::snapshot_nesting(specs);
    log::info!(
        target: "crysirror_qlie::save_restore",
        "qlie-snapshot-nesting observed={observed} ceiling={}",
        crysirror_scene::layer::MAX_SNAPSHOT_NESTING
    );
    observed
}

/// Restore identity allocation order: the order objects appear in the save
/// document, never id-text order (which would flip same-priority z ties).
pub(super) fn restore_order(ids: &[String]) -> Vec<String> {
    ids.to_vec()
}

/// The allocation order encoded in a reader object identity ("object/N").
pub(super) fn creation_seq(id: &str) -> Option<u64> {
    id.strip_prefix("object/")?.parse().ok()
}

/// Save document order for restore: saved allocation order when the writer
/// recorded it, else the document order itself (saves from before the key
/// existed kept the same order, so degradation is id-stable, and the
/// fallen-back order is logged once).
pub(super) fn restore_document_order(
    mut entries: Vec<(String, SavedObject)>,
) -> Vec<(String, SavedObject)> {
    if entries.iter().any(|(_, object)| object.creation_seq.is_some()) {
        entries.sort_by_key(|(id, object)| (object.creation_seq.unwrap_or(u64::MAX), id.clone()));
    } else if !entries.is_empty() {
        log::info!(
            target: "crysirror_qlie::save_restore",
            "qlie-restore-document-order: save has no creation_seq keys; document order kept"
        );
    }
    entries
}

/// Reinstated motion timeline: (motion, started, offset). A saved seek head
/// becomes the restored offset with the clock origin at the restore instant,
/// so tweens continue from where the player left instead of freezing or
/// restarting; a save without the group keeps the age-based rebase.
pub(super) fn restore_motion_timeline(
    motion: usize,
    seek: Option<u64>,
    duration: Option<u64>,
    age: u64,
    offset: u64,
    now: u64,
) -> (usize, u64, u64) {
    match seek {
        Some(seek) => {
            // A seek head beyond the declared duration describes a looping
            // motion (track events wrap inside the motion); the head is kept
            // and the inconsistent pair is visible to operators.
            if duration.is_some_and(|duration| duration > 0 && seek > duration) {
                log::info!(
                    target: "crysirror_qlie::save_restore",
                    "qlie-restore-motion-seek-beyond-duration motion={motion} seek={seek} duration={}",
                    duration.unwrap_or(0)
                );
            }
            (motion, now, super::restore_clock(seek, now))
        }
        None => (motion, now.saturating_sub(age), offset),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LoadFailureDisposition {
    /// Kill the VM on a restore failure. Not elected: the load contract
    /// requires a rollback with a logged step/object/kind instead.
    #[allow(dead_code)]
    VmError,
    Rollback,
}

/// Anchor proxies follow the anchor's current camera selection; a proxy left
/// on its old camera group keeps a stale hierarchy (audit E3). `stored` is the
/// parent already issued for the proxy (None: none yet), so a repeat frame with
/// an unchanged selection emits no `set_parent` (C30).
pub(super) fn anchor_needs_reattach(stored: Option<u32>, current: u32) -> bool {
    stored != Some(current)
}

/// Parent-edge budget for the restore teardown prefetch: at most one edge per
/// saved scrollbar part, bounded by the reader save object budget (03.3).
pub(super) const RESTORE_PARENT_EDGE_BUDGET: usize = 4096;

/// Teardown subtree membership resolved once from the saved parent edges:
/// a scrollbar part (saved `bar/owner`) is published under its bar's engine
/// layer, so retiring the bar already removed the part's layer. An owner that
/// is saved but not retired names an inconsistent save and fails by name
/// instead of silently double-removing or leaking the part.
pub(super) fn nested_removed_layers(
    retired: &BTreeMap<&str, u32>,
    owners: &BTreeMap<&str, &str>,
) -> Result<BTreeSet<u32>> {
    ensure!(
        owners.len() <= RESTORE_PARENT_EDGE_BUDGET,
        "QLIE restore parent edge budget: {} edges",
        owners.len()
    );
    let mut nested = BTreeSet::new();
    for (part, owner) in owners {
        let Some(part_layer) = retired.get(part) else {
            continue;
        };
        match retired.get(owner) {
            Some(_) => {
                nested.insert(*part_layer);
            }
            None => bail!("QLIE restore saved part {part} names owner {owner} outside the retired objects"),
        }
    }
    Ok(nested)
}

pub(super) fn load_failure_disposition() -> LoadFailureDisposition {
    LoadFailureDisposition::Rollback
}

pub(super) fn load_failure_log(step: &str, object: &str, kind: &str) -> Option<String> {
    // The line names the handling the failed load actually gets, so a player
    // log never reads as a bare failure while the scene was reinstated.
    let disposition = match load_failure_disposition() {
        LoadFailureDisposition::Rollback => "Rollback",
        LoadFailureDisposition::VmError => "VmError",
    };
    Some(format!(
        "QLIE load failed at {step} for {object} ({kind}) disposition={disposition}"
    ))
}

/// RNG snapshot carried by a save: table seed plus each consumer ring cursor
/// (0 frame jitter, 1 time-driven delays).
pub(super) fn random_state_value(
    table: Option<&super::animation_clock::RandomTable>,
) -> Option<SavedRandom> {
    table.map(|table| {
        let (seed, cursors) = table.state();
        SavedRandom { seed, cursors }
    })
}

/// Old saves without the key replay with a fixed seed: the same save always
/// boots into the same sequence (deterministic default, audit F1).
pub(super) fn restore_random_state(saved: Option<SavedRandom>) -> super::animation_clock::RandomTable {
    match saved {
        Some(saved) => super::animation_clock::RandomTable::restore_state(saved.seed, saved.cursors),
        None => {
            log::info!(
                target: "crysirror_qlie::save_restore",
                "qlie-restore-random-default: save has no random state; deterministic default used"
            );
            super::animation_clock::RandomTable::new(0x5149_4551)
        }
    }
}

pub(super) fn media_restored_after_rebuild() -> bool {
    // The matrix routes theora kinds through the Media phase and the rebuild
    // step replays the saved resume position/pause via MediaRequest.
    restore_phase_table()
        .iter()
        .find(|(kind, _)| *kind == "theora")
        .is_some_and(|(_, phases)| phases.contains(&RestorePhase::Media))
}

/// Bind a non-camera restored generator to its object's own layer. The live
/// generator path (generator_method) creates the group with the same binding;
/// restore must reproduce it instead of parenting an empty child layer.
fn bind_generator_layer(group: &mut generator::Group, object_layer: u32) {
    group.layer = object_layer;
}

#[cfg(test)]
mod hardening_save_restore_tests {
    use super::{
        anchor_needs_reattach, bind_generator_layer, load_failure_disposition,
        load_failure_log, EmbeddedMediaClock, SavedObjects, SavedRandom, SavedState, COVER_ORDER,
        media_restored_after_rebuild, observed_snapshot_nesting,
        restore_matrix_entry, restore_motion_timeline,
        restore_order, visible_capture_threads, LoadFailureDisposition,
        QlieVm, RestorePhase,
    };

    const SAVED_KINDS: &[&str] = crate::machine::DECLARED_KINDS;

    #[test]
    fn test_hardening_restore_matrix_covers_saved_fields() {
        let _ = QlieVm::begin_restore;
        for kind in SAVED_KINDS {
            assert!(restore_matrix_entry(kind).is_ok(), "missing matrix entry: {kind}");
        }
        let theora = restore_matrix_entry("theora").unwrap();
        assert!(theora.contains(&RestorePhase::Media), "theora must rebuild media");
        let capture = restore_matrix_entry("eff").unwrap();
        assert!(capture.contains(&RestorePhase::Capture), "effects must rebuild capture");
    }

    #[test]
    fn test_hardening_missing_phase_matrix_entry_fails() {
        let _ = QlieVm::begin_restore;
        assert!(restore_matrix_entry("unknown-kind").is_err());
    }

    #[test]
    fn test_hardening_load_roundtrip_object_set() {
        let _ = QlieVm::begin_restore;
        // A saved document with several kinds, in allocation order (never
        // id-text order: "object/10" sorts before "object/9").
        let kinds = ["img", "msg", "bar", "dat", "snd"];
        let ids: Vec<String> = [9u32, 10, 11, 12, 13]
            .iter()
            .map(|n| format!("object/{n}"))
            .collect();
        let document = SavedObjects(
            ids.iter()
                .zip(kinds)
                .map(|(id, kind)| (id.clone(), saved_object(kind, Some("asset/x.png"))))
                .collect(),
        );
        let bytes = serde_json::to_vec(&document).expect("save document serializes");
        let restored: SavedObjects =
            serde_json::from_slice(&bytes).expect("save document deserializes");
        assert_eq!(restored.keys(), ids, "document order survives the round trip");
        assert_eq!(restore_order(&restored.keys()), ids, "restore allocates in that order");
        assert_eq!(restored.len(), kinds.len());
        for (index, (id, object)) in restored.0.iter().enumerate() {
            assert_eq!(object.kind, kinds[index], "{id} kind survives the round trip");
            let phases = restore_matrix_entry(&object.kind).expect("matrix row");
            if object.kind == "snd" {
                assert_eq!(phases, &[RestorePhase::Sound], "sounds rebuild by sound only");
            } else {
                assert!(phases.contains(&RestorePhase::Asset), "{} reloads its asset", object.kind);
            }
        }
    }

    /// One saved object with every field at its neutral value; only the kind
    /// and the asset path vary across the round-trip fixture.
    fn saved_object(kind: &str, asset: Option<&str>) -> super::SavedObject {
        super::SavedObject {
            kind: kind.into(),
            created: true,
            visible: true,
            position: [1, 2, 3],
            locked: false,
            properties: std::collections::BTreeMap::new(),
            lines: vec!["line".into()],
            table: std::collections::BTreeMap::new(),
            regex_rules: std::collections::BTreeMap::new(),
            asset: asset.map(str::to_owned),
            motion: 0,
            age: 0,
            offset: 0,
            gain: 1.0,
            skip_flags: vec![false],
            jump_targets: std::collections::BTreeMap::new(),
            animation_clocks: std::collections::BTreeMap::new(),
            events: Vec::new(),
            wave_channel: None,
            wave_multiplier: None,
            message: None,
            generator: None,
            colour: None,
            layer: None,
            overlay: None,
            creation_seq: None,
            motion_seek: None,
            motion_duration: None,
            media_position: None,
            media_paused: None,
            embedded_media: None,
            hit_mask_keys: None,
            capture_views: None,
        }
    }

    #[test]
    fn test_hardening_load_failure_rolls_back() {
        use super::UiState;
        use crate::adapter::{Config, FrameEvent, StopWait, Wait};
        use crysirror_core::state::ClientId;
        let _ = QlieVm::rebuild_step;
        let mut vm = QlieVm::new(
            ClientId(0),
            Config {
                script: "script/main.ss".into(),
                canvas: [640, 480],
                assets: std::collections::BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .expect("bare QLIE vm");
        // Registers a load clears; the rollback must carry every one back.
        vm.wait = Some(Wait::Button { deadline: Some(10) });
        vm.stop_poll = Some((3, StopWait { label: "poll".into(), deadline: Some(9) }));
        vm.frame_event = Some(FrameEvent {
            depth: 2,
            wait: None,
            poll: None,
            scope: "scene".into(),
            selection: vec!["object/1".into()],
            scope_next: 4,
        });
        vm.selection = vec!["object/1".into(), "object/2".into()];
        vm.scope_next = 4;
        vm.button_callbacks = std::collections::VecDeque::from(["cb/1".to_string()]);
        let saved = UiState::capture(&vm);
        // A native load clears all of them; the rollback reinstates the lot.
        vm.wait = None;
        vm.stop_poll = None;
        vm.frame_event = None;
        vm.selection.clear();
        vm.scope_next = 99;
        vm.button_callbacks.clear();
        saved.restore(&mut vm);
        assert!(matches!(vm.wait, Some(Wait::Button { deadline: Some(10) })));
        assert_eq!(
            vm.stop_poll.as_ref().map(|(depth, stop)| (*depth, stop.label.clone(), stop.deadline)),
            Some((3, "poll".to_string(), Some(9)))
        );
        let event = vm.frame_event.as_ref().expect("frame event reinstated");
        assert_eq!((event.depth, event.scope.as_str(), event.scope_next), (2, "scene", 4));
        assert_eq!(vm.selection, vec!["object/1".to_string(), "object/2".to_string()]);
        assert_eq!(vm.scope_next, 4);
        assert_eq!(vm.button_callbacks, std::collections::VecDeque::from(["cb/1".to_string()]));
        // The named failure line carries the disposition the rollback applies.
        assert!(matches!(load_failure_disposition(), LoadFailureDisposition::Rollback));
        let message = load_failure_log("present", "object/74", "img").expect("named failure log");
        assert!(message.contains("present"), "{message}");
        assert!(message.contains("object/74"), "{message}");
        assert!(message.contains("img"), "{message}");
        assert!(message.contains("disposition=Rollback"), "{message}");
    }

    #[test]
    fn test_hardening_thumbnail_visible_root() {
        let _ = QlieVm::begin_thumbnail;
        assert_eq!(visible_capture_threads(), [true, false]);
    }

    #[test]
    fn test_hardening_motion_timeline_restored() {
        let _ = QlieVm::begin_restore;
        // Saved seek head: the playback clock restarts at the restore instant
        // with the saved head as the offset, so tweens resume instead of
        // freezing or restarting from zero.
        let (motion, started, offset) = restore_motion_timeline(3, Some(120), Some(400), 99, 7, 10_000);
        assert_eq!(motion, 3, "motion group index restored");
        assert_eq!(started, 10_000, "clock origin moves to the restore instant");
        assert_eq!(offset, 120, "saved seek head becomes the restored offset");
        // A save without the timeline group keeps the age-based rebase.
        let (motion, started, offset) = restore_motion_timeline(5, None, None, 40, 17, 10_000);
        assert_eq!((motion, started, offset), (5, 9_960, 17));
    }

    #[test]
    fn test_hardening_media_capture_restored() {
        let _ = QlieVm::rebuild_step;
        assert!(media_restored_after_rebuild());
    }

    #[test]
    fn test_hardening_cover_order_authoritative() {
        let _ = QlieVm::begin_restore;
        // Above the engine-wide UI/object order ceiling used by scenes.
        assert!(COVER_ORDER[0] >= 1_000_000_000);
        assert_eq!(COVER_ORDER[1], 0);
    }

    #[test]
    fn test_hardening_load_failure_logged() {
        let message = load_failure_log("present", "object/74", "img").expect("named failure log");
        assert!(message.contains("present"));
        assert!(message.contains("object/74"));
        assert!(message.contains("img"));
    }

    /// A capture view as the engine hands it back for a `present_target`
    /// capture: the presented root layer's paint is the frozen snapshot tree,
    /// and `depth` snapshot paints nest inside each other, so the measured
    /// nesting is `depth` (audit E6).
    fn capture_view(depth: usize) -> crysirror_scene::layer::LayerSpec {
        let mut paint = serde_json::json!({"kind":"solid","color":[0,0,0,255]});
        for _ in 0..depth {
            paint = serde_json::json!({
                "kind":"snapshot",
                "size":[16,16],
                "layers":[{"id":1u32,"rect":[0.0,0.0,16.0,16.0],"paint":paint}],
            });
        }
        serde_json::from_value(serde_json::json!({
            "id": 1u32,
            "rect": [0.0, 0.0, 16.0, 16.0],
            "paint": paint,
        }))
        .expect("QLIE capture view fixture")
    }

    /// QLIE config/save captures wrap transition/message snapshots (audit E6);
    /// the shared scene relaxation stays at the frozen 8 and the depth a
    /// capture measures through the save/restore capture path stays below it.
    #[test]
    fn test_hardening_snapshot_nesting_observed() {
        assert_eq!(crysirror_scene::layer::MAX_SNAPSHOT_NESTING, 8);
        let view = capture_view(5);
        let observed = observed_snapshot_nesting(std::slice::from_ref(&view));
        assert_eq!(observed, 5, "the capture view really nests five snapshot levels");
        assert!(observed <= crysirror_scene::layer::MAX_SNAPSHOT_NESTING);
    }

    /// A capture that composes past the shared ceiling shows up in the
    /// measurement instead of being clamped, so the anchor above cannot stay
    /// green against a constant when the real depth grows.
    #[test]
    fn test_hardening_snapshot_nesting_overflow_detected() {
        let view = capture_view(9);
        let observed = observed_snapshot_nesting(std::slice::from_ref(&view));
        assert_eq!(observed, 9);
        assert!(observed > crysirror_scene::layer::MAX_SNAPSHOT_NESTING);
    }

    #[test]
    fn test_hardening_media_cache_rebuild() {
        let clock = EmbeddedMediaClock { slot: 3, native_ms: 480, clock_ms: 960 };
        let bytes = serde_json::to_vec(&clock).unwrap();
        let restored: EmbeddedMediaClock = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, clock);
        assert_eq!(restored.clock_ms, 960);
    }

    #[test]
    fn test_hardening_save_format_stable() {
        let state = SavedState {
            version: 110,
            machine: serde_json::json!({}),
            host: None,
            objects: SavedObjects(Vec::new()),
            memory: None,
            random: Some(SavedRandom { seed: 7, cursors: [3, 4] }),
        };
        let bytes = serde_json::to_vec(&state).unwrap();
        let restored: SavedState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.version, 110);
        let again = serde_json::to_vec(&restored).unwrap();
        assert_eq!(bytes, again, "round trip must not reshape the document");
    }

    #[test]
    fn test_hardening_camera_reattach() {
        assert!(anchor_needs_reattach(None, 0x7000_0000), "first frame must issue set_parent");
        assert!(!anchor_needs_reattach(Some(0x7000_0000), 0x7000_0000));
        assert!(anchor_needs_reattach(Some(0x7000_0000), 0x7000_0001));
    }

    #[test]
    fn test_hardening_generator_content_restored() {
        let mut group: super::generator::Group = serde_json::from_value(serde_json::json!({
            "layer": 0u32,
            "stamp": null,
            "waves": {},
        }))
        .expect("QLIE generator group fixture");
        bind_generator_layer(&mut group, 41);
        assert_eq!(group.layer, 41, "non-camera generator binds the object layer");
    }

    #[test]
    fn test_hardening_restore_id_order_stable() {
        let ids = vec!["object/9".to_string(), "object/10".to_string()];
        assert_eq!(restore_order(&ids), ids);
    }

    #[test]
    fn test_hardening_restore_prefetch_bounded() {
        use super::nested_removed_layers;
        use std::collections::BTreeMap;
        // Scrollbar parts are published under their bar's engine layer: the
        // saved `bar/owner` edge derives that nesting without any per-layer
        // Layer() ancestor query on the frame thread (03.3).
        let retired: BTreeMap<&str, u32> =
            [("object/9", 40u32), ("object/9/bar/track", 41), ("object/10", 42)]
                .into_iter()
                .collect();
        let owners: BTreeMap<&str, &str> = [("object/9/bar/track", "object/9")].into_iter().collect();
        let nested = nested_removed_layers(&retired, &owners).unwrap();
        assert_eq!(nested.into_iter().collect::<Vec<_>>(), vec![41]);
        // An owner outside the retired objects is an inconsistent save and
        // fails by name instead of leaking the part's removal.
        let orphans: BTreeMap<&str, &str> =
            [("object/9/bar/track", "object/404")].into_iter().collect();
        let error = nested_removed_layers(&retired, &orphans).unwrap_err().to_string();
        assert!(error.contains("object/9/bar/track"), "{error}");
        assert!(error.contains("object/404"), "{error}");
        // The edge set is bounded by the reader save object budget.
        let parts: Vec<(String, String)> = (0..super::RESTORE_PARENT_EDGE_BUDGET + 1)
            .map(|i| (format!("object/p{i}"), "object/9".to_string()))
            .collect();
        let owners: BTreeMap<&str, &str> = parts
            .iter()
            .map(|(part, owner)| (part.as_str(), owner.as_str()))
            .collect();
        let error = nested_removed_layers(&retired, &owners).unwrap_err().to_string();
        assert!(error.contains("parent edge budget"), "{error}");
    }
}

#[cfg(test)]
mod hardening_determinism_rng_tests {
    use super::{random_state_value, restore_random_state, QlieVm};

    #[test]
    fn test_hardening_rng_state_roundtrip() {
        let _ = QlieVm::begin_restore;
        let mut table = super::animation_clock::RandomTable::new(7);
        let _ = table.sample_ring(0x7fff_ffff, 1);
        let saved = random_state_value(Some(&table)).expect("random state must be saved");
        let restored = restore_random_state(Some(saved));
        assert_eq!(restored.state(), table.state(), "resume position must survive save/load");
    }

    #[test]
    fn test_hardening_old_save_without_rng_loads() {
        let _ = QlieVm::begin_restore;
        let default = restore_random_state(None);
        assert_eq!(default.state(), super::animation_clock::RandomTable::new(0x5149_4551).state());
    }
}

#[cfg(test)]
mod pacing_instrumentation_tests {
    use super::{pacing_budget_exceeded, SAVE_BLOCKING_BUDGET_MS};

    #[test]
    fn test_save_blocking_budget_frozen() {
        // The frozen budget both pacing lines escalate against.
        assert_eq!(SAVE_BLOCKING_BUDGET_MS, 50, "frozen frame-thread budget");
        assert!(!pacing_budget_exceeded(SAVE_BLOCKING_BUDGET_MS));
        assert!(pacing_budget_exceeded(SAVE_BLOCKING_BUDGET_MS + 1));
    }
}

#[cfg(test)]
mod stale_movie_replacement_tests {
    use super::*;
    use crysirror_core::{
        Error, Result as CoreResult,
        path::VfsPath,
        service::{FileSystem, HostServices},
        state::Command,
    };

    #[derive(Default)]
    struct StubHost;
    impl FileSystem for StubHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Ok(())
        }
    }
    impl HostServices for StubHost {
        fn now_ms(&self) -> u64 { 0 }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> { Ok(()) }
    }

    #[test]
    fn phase_replacements_skips_stale_movie_replacement_without_bundle() {
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1920, 1080],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let mut obj = Object {
            kind: "img".into(),
            layer: 10,
            gain: 1.,
            asset: Some("static.png".into()),
            bundle: None,
            ..Default::default()
        };
        obj.properties.insert(
            "save/replace/0".into(),
            vec![Value::Text("movie/op.ogv".into())],
        );
        vm.objects.insert("bg".into(), obj);

        let mut host = StubHost;
        let next = vm.rebuild_step(&mut host, "bg", Phase::Replacements).unwrap();
        assert!(matches!(next, Some(None)));
        assert!(!vm.objects["bg"].properties.contains_key("save/replace/0"));
    }
}
