//! `CLua` bindings on the shared Lua 5.1 VM, the tag dispatch point and the
//! static usage census.
//!
//! The two name tables are the executable's contiguous ones
//! (`docs/native-api/artemis.md`): 44 `CLua` methods at `0x3E0308-0x3E05D1` and
//! 146 script tags at `0x3D7058-0x3D76B3`. Both are lower bounds of an
//! open-ended surface — luabind fills its class registry at run time and
//! `macroadd`/`macrodel` add tags — so the set this module registers is
//!
//!   registered = corpus usage surface ∪ 44 static methods ∪ 5 off-table names
//!
//! and the two sides of that set answer differently, as luabind does:
//!
//! - inside the set, `e:<name>` is a real host function. Each name's contract
//!   lives in [`crate::host_map`]: `Handled` rows dispatch to the
//!   implementation below, `Unsupported` and `Open` rows fail visibly with the
//!   method name and the recorded reason, and a registered name without a row
//!   fails rather than returning an invented value.
//! - outside the set, the index returns `nil` and counts the probe in
//!   [`Bindings::diagnostics`], which is what an unregistered luabind method
//!   answers. A framework guard such as `if e.foo then` therefore keeps
//!   working without this crate claiming the method exists.
//!
//! This is the crate's one `CLua` host: [`crate::vm::Machine`] drives the tag
//! stream and the tag queue, and both reach the game's Lua through this
//! binding layer. `tags.*` handlers are not rewritten here. They are Lua
//! functions of the game's own framework (`system/extend/*.lua`) and run on
//! the shared VM unchanged; this module only routes a tag to `tags[name]`, to
//! the native catalogue, or to a visible failure. Six names exist on both
//! sides ([`DUAL_TAGS`]); a stream tag runs the framework's `tags.<name>`
//! filter first and the native handler only when the filter returns `0`
//! (see [`crate::host_map::DUAL_PRECEDENCE`]).
//!
//! Implemented methods carry the semantic their call sites establish:
//! `include` loads the named pack entry as a Lua 5.1 chunk (the framework
//! passes `system/….lua` paths, bare stems resolve under `system/`, and the
//! native body has no extension test — `system/csv_windows.tbl` is source),
//! `now` is the host millisecond clock the machine samples once per step
//! (`system/extra/bgm.lua` adds `time * 1000`, `system/adv/vsync.lua`
//! compares a 200 ms window), `isFileExists` asks the mounted pack, `tag` /
//! `enqueueTag` queue a native tag for the machine's queue, `setTagFilter`
//! keeps the handler table the framework then fills (`system/adv/var.lua:31`),
//! `setEventHandler` stores handler names in seven VM-scope slots (the
//! registration never calls them: [`crate::vm::Machine`] fires `onEnterFrame`
//! at its step seam), and the input methods read the [`InputFrame`] of the
//! running step.

use crate::host_map;
use crate::pfs::Pack;
use crate::script;
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{buttons, ClientStorage, InputFrame};
use crysirror_lua::value::{FuncRef, TableRef};
use crysirror_lua::{Host, Lua, Value};
use crysirror_resource::Archive;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// Names present both in the native catalogue and as `tags.*` Lua functions.
///
/// Each of the six has a native handler entry in the engine's constructor table
/// and a `tags.<name>` function in the shipped framework, so the two tables are
/// independent and both live. The stream order is decided by the framework's
/// own executor: `scriptMainloop` rewrites a command whose name has a handler
/// into `calllua tags.<name>` (`system/adv/mainloop.lua:186-191`), and the
/// handler returns `1` to consume the command or `0` to let the native handler
/// run (`system/adv/system.lua:248-304`). [`crate::host_map::DUAL_PRECEDENCE`]
/// carries the per-name evidence.
pub const DUAL_TAGS: [&str; 6] = ["call", "goto", "jump", "stop", "trans", "wait"];

/// Script access shared by the bindings and the machine: the mounted pack in
/// production, a literal map in tests.
pub trait ScriptSource: Send + Sync {
    /// Bytes of one script entry by pack path (`/` separated).
    fn read_script(&self, name: &str) -> Result<Vec<u8>>;
    /// Every published entry path, used by [`Census::run`].
    fn script_names(&self) -> Vec<String>;
    /// Whether the pack publishes `name`, without decrypting the payload.
    ///
    /// `e:isFileExists` asks this: a payload that cannot be read is still a
    /// present entry, so existence is a directory question.
    fn has_script(&self, name: &str) -> bool {
        self.read_script(name).is_ok()
    }
}

impl ScriptSource for Pack {
    fn read_script(&self, name: &str) -> Result<Vec<u8>> {
        self.open(name)
    }
    fn script_names(&self) -> Vec<String> {
        self.entries().iter().map(|entry| entry.path.clone()).collect()
    }
    fn has_script(&self, name: &str) -> bool {
        self.resolve(name).is_some()
    }
}

/// One queued native tag (`e:tag` / `e:enqueueTag`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedTag {
    /// Tag name, the first element of the Lua table the framework passes.
    pub name: String,
    /// Named attributes in table order; the positional name is not repeated.
    ///
    /// Values stay raw bytes: the framework carries Pluto streams through
    /// `e:tag{"var", name=…, data=(pluto.persist(…))}` and a lossy text form
    /// would corrupt them before the `var` tag can store them.
    pub attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// Where the machine finds a handler for a tag name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Native catalogue only: a Rust handler, contract decided in `host_map`.
    Native,
    /// A `tags.<name>` function of the game's Lua framework.
    Lua,
    /// Both sides define it. A stream tag runs the Lua handler as a filter
    /// first and falls through to the native entry on a `0` return; a queued
    /// tag dispatches natively (see [`DUAL_TAGS`]).
    Dual,
    /// Neither side defines it.
    Unknown,
}

/// One script path after the `e:setMagicPath` table had its say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MagicPath {
    /// No leading `:`: the path is used as written.
    Plain(String),
    /// `:name/rest` with `name` in the table: prefix + separator + remainder.
    Resolved(String),
    /// `:name/rest` with an unbound `name`; the native resolver fails it.
    Unknown { name: String, path: String },
}

/// One engine event slot `e:setEventHandler` writes.
///
/// The native body (`0x1c2f20`) walks its one table argument and stores up to
/// seven `std::string` members of the script-engine object
/// (`[CLua+0x20]+0x3970`..`+0x3a00`) from eight literal keys; `onClickWait`
/// and `onClickWaitIn` both name `+0x3988`, so they share one slot.
/// Registration performs no I/O, checks no function and calls nothing: each
/// face looks its slot up when its own native trigger fires and keeps the
/// registration active across subsequent fires (the native `test al, al; je
/// <skip_clear>` skips clearing when `0x1bc7a0` returns `al = 0` on success).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EventSlot {
    /// `onEnterFrame`, `+0x3970`; fired by the frame tick (`0x14f68c`).
    EnterFrame,
    /// `onClickWait` / `onClickWaitIn`, `+0x3988`; fired when the click-wait
    /// state is entered (`0x15c3eb`/`0x1559b9`).
    ClickWaitIn,
    /// `onClickWaitOut`, `+0x39a0`; fired when the click-wait state is left
    /// (`0x155927`).
    ClickWaitOut,
    /// `onSave`, `+0x39b8`; fired by the save routine (`0x1cd42a`) with a
    /// `{file=…}` argument table.
    Save,
    /// `onLoad`, `+0x39d0`; fired by the load routine (`0x1ce3d9`) with a
    /// `{file=…}` argument table.
    Load,
    /// `onInputEvent`, `+0x39e8`; no trigger site exists in `.text` — only
    /// registration, serialization and teardown read the slot ❓.
    InputEvent,
    /// `onDebugSkipOut`, `+0x3a00`; fired when a debug skip stops
    /// (`0x150f96`).
    DebugSkipOut,
}

impl EventSlot {
    /// The registration keys in the native body's compare order
    /// (`onEnterFrame` at `0x1c3177` .. `onDebugSkipOut` at `0x1c36f9`).
    ///
    /// Two keys name one slot. When both are present `onClickWaitIn` is read
    /// second and wins: the adapter settles the overwrite order the native
    /// table iteration leaves undefined ❓.
    pub const KEYS: [(&'static str, EventSlot); 8] = [
        ("onEnterFrame", EventSlot::EnterFrame),
        ("onClickWait", EventSlot::ClickWaitIn),
        ("onClickWaitIn", EventSlot::ClickWaitIn),
        ("onClickWaitOut", EventSlot::ClickWaitOut),
        ("onSave", EventSlot::Save),
        ("onLoad", EventSlot::Load),
        ("onInputEvent", EventSlot::InputEvent),
        ("onDebugSkipOut", EventSlot::DebugSkipOut),
    ];

    /// The event name the native trigger logs (`[Lua] onEnterFrame %s: %s`).
    pub const fn name(self) -> &'static str {
        match self {
            EventSlot::EnterFrame => "onEnterFrame",
            EventSlot::ClickWaitIn => "onClickWaitIn",
            EventSlot::ClickWaitOut => "onClickWaitOut",
            EventSlot::Save => "onSave",
            EventSlot::Load => "onLoad",
            EventSlot::InputEvent => "onInputEvent",
            EventSlot::DebugSkipOut => "onDebugSkipOut",
        }
    }
}

/// Registered `CLua` methods on the shared Lua and the queue they feed.
pub struct Bindings {
    source: Arc<dyn ScriptSource>,
    /// Method name per host-function id; `Host::call` receives only the id.
    names: Vec<String>,
    /// Host-function id per registered method name.
    methods: BTreeMap<String, u32>,
    /// Handle of the `e` event object handed to Lua as a userdata.
    object: u32,
    /// Count of `e:<name>` probes outside the registered set, per name.
    diagnostics: BTreeMap<String, u64>,
    queue: VecDeque<QueuedTag>,
    /// The tag handler table installed by `e:setTagFilter`.
    ///
    /// The native method requires a table (`LUA_TTABLE`) and keeps it on the
    /// `CLua` object (member `+0x24`); the dispatcher asks that object for
    /// `tags.<name>` rather than reaching for a global. `system/adv/var.lua`
    /// installs an empty table before any handler is defined and the framework
    /// fills it afterwards, so the reference — not a snapshot — is the state.
    tag_filter: Option<TableRef>,
    /// Stage extent, for `e:var("game.width"/"game.height")`.
    canvas: [u32; 2],
    /// Input of the running step.
    input: InputFrame,
    /// Host clock sampled once per step, the framework's millisecond clock.
    now: u64,
    /// Frames advanced by the machine.
    frame: u64,
    multi_touch: bool,
    flick_sensitivity: u32,
    touch_hold: bool,
    global_capture: bool,
    /// The native variable table the `var` tag writes and `e:var` reads.
    ///
    /// The framework stores strings under dotted names (`game.os`,
    /// `init.save_system`, `t.time`) and `e:var(name)` answers with the stored
    /// value; an unset name answers `"0"`, which is what `fload_pluto` relies
    /// on (`system/adv/fileio.lua:262-267` reads the pluto payload only when
    /// `p ~= "0"`) and what `system/extend/image_sys.lua:31` seeds
    /// (`s.clickskip = "0"`). That default is an inference from the framework's
    /// own guards.
    variables: BTreeMap<String, Vec<u8>>,
    /// The `e:setMagicPath` name→prefix table (`std::map` at exe VA 0x8a6d80);
    /// `":name/rest"` paths resolve through it before any pack lookup.
    magic_paths: BTreeMap<String, String>,
    /// Surfaces bound by `e:bindSurface`/`e:bindSurfaceAsync`, stored as the
    /// resolved pack entry. The native surface manager caches decoded sheets;
    /// this adapter defers the decode to the first `lyc` upload (the entry is
    /// validated at bind time), so the binding is the established state.
    surfaces: BTreeSet<String>,
    /// Handlers registered by `e:setEventHandler`, keyed by slot. Only names
    /// are stored; each face looks its name up when its own trigger fires.
    event_handlers: BTreeMap<EventSlot, String>,
    /// Buttons down in the previous step; `e:isUpEdge` is the difference
    /// between that mask and the current one.
    released: u64,
    /// `e:overrideKey` state words (`[engine+0x1f58]`, one dword per key code
    /// `0..=0x13f`). A nonzero word gates the shared input of the same key:
    /// bit 2 = down, bit 3 = down edge, bit 4 = up edge (`in.isDown` RVA
    /// 0x143680 reads exactly those bits; `overrideKey` body 0x1c4860 stores
    /// `(status & 0x3e) | 1`, or 0 when `status` is absent). The words last
    /// for the step that wrote them: `advance` clears them, the recorded
    /// boundary for the input poll writer that is not visible in `.text`.
    key_overrides: BTreeMap<i64, i32>,
    /// The native script status (`[engine+0xb60]`) and its previous value
    /// (`[engine+0xb64]`), written by `e:setScriptStatus` and internally by
    /// the `stop` (3) and `exit` (14) handlers.
    script_status: i64,
    script_status_previous: i64,
    /// `e:setEventFilter` / `e:setLogFilter` function slots (`CLua+0x2c` and
    /// `+0x34`). Registration stores the function; no native consumer is
    /// modelled here.
    event_filter: Option<FuncRef>,
    log_filter: Option<FuncRef>,
    /// Snapshot of the machine frame stack `(source, item cursor)` for
    /// `e:getScriptStack`, refreshed by the machine before each Lua call.
    script_stack: Vec<(String, usize)>,
    /// `e:setScriptStack` request `(file, index)`; the machine applies it
    /// after the Lua call returns because the cells select its frame cursor.
    pending_stack_set: Option<(Option<String>, Option<i64>)>,
    /// `e:debugSkip` request `(index, label)`; the machine resolves the
    /// target against its own frames and fires `onDebugSkipOut`.
    pending_debug_skip: Option<(Option<i64>, Option<String>)>,
    /// The native random generator (`[engine+0xa64]`, body 0x17ed00).
    rng: Mt19937,
    /// Optional client storage capability for `e:isFileExists` probes against
    /// `Mount::Save` when a path is absent from the asset pack.
    save_storage: Option<Arc<dyn ClientStorage>>,
}

/// The engine's random generator: standard MT19937 (624-word state, 32-bit
/// words, the standard temper).
///
/// The body at RVA 0x17ed00 is the generator's step; the seed source is not
/// isolated, so the adapter seeds with MT19937's published default (5489).
/// That keeps `e:random` deterministic across runs of the same script, which
/// is what a replay needs; the seed source stays named in
/// `native denominator`'s method rows.
struct Mt19937 {
    state: [u32; 624],
    index: usize,
}

impl Mt19937 {
    fn seeded(seed: u32) -> Self {
        let mut state = [0u32; 624];
        state[0] = seed;
        for index in 1..624 {
            state[index] = 1_812_433_253u32
                .wrapping_mul(state[index - 1] ^ (state[index - 1] >> 30))
                .wrapping_add(index as u32);
        }
        Self { state, index: 624 }
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            for index in 0..624 {
                let next = (index + 1) % 624;
                let after = (index + 397) % 624;
                let value = (self.state[index] & 0x8000_0000)
                    | (self.state[next] & 0x7fff_ffff);
                self.state[index] = self.state[after] ^ (value >> 1);
                if value & 1 != 0 {
                    self.state[index] ^= 0x9908_b0df;
                }
            }
            self.index = 0;
        }
        let mut value = self.state[self.index];
        self.index += 1;
        value ^= value >> 11;
        value ^= (value << 7) & 0x9d2c_5680;
        value ^= (value << 15) & 0xefc6_0000;
        value ^= value >> 18;
        value
    }
}

impl Bindings {
    /// The `e` userdata handle. Any value works; it only has to be recognisable
    /// as this adapter's object in `Host::index`.
    pub const OBJECT: u32 = 0x4152_5445;

    /// Registers the usage surface of `source` united with the static names.
    ///
    /// The surface comes from [`Census`], i.e. from the scripts this pack
    /// actually ships, because the full native registry is not statically
    /// closable.
    pub fn new(source: Arc<dyn ScriptSource>) -> Result<Self> {
        let census = Census::run(source.as_ref())?;
        Ok(Self::with_surface(source, census.clua_used))
    }

    /// Registers `used` united with the static `CLua` names, without a census.
    pub fn with_surface(
        source: Arc<dyn ScriptSource>,
        used: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut known: BTreeSet<String> = used.into_iter().collect();
        for entry in host_map::CLUA_METHODS.iter().chain(host_map::OFF_TABLE_METHODS) {
            known.insert(entry.name.to_string());
        }
        let mut names = Vec::new();
        let mut methods = BTreeMap::new();
        for name in known {
            let id = names.len() as u32;
            methods.insert(name.clone(), id);
            names.push(name);
        }
        Self {
            source,
            names,
            methods,
            object: Self::OBJECT,
            diagnostics: BTreeMap::new(),
            queue: VecDeque::new(),
            tag_filter: None,
            canvas: [0, 0],
            input: InputFrame::default(),
            now: 0,
            frame: 0,
            multi_touch: false,
            flick_sensitivity: 50,
            touch_hold: false,
            global_capture: false,
            variables: BTreeMap::new(),
            magic_paths: BTreeMap::new(),
            surfaces: BTreeSet::new(),
            event_handlers: BTreeMap::new(),
            released: 0,
            key_overrides: BTreeMap::new(),
            script_status: 0,
            script_status_previous: 0,
            event_filter: None,
            log_filter: None,
            script_stack: Vec::new(),
            pending_stack_set: None,
            pending_debug_skip: None,
            rng: Mt19937::seeded(5489),
            save_storage: None,
        }
    }

    /// Wires the client storage capability so `e:isFileExists` can probe
    /// persisted files under `Mount::Save`.
    pub fn set_save_storage(&mut self, storage: Arc<dyn ClientStorage>) {
        self.save_storage = Some(storage);
    }

    /// Sets the stage extent read by `e:var("game.width"/"game.height")`.
    pub fn set_canvas(&mut self, canvas: [u32; 2]) {
        self.canvas = canvas;
    }

    /// Samples the running step: input, host clock and frame counter.
    ///
    /// The release edge is the previous step's `buttons_down` minus the
    /// current one. The native key state keeps a per-key `4` (released)
    /// event (`in.isDown` family, RVA 0x143680), so a release is observed
    /// for exactly the step after the button went up.
    pub fn advance(&mut self, input: InputFrame, now: u64, frame: u64) {
        self.released = self.input.buttons_down & !input.buttons_down;
        self.input = input;
        self.now = now;
        self.frame = frame;
        // `e:overrideKey` words last for the step that wrote them. The native
        // input poll that rewrites `[engine+0x1f58]` on fresh device input was
        // not isolated (only the `overrideKey` writer and the constructor's
        // clear are visible in `.text`), and the framework re-issues the
        // override every frame it wants to block input, so a per-step
        // lifetime is the recorded boundary.
        self.key_overrides.clear();
    }

    /// The shared button bits whose release edge this step observes
    /// (`released = previous.buttons_down & !current.buttons_down`).
    pub fn released_mask(&self) -> u64 {
        self.released
    }

    /// Whether this frame's override words carry a synthesised **push**.
    ///
    /// `e:overrideKey{status=…}` writes `(status & 0x3e) | 1` and the three
    /// bits the `isDown`/`isDownEdge`/`isUpEdge` readers test are `4`/`8`/`16`
    /// (body 0x143680); the framework's only other status value is `32`
    /// (`system/adv/vsync.lua:42`, `:48`, `:54`, `:74`, `:100`, `:112`,
    /// `:129`, `:147`), which writes `0x21` and is the framework's way of
    /// asking the engine to *generate a key press*: `adv_click` turns a
    /// click-wait advance into `flg.exclick = 124` (`system/adv/adv.lua:188`)
    /// and `vsync` converts exactly that into `overrideKey{key=124,
    /// status=32}`. The native input poll publishes the word as the key's
    /// push event for that frame, which is what releases the `@` wait.
    pub fn override_push(&self) -> bool {
        self.key_overrides.values().any(|word| word & 0x20 != 0)
    }

    /// Whether `e:overrideKey` synthesizes a push for `code` this frame.
    pub fn override_key_push(&self, code: i64) -> bool {
        self.key_overrides
            .get(&code)
            .is_some_and(|word| word & 0x20 != 0)
    }

    /// Whether `e:overrideKey` suppresses physical down-edge input for `code`.
    pub fn key_suppressed(&self, code: i64) -> bool {
        self.key_overrides
            .range(..=code)
            .next_back()
            .is_some_and(|(_, word)| *word != 0 && (*word & 0x8) == 0)
    }

    /// The script status cell (`[engine+0xb60]`).
    pub fn script_status(&self) -> i64 {
        self.script_status
    }

    /// Writes the status cell exactly as `e:setScriptStatus` (body 0x1c17e0)
    /// does: `[engine+0xb64]` gets the old value, `[engine+0xb60]` the new.
    ///
    /// The call itself fires nothing; the click-wait events belong to the
    /// status writer 0x1558a0, which the machine's own wait paths use. This
    /// method reports the transition so the machine can fire them there.
    pub fn set_script_status(&mut self, value: i64) -> Option<EventSlot> {
        let previous = self.script_status;
        self.script_status_previous = previous;
        self.script_status = value;
        if previous != 1 && value == 1 {
            Some(EventSlot::ClickWaitIn)
        } else if previous == 1 && value != 1 {
            Some(EventSlot::ClickWaitOut)
        } else {
            None
        }
    }

    /// The previous status value the native keeps at `[engine+0xb64]`.
    pub fn script_status_previous(&self) -> i64 {
        self.script_status_previous
    }

    /// Replaces the frame-stack snapshot `e:getScriptStack` reports.
    pub fn set_script_stack(&mut self, stack: Vec<(String, usize)>) {
        self.script_stack = stack;
    }

    /// Takes one `e:setScriptStack` request.
    pub fn take_pending_stack_set(&mut self) -> Option<(Option<String>, Option<i64>)> {
        self.pending_stack_set.take()
    }

    /// Takes one `e:debugSkip` request.
    pub fn take_pending_debug_skip(&mut self) -> Option<(Option<i64>, Option<String>)> {
        self.pending_debug_skip.take()
    }

    /// The function `e:setEventFilter` stored, if any.
    pub fn event_filter(&self) -> Option<FuncRef> {
        self.event_filter
    }

    /// The function `e:setLogFilter` stored, if any.
    pub fn log_filter(&self) -> Option<FuncRef> {
        self.log_filter
    }

    /// The `e` event object to pass to `[calllua]` functions.
    pub fn object(&self) -> Value {
        Value::UserData(self.object)
    }

    /// The registered method names in id order.
    pub fn registered(&self) -> &[String] {
        &self.names
    }

    /// Whether `name` is registered (the known set of this leaf).
    pub fn is_known(&self, name: &str) -> bool {
        self.methods.contains_key(name)
    }

    /// Names probed through `e:<name>` that are outside the registered set.
    pub fn diagnostics(&self) -> &BTreeMap<String, u64> {
        &self.diagnostics
    }

    /// Tags queued by `e:tag` / `e:enqueueTag`, in arrival order.
    pub fn queued(&self) -> &VecDeque<QueuedTag> {
        &self.queue
    }

    pub fn queue_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Drops every pending queued tag, used when `[reset]` discards the current
    /// scene and reloads `boot.script`.
    pub fn clear_queue(&mut self) {
        self.queue.clear();
    }

    pub fn take_tag(&mut self) -> Option<QueuedTag> {
        self.queue.pop_front()
    }

    /// Takes every entry queued after the first `pending` ones.
    ///
    /// The input pump's dispatches have to run in the frame they arrive
    /// (`e:tag` is immediate in the native, 0x1c0691), while a queue left by
    /// `e:enqueueTag` on a parked stream stays where it is
    /// (the frame drive model in `docs/native-api/artemis.md`). The queue is one
    /// deque, so the arrival index is what separates the two populations.
    pub fn take_queued_from(&mut self, pending: usize) -> Vec<QueuedTag> {
        self.queue.split_off(pending.min(self.queue.len())).into()
    }

    /// Takes the next queued entry at or after arrival index `pending`, leaving
    /// any later entries in the queue so a yielding tag does not drop them.
    pub fn take_one_queued_from(&mut self, pending: usize) -> Option<QueuedTag> {
        if pending < self.queue.len() {
            self.queue.remove(pending)
        } else {
            None
        }
    }

    /// Installs the tag handler table, the state `e:setTagFilter` keeps.
    pub fn install_tag_filter(&mut self, table: TableRef) {
        self.tag_filter = Some(table);
    }

    /// The installed tag handler table, if the pack installed one.
    pub fn tag_filter(&self) -> Option<TableRef> {
        self.tag_filter
    }

    /// Stores one native variable the way the `var` tag does.
    ///
    /// The value is kept as raw bytes: `data=` carries Pluto streams
    /// (`system/adv/fileio.lua:270-271`) and the native table has no text
    /// encoding in between. `e:var` hands the same bytes back.
    pub fn set_variable(&mut self, name: &str, value: impl AsRef<[u8]>) {
        self.variables
            .insert(name.to_string(), value.as_ref().to_vec());
    }

    /// Drops every variable the native `reset` clears (handler RVA 0x15afe0).
    ///
    /// The engine's third call (`[engine+0x64]` vtable `+0x1c`, 0x13f880)
    /// walks the variable store and erases each record whose key does not begin
    /// with `g.` (0x7d8304) or `s.` (0x7d8308) — the two classes the save
    /// manager also reads — so the `t.` class and any unprefixed name go. The
    /// store itself is reached exactly as the `var` handler reaches it
    /// (`0x17845e`/`0x17846a`), which is how the class is identified. Answers
    /// how many names were dropped, for evidence.
    pub fn clear_transient_variables(&mut self) -> usize {
        let before = self.variables.len();
        self.variables
            .retain(|name, _| name.starts_with("g.") || name.starts_with("s."));
        before - self.variables.len()
    }

    /// The native variable table, for the save writer and evidence tests.
    pub fn variables(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.variables
    }

    /// One `e:setMagicPath` entry: the native table takes exactly two strings,
    /// a name and a prefix (`body 0x1bfef0`: `LUA_TTABLE` check at `0x1bff31`,
    /// two `LUA_TSTRING` conversions, write into the process map at
    /// `0x1c050f`). An empty prefix erases the name (`erase` at `0x1c054e`).
    pub fn set_magic_path(&mut self, name: &str, prefix: &str) -> Result<()> {
        ensure!(
            !name.is_empty(),
            "e:setMagicPath: the name must not be empty; the native parser never \
             resolves a bare `:/...` path (0x1aac43)"
        );
        ensure!(
            !name.contains(['/', '\\', ':']),
            "e:setMagicPath: name `{name}` contains a path separator or colon; the \
             native resolver ends the name at `/`, `\\` or NUL (0x1aac43), so the \
             entry could never be reached"
        );
        if prefix.is_empty() {
            self.magic_paths.remove(name);
        } else {
            self.magic_paths.insert(name.to_string(), prefix.to_string());
        }
        Ok(())
    }

    /// The `e:setMagicPath` table, for diagnostics and evidence tests.
    pub fn magic_paths(&self) -> &BTreeMap<String, String> {
        &self.magic_paths
    }

    /// The surfaces bound through `e:bindSurface`/`e:bindSurfaceAsync`, as
    /// resolved pack entries.
    pub fn surfaces(&self) -> &BTreeSet<String> {
        &self.surfaces
    }

    /// Resolves one surface path to its pack entry.
    ///
    /// The surface bodies (0x1c3840/0x1c3970/0x1c3aa0) pass the string to the
    /// surface manager unchanged, so no magic-path table applies. Layers are
    /// addressed without an extension (`pa/ui/mw`); the Windows rule table
    /// (`system/csv_windows.tbl` `rule_ext`) is `.png`, so the second
    /// candidate carries it.
    fn resolve_surface(&self, path: &str) -> Option<String> {
        let mut candidates = vec![path.to_string()];
        if !path.contains('.') {
            candidates.push(format!("{path}.png"));
        }
        candidates
            .into_iter()
            .find(|candidate| self.source.has_script(candidate))
    }

    /// `e:bindSurface` / `e:bindSurfaceAsync` (bodies 0x1c3840/0x1c3970).
    fn bind_surface(&mut self, args: &[Value], method: &str) -> Result<()> {
        let path = match args.first() {
            Some(value) => path_arg(value, method)?,
            None => bail!("CLua `{method}` needs the surface path as its first argument"),
        };
        let resolved = self.resolve_surface(&path).with_context(|| {
            format!(
                "e:{method}(`{path}`): the pack holds neither `{path}` nor `{path}.png`; \
                 the native body hands the string to the surface manager, which fails the \
                 load (body 0x1c3840/0x1c3970)"
            )
        })?;
        self.surfaces.insert(resolved);
        Ok(())
    }

    /// `e:unbindSurface` (body 0x1c3aa0): erase one binding. An unknown path is
    /// the native map erase of nothing.
    fn unbind_surface(&mut self, args: &[Value], method: &str) -> Result<()> {
        let path = match args.first() {
            Some(value) => path_arg(value, method)?,
            None => bail!("CLua `{method}` needs the surface path as its first argument"),
        };
        let resolved = self.resolve_surface(&path);
        let removed = match resolved {
            Some(resolved) => self.surfaces.remove(&resolved),
            None => self.surfaces.remove(&path),
        };
        if !removed {
            log::debug!(
                target: "crysirror_artemis",
                "e:{method}(`{path}`): no bound surface carries that path"
            );
        }
        Ok(())
    }

    /// Stores one `e:setEventHandler` entry; an empty `name` clears the slot,
    /// which is the native zero-length `std::string` ("not registered").
    pub fn set_event_handler(&mut self, slot: EventSlot, name: &str) {
        if name.is_empty() {
            self.event_handlers.remove(&slot);
        } else {
            self.event_handlers.insert(slot, name.to_string());
        }
    }

    /// The handler registered for `slot`, if any.
    pub fn event_handler(&self, slot: EventSlot) -> Option<&str> {
        self.event_handlers.get(&slot).map(String::as_str)
    }

    /// Takes the handler out of `slot`.
    ///
    /// Normal native event triggers keep the slot registered across successful
    /// fires (`test al, al; je <skip_clear>` skips clearing when `0x1bc7a0`
    /// returns `al = 0`); this helper explicitly removes and returns the entry.
    pub fn take_event_handler(&mut self, slot: EventSlot) -> Option<String> {
        self.event_handlers.remove(&slot)
    }

    /// Resolve one script path through the magic table.
    ///
    /// The native resolver (`0x1aac10`) recognises `":" + name` where the name
    /// ends at `/`, `\\` or the string end and answers the mapped prefix plus
    /// the separator and remainder (`0x1aad34`). The port keeps pack paths
    /// `/`-separated, so a `\\` tail is normalised.
    pub fn resolve_magic_path(&self, path: &str) -> MagicPath {
        let Some(rest) = path.strip_prefix(':') else {
            return MagicPath::Plain(path.to_string());
        };
        let end = rest.find(['/', '\\']).unwrap_or(rest.len());
        let name = &rest[..end];
        let tail = rest[end..].replace('\\', "/");
        match self.magic_paths.get(name) {
            Some(prefix) => MagicPath::Resolved(format!("{prefix}{tail}")),
            None => MagicPath::Unknown {
                name: name.to_string(),
                path: path.to_string(),
            },
        }
    }

    /// Reads one native variable as bytes; an unset name answers `"0"`.
    pub fn variable_bytes(&self, name: &str) -> Vec<u8> {
        self.variables
            .get(name)
            .cloned()
            .unwrap_or_else(|| b"0".to_vec())
    }

    /// Reads one native variable as text (lossy only for diagnostics).
    pub fn variable(&self, name: &str) -> String {
        String::from_utf8_lossy(&self.variable_bytes(name)).into_owned()
    }

    /// Resolves a tag name to its handler side.
    ///
    /// A [`DUAL_TAGS`] name is dual even when the Lua state of a synthetic
    /// fixture has not loaded the framework: in the shipped game both tables
    /// own it. Which side runs is decided by the machine
    /// ([`crate::host_map::DUAL_PRECEDENCE`]).
    pub fn route(&self, lua: &Lua, name: &str) -> Route {
        let native = host_map::native_tag(name).is_some();
        let lua_side = match self.tag_filter {
            Some(table) => !matches!(
                lua.get_field(table, name).unwrap_or(Value::Nil),
                Value::Nil
            ),
            None => false,
        };
        match (native, lua_side) {
            _ if DUAL_TAGS.contains(&name) => Route::Dual,
            (true, true) => Route::Dual,
            (true, false) => Route::Native,
            (false, true) => Route::Lua,
            (false, false) => Route::Unknown,
        }
    }

    /// The `tags.<name>` function, if the framework defined one in the
    /// installed handler table.
    pub fn lua_tag(&self, lua: &Lua, name: &str) -> Option<Value> {
        let table = self.tag_filter?;
        match lua.get_field(table, name).unwrap_or(Value::Nil) {
            Value::Nil => None,
            other => Some(other),
        }
    }

    /// Resolves an `include`/`require` name against the pack.
    ///
    /// The framework lists bare stems (`adv/var`), requires modules under their
    /// dotted name (`adv.var`), and the boot script names files with their
    /// extension, so the candidates are tried in that order: the name as
    /// written, then with `.lua`, then the dotted form as a path, then under
    /// the `system/` root the framework lives in.
    fn resolve(&self, name: &str) -> Option<(String, Vec<u8>)> {
        let mut candidates = vec![name.to_string()];
        if !name.contains('.') {
            candidates.push(format!("{name}.lua"));
        } else if !name.contains('/') && !name.ends_with(".lua") {
            candidates.push(format!("{}.lua", name.replace('.', "/")));
        }
        if !name.starts_with("system/") {
            candidates.push(format!("system/{name}"));
            if !name.contains('.') {
                candidates.push(format!("system/{name}.lua"));
            }
        }
        candidates.dedup();
        for candidate in candidates {
            if let Ok(bytes) = self.source.read_script(&candidate) {
                return Some((candidate, bytes));
            }
        }
        None
    }

    fn save_file_exists(&self, plain: &str) -> bool {
        let Some(storage) = self.save_storage.as_ref() else {
            return false;
        };
        let normalized = plain.replace('\\', "/");
        let mut trimmed = normalized.as_str();
        loop {
            if let Some(rest) = trimmed.strip_prefix("./") {
                trimmed = rest;
            } else if let Some(rest) = trimmed.strip_prefix('/') {
                trimmed = rest;
            } else {
                break;
            }
        }
        if trimmed.is_empty() {
            return false;
        }
        let Ok(vfs) = VfsPath::new(Mount::Save, trimmed) else {
            return false;
        };
        match storage.metadata(Mount::Save, vfs.relative()) {
            Ok(meta) => meta.is_some(),
            Err(crysirror_core::Error::Unsupported(_)) => storage.exists(&vfs),
            Err(_) => false,
        }
    }

    /// Drops the `e` receiver a colon call passes as the first argument.
    fn args<'a>(args: &'a [Value]) -> &'a [Value] {
        match args.first() {
            Some(Value::UserData(id)) if *id == Self::OBJECT => &args[1..],
            _ => args,
        }
    }

    fn flag(args: &[Value], name: &str) -> Result<bool> {
        match args.first() {
            Some(Value::Bool(value)) => Ok(*value),
            Some(Value::Int(value)) => Ok(*value != 0),
            // `system/init.lua` passes `0`/`1` numeric flags; the native
            // luabind bool parameter accepts them (docs/native-api/artemis.md).
            Some(Value::Num(value)) => Ok(*value != 0.0),
            Some(Value::Nil) | None => Ok(false),
            Some(other) => bail!("`e:{name}` expects a boolean, got a {}", other.type_name()),
        }
    }

    fn number_arg(args: &[Value], name: &str) -> Result<i64> {
        match args.first() {
            Some(value) => value
                .as_i64()
                .with_context(|| format!("`e:{name}` expects a number")),
            None => bail!("`e:{name}` expects a number"),
        }
    }

    fn include(&mut self, lua: &mut Lua, args: &[Value]) -> Result<()> {
        let path = match args.first() {
            Some(value) => path_arg(value, "include")?,
            None => bail!("CLua `include` needs the script path as its first argument"),
        };
        // The source reader behind `CLua` resolves the magic table before the
        // pack lookup, exactly as `isFileExists` does (0x1aac10): the framework
        // hands `include` the composed `:name/rest` path
        // (`system/adv/image.lua:41,49`), and `isFileExists` on the same string
        // answers true, so the include must resolve it too.
        let (resolved, bytes) = match self.resolve_magic_path(&path) {
            MagicPath::Plain(plain) => self
                .resolve(&plain)
                .with_context(|| format!("CLua include `{path}`: the pack holds no such Lua source"))?,
            MagicPath::Resolved(resolved) => {
                let bytes = self
                    .source
                    .read_script(&resolved)
                    .with_context(|| format!("CLua include `{path}`: no `{resolved}` entry"))?;
                (resolved, bytes)
            }
            MagicPath::Unknown { name, path } => bail!(
                "CLua include `{path}`: the magic-path name `{name}` is not in the \
                 `e:setMagicPath` table (resolver 0x1aac10 fails the path)"
            ),
        };
        // `CLua::include` (RVA 0x1be150) checks that its argument is a string,
        // reads the pack entry and hands the bytes to the Lua loader; it never
        // dispatches on the extension, which is why the framework includes
        // `system/csv_windows.tbl` as Lua source.
        let script = script::Script::Lua {
            name: resolved.clone(),
            source: bytes,
        };
        let chunk = script.compile_on(lua)?;
        lua.call(&chunk, Vec::new(), self)
            .with_context(|| format!("CLua include `{resolved}`: chunk"))?;
        Ok(())
    }

    fn enqueue(&mut self, lua: &Lua, method: &str, args: &[Value]) -> Result<()> {
        let table = match args.first() {
            Some(Value::Table(table)) => *table,
            Some(other) => bail!(
                "CLua `{method}` takes a tag table, not a {} value",
                other.type_name()
            ),
            None => bail!("CLua `{method}` takes a tag table as its first argument"),
        };
        let name = match lua.table(table)?.get(&Value::Int(1)) {
            Value::Str(name) => String::from_utf8_lossy(&name).into_owned(),
            other => bail!(
                "CLua `{method}`: the first table element is {}, not the tag name",
                other.type_name()
            ),
        };
        let mut attrs = Vec::new();
        let mut key = Value::Nil;
        while let Some((next, value)) = lua.table(table)?.next(&key)? {
            key = next.clone();
            let name = match &key {
                // `e:tag{"bg", "first"}`: element 1 is the tag name, later
                // integers are positional arguments, which the native readers
                // key "0", "1", … (`.asb` stores those very keys).
                Value::Int(1) => continue,
                Value::Int(index) if *index >= 2 => (index - 2).to_string(),
                other => match other.as_bytes() {
                    Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                    None => bail!(
                        "CLua `{method}` tag `{name}`: attribute name {} is not a string or a positional index",
                        other.type_name()
                    ),
                },
            };
            attrs.push((name, attr_value(&value)?));
        }
        attrs.sort();
        self.queue.push_back(QueuedTag { name, attrs });
        Ok(())
    }

    /// Queues one command the adapter built itself.
    ///
    /// The native `tag` (handler 0x157300) reads its command out of its own
    /// attribute map and hands the record to the dispatcher; `e:tag` reaches
    /// the same queue through `enqueue`. Both therefore land here.
    pub fn enqueue_named(&mut self, name: String, attrs: Vec<(String, Option<Vec<u8>>)>) {
        self.queue.push_back(QueuedTag { name, attrs });
    }

    /// The binding state a session snapshot carries.
    ///
    /// The Lua heap stays out of it: the tag-filter table, the event/log filter
    /// functions and the `e` userdata are references into the running VM, and a
    /// restore keeps that VM. Host facts (the step's `InputFrame`, the previous
    /// button mask, the sampled clock) are not state: the next step supplies
    /// them.
    pub fn save_state(&self) -> BindingsSave {
        BindingsSave {
            variables: self
                .variables
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            magic_paths: self.magic_paths.clone(),
            surfaces: self.surfaces.iter().cloned().collect(),
            event_handlers: self
                .event_handlers
                .iter()
                .map(|(slot, name)| (*slot, name.clone()))
                .collect(),
            key_overrides: self
                .key_overrides
                .iter()
                .map(|(key, word)| (*key, *word))
                .collect(),
            script_status: self.script_status,
            script_status_previous: self.script_status_previous,
            multi_touch: self.multi_touch,
            flick_sensitivity: self.flick_sensitivity,
            touch_hold: self.touch_hold,
            global_capture: self.global_capture,
            queue: self.queue.iter().cloned().collect(),
            rng_state: self.rng.state.to_vec(),
            rng_index: self.rng.index as u64,
        }
    }

    /// Validates and commits one snapshot state.
    ///
    /// Validation happens before the first assignment, so a malformed state
    /// leaves the binding store untouched.
    pub fn restore_state(&mut self, save: BindingsSave) -> Result<()> {
        ensure!(
            save.rng_state.len() == self.rng.state.len(),
            "binding snapshot carries {} MT19937 words, the generator has {}",
            save.rng_state.len(),
            self.rng.state.len()
        );
        ensure!(
            (save.rng_index as usize) <= self.rng.state.len(),
            "binding snapshot MT19937 index {} is outside 0..={}",
            save.rng_index,
            self.rng.state.len()
        );
        let mut rng = Mt19937 {
            state: [0u32; 624],
            index: save.rng_index as usize,
        };
        rng.state.copy_from_slice(&save.rng_state);
        self.variables = save.variables.into_iter().collect();
        self.magic_paths = save.magic_paths;
        self.surfaces = save.surfaces.into_iter().collect();
        self.event_handlers = save.event_handlers.into_iter().collect();
        self.key_overrides = save.key_overrides.into_iter().collect();
        self.script_status = save.script_status;
        self.script_status_previous = save.script_status_previous;
        self.multi_touch = save.multi_touch;
        self.flick_sensitivity = save.flick_sensitivity;
        self.touch_hold = save.touch_hold;
        self.global_capture = save.global_capture;
        self.queue = save.queue.into();
        self.rng = rng;
        Ok(())
    }

    /// Whether a host request the machine has not applied is still waiting.
    ///
    /// `e:setScriptStack` and `e:debugSkip` select machine cells and are
    /// drained inside the same step; a snapshot taken between the Lua call and
    /// the drain would have to name a request it cannot carry.
    pub fn has_pending_host_request(&self) -> bool {
        self.pending_stack_set.is_some() || self.pending_debug_skip.is_some()
    }
}

/// The serializable part of [`Bindings`], one field per durable cell.
///
/// `released` (the previous step's button mask), `input`, `now`, `frame` and
/// `canvas` are not here: the first three are host facts of one step, and the
/// canvas is part of the validated start-up contract the session carries.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingsSave {
    pub variables: Vec<(String, Vec<u8>)>,
    pub magic_paths: BTreeMap<String, String>,
    pub surfaces: Vec<String>,
    pub event_handlers: Vec<(EventSlot, String)>,
    pub key_overrides: Vec<(i64, i32)>,
    pub script_status: i64,
    pub script_status_previous: i64,
    pub multi_touch: bool,
    pub flick_sensitivity: u32,
    pub touch_hold: bool,
    pub global_capture: bool,
    pub queue: Vec<QueuedTag>,
    pub rng_state: Vec<u32>,
    pub rng_index: u64,
}

impl Host for Bindings {
    fn index(&mut self, lua: &mut Lua, object: u32, key: &Value) -> Result<Value> {
        if object != self.object {
            bail!("userdata {object} is not the Artemis event object");
        }
        let Some(bytes) = key.as_bytes() else {
            bail!(
                "the Artemis event object is indexed by method name, not a {} value",
                key.type_name()
            );
        };
        let name = String::from_utf8_lossy(bytes).into_owned();
        match self.methods.get(&name) {
            Some(id) => Ok(lua.host_function(*id)),
            // luabind answers `nil` for a method it never registered; the
            // framework uses that in existence probes, so it is recorded
            // instead of being turned into an error.
            None => {
                *self.diagnostics.entry(name).or_insert(0) += 1;
                Ok(Value::Nil)
            }
        }
    }

    fn call(&mut self, lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        // `pluto` is not a `CLua` method: the engine registers it as its own
        // module from the static table at VA 0x89411c. Its two entries keep
        // their own ids above the method space (see `crate::pluto`), so the
        // registered `CLua` surface is unchanged.
        if id == crate::pluto::HOST_PERSIST {
            return crate::pluto::persist(lua, &args);
        }
        if id == crate::pluto::HOST_UNPERSIST {
            return crate::pluto::unpersist(lua, &args);
        }
        let name = match self.names.get(id as usize) {
            Some(name) => name.clone(),
            None => bail!("CLua host function {id} is not registered"),
        };
        // `e:include(x)` is `e.include(e, x)`: a bound method receives the
        // object as `self`, exactly as luabind passes it.
        let args = Self::args(&args);
        // The contract table decides before the dispatcher: an entry that is
        // not Handled fails by name with the reason host_map records, and a
        // Handled name the dispatcher does not implement is a table/dispatcher
        // disagreement, never a silent success.
        let row = host_map::method(&name);
        if let Some(entry) = row {
            match entry.route.state() {
                host_map::State::Handled => {}
                host_map::State::Unsupported => bail!(
                    "e:{name} is unsupported: {}",
                    entry.route.reason().unwrap_or("no reason recorded")
                ),
                host_map::State::Open => bail!(
                    "e:{name} is Open: {}",
                    entry.route.reason().unwrap_or("no reason recorded")
                ),
            }
        }
        match name.as_str() {
            "include" => {
                self.include(lua, args)?;
                Ok(Vec::new())
            }
            "now" => Ok(vec![Value::Int(i64::try_from(self.now).unwrap_or(i64::MAX))]),
            "getFrameNumber" => Ok(vec![Value::Int(
                i64::try_from(self.frame).unwrap_or(i64::MAX),
            )]),
            "isFileExists" => {
                let path = match args.first() {
                    Some(value) => path_arg(value, "isFileExists")?,
                    None => bail!("CLua `isFileExists` needs a path"),
                };
                // `0x1bfe20`: the native body resolves the magic form first and
                // answers false when the name is unbound (`0x1aad2c` miss ->
                // `sete` inverted); only a plain path keeps the candidate walk.
                let exists = match self.resolve_magic_path(&path) {
                    MagicPath::Plain(plain) => {
                        self.resolve(&plain).is_some() || self.save_file_exists(&plain)
                    }
                    MagicPath::Resolved(resolved) => self.source.has_script(&resolved),
                    MagicPath::Unknown { .. } => false,
                };
                Ok(vec![Value::Bool(exists)])
            }
            "convertEncoding" => {
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:convertEncoding takes a table {{from, to, source}}, not a {} value",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:convertEncoding takes a table {{from, to, source}} as its first argument"
                    ),
                };
                let read_str = |key: &str| -> Result<Vec<u8>> {
                    match lua.table(table)?.get_str(key) {
                        Value::Str(bytes) => Ok(bytes.to_vec()),
                        Value::Nil => Ok(Vec::new()),
                        other => bail!(
                            "e:convertEncoding: `{key}` is {}, not a string",
                            other.type_name()
                        ),
                    }
                };
                let from = String::from_utf8_lossy(&read_str("from")?).to_ascii_lowercase();
                let to = String::from_utf8_lossy(&read_str("to")?).to_ascii_lowercase();
                let source = read_str("source")?;
                let resolve_enc = |label: &str| -> &'static encoding_rs::Encoding {
                    match label {
                        "sjis" | "shift_jis" | "shift-jis" | "cp932" | "ms932" => {
                            encoding_rs::SHIFT_JIS
                        }
                        "gbk" | "gb2312" | "cp936" | "gb18030" => encoding_rs::GBK,
                        "utf16" | "utf-16" | "utf-16le" | "utf16le" => encoding_rs::UTF_16LE,
                        "utf16be" | "utf-16be" => encoding_rs::UTF_16BE,
                        _ => encoding_rs::UTF_8,
                    }
                };
                let (decoded, _, _) = resolve_enc(&from).decode(&source);
                let out = if to == "utf8" || to == "utf-8" || to.is_empty() {
                    decoded.as_bytes().to_vec()
                } else {
                    let (encoded, _, _) = resolve_enc(&to).encode(&decoded);
                    encoded.into_owned()
                };
                Ok(vec![Value::bytes(&out)])
            }
            "setMagicPath" => {
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:setMagicPath takes a table {{name, prefix}}, not a {} value \
                         (native body 0x1bfef0 checks LUA_TTABLE at 0x1bff31)",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:setMagicPath takes a table {{name, prefix}} as its first argument"
                    ),
                };
                let element = |index: i64| -> Result<Value> {
                    Ok(lua.table(table)?.get(&Value::Int(index)))
                };
                let name = match element(1)? {
                    Value::Str(bytes) => String::from_utf8(bytes.to_vec())
                        .context("e:setMagicPath: the name is not UTF-8")?,
                    other => bail!(
                        "e:setMagicPath: table element 1 is {}, not the name string",
                        other.type_name()
                    ),
                };
                let prefix = match element(2)? {
                    Value::Str(bytes) => String::from_utf8(bytes.to_vec())
                        .context("e:setMagicPath: the prefix is not UTF-8")?,
                    other => bail!(
                        "e:setMagicPath: table element 2 is {}, not the prefix string",
                        other.type_name()
                    ),
                };
                let extra = element(3)?;
                ensure!(
                    extra.is_nil(),
                    "e:setMagicPath: the table holds a third element ({}); the native \
                     reader takes exactly two strings",
                    extra.type_name()
                );
                self.set_magic_path(&name, &prefix)?;
                Ok(Vec::new())
            }
            "setEventHandler" => {
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:setEventHandler takes the registration table as its first \
                         argument, not a {} value (native body 0x1c2f20 checks LUA_TTABLE \
                         at 0x1c2f64 and reports「setEventHandlerの引数が不正です」)",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:setEventHandler takes the registration table as its first \
                         argument (native body 0x1c2f20 checks LUA_TTABLE at 0x1c2f64)"
                    ),
                };
                // The native body walks the table and compares each string key
                // against eight literals (0x1c3177..0x1c36f9), skipping unknown
                // and non-string keys silently. Reading exactly those literals
                // is that skip, and `get_str` is a raw read like the native
                // `next` loop (`__index` never runs there either). Values are
                // collected before any slot is written, so a refused value
                // leaves the previous registrations untouched.
                let mut pending: Vec<(EventSlot, String)> = Vec::new();
                for (key, slot) in EventSlot::KEYS {
                    match lua.table(table)?.get_str(key) {
                        Value::Nil => {}
                        Value::Str(bytes) => {
                            let name = String::from_utf8(bytes.to_vec()).with_context(|| {
                                format!(
                                    "e:setEventHandler: `{key}` is not UTF-8; the slot holds a \
                                     handler name the trigger looks up"
                                )
                            })?;
                            pending.push((slot, name));
                        }
                        other => bail!(
                            "e:setEventHandler: `{key}` holds a {}, not the handler-name \
                             string the native value conversion takes (0x1c6660); no slot is \
                             written",
                            other.type_name()
                        ),
                    }
                }
                for (slot, name) in pending {
                    self.set_event_handler(slot, &name);
                }
                Ok(Vec::new())
            }
            "var" => {
                let Some(Value::Str(bytes)) = args.first() else {
                    bail!("`e:var` expects a name");
                };
                let name =
                    std::str::from_utf8(bytes).context("`e:var` name is not UTF-8")?;
                // The `var` tag owns the table. The three keys the framework
                // reads before any `var` runs keep their established answers
                // as the fallback; every other unset name answers `"0"`, the
                // native table's default (`system/adv/fileio.lua:262-267`).
                // Stored values come back as the raw bytes they went in as,
                // so a `pluto.persist` stream round-trips through `e:var`.
                let answer: Vec<u8> = match name {
                    _ if self.variables.contains_key(name) => {
                        self.variables.get(name).cloned().unwrap_or_default()
                    }
                    "game.os" => b"windows".to_vec(),
                    "game.width" => self.canvas[0].to_string().into_bytes(),
                    "game.height" => self.canvas[1].to_string().into_bytes(),
                    _ => b"0".to_vec(),
                };
                Ok(vec![Value::bytes(&answer)])
            }
            "tag" | "enqueueTag" => {
                self.enqueue(lua, &name, args)?;
                Ok(Vec::new())
            }
            "setTagFilter" => {
                ensure!(
                    args.len() == 1,
                    "CLua `setTagFilter` takes one argument, got {}",
                    args.len()
                );
                let Some(Value::Table(table)) = args.first() else {
                    bail!(
                        "CLua `setTagFilter` needs a table: the native method rejects any other \
                         argument type"
                    );
                };
                self.install_tag_filter(*table);
                Ok(Vec::new())
            }
            "isDown" | "isDownEdge" | "isUpEdge" => {
                // Body 0x1c4110/0x1c4190/0x1c4210: require one number (type 3),
                // convert it to the key code and ask the input object's
                // vtable (+0x10/+0x14/+0x18). The input object (in.isDown RVA
                // 0x143680) walks the nearest nonzero key-state word at or
                // below the code and then the per-key event slot: down is
                // `state & 4` with event 1..=3, down edge `state & 8` with
                // event 1, up edge `state & 16` with event 4. The code's
                // canonical bit plus any host surrogate bit presses it
                // (`host_map::SURROGATE_KEYS`: TAB→F7, SHIFT→F8).
                let code = Self::number_arg(args, &name)?;
                let mask = host_map::key_press_mask(code);
                let forced = self
                    .key_overrides
                    .range(..=code)
                    .next_back()
                    .map(|(_, word)| *word)
                    .filter(|word| *word != 0);
                let answer = match name.as_str() {
                    "isDown" => {
                        mask.is_some_and(|mask| self.input.buttons_down & mask != 0)
                            && forced.is_none_or(|word| word & 0x4 != 0)
                    }
                    "isDownEdge" => {
                        mask.is_some_and(|mask| self.input.buttons_pressed & mask != 0)
                            && forced.is_none_or(|word| word & 0x8 != 0)
                    }
                    _ => {
                        mask.is_some_and(|mask| self.released & mask != 0)
                            && forced.is_none_or(|word| word & 0x10 != 0)
                    }
                };
                if mask.is_none() {
                    // Engine-synthesised codes (touch/flick/pad) have no shared
                    // button; the frame is the only input source, so the answer
                    // is "not pressed" and the code is logged for evidence.
                    log::debug!(
                        target: "crysirror_artemis",
                        "e:{name}({code}): no shared button publishes this key code"
                    );
                }
                Ok(vec![Value::Bool(answer)])
            }
            "overrideKey" => {
                // Body 0x1c4860: one table (type 5) holding optional `key` and
                // `status` numbers. A `status` writes `(status & 0x3e) | 1`
                // into the input state word (all keys when `key` is absent);
                // an absent `status` writes 0. A single `key` above 0x13f is
                // ignored, exactly like the body's `cmp ecx, 0x13f; ja`.
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:overrideKey takes a table {{key=…, status=…}}, not a {} value \
                         (native body 0x1c4860 checks LUA_TTABLE at 0x1c489c)",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:overrideKey takes a table {{key=…, status=…}} (native body 0x1c4860)"
                    ),
                };
                let mut key: Option<i64> = None;
                let mut status: Option<i64> = None;
                let mut cursor = Value::Nil;
                while let Some((next, value)) = lua.table(table)?.next(&cursor)? {
                    cursor = next.clone();
                    let Some(name) = next.as_bytes() else {
                        continue;
                    };
                    match name {
                        b"key" => {
                            key = Some(value.as_i64().ok_or_else(|| {
                                anyhow::anyhow!("e:overrideKey: `key` is not a number")
                            })?)
                        }
                        b"status" => {
                            status = Some(value.as_i64().ok_or_else(|| {
                                anyhow::anyhow!("e:overrideKey: `status` is not a number")
                            })?)
                        }
                        _ => {}
                    }
                }
                match status {
                    Some(status) => {
                        let word = ((status as i32) & 0x3e) | 1;
                        match key {
                            Some(key) if (0..=0x13f).contains(&key) => {
                                self.key_overrides.insert(key, word);
                            }
                            Some(_) => {}
                            None => {
                                for key in 0..=0x13f {
                                    self.key_overrides.insert(key, word);
                                }
                            }
                        }
                    }
                    None => match key {
                        Some(key) if (0..=0x13f).contains(&key) => {
                            self.key_overrides.remove(&key);
                        }
                        Some(_) => {}
                        None => self.key_overrides.clear(),
                    },
                }
                Ok(Vec::new())
            }
            "getScriptStatus" => Ok(vec![Value::Int(self.script_status)]),
            "setScriptStatus" => {
                // Body 0x1c17e0: one number (type 3); `[engine+0xb64]` gets the
                // old status and `[engine+0xb60]` the new one.
                let value = Self::number_arg(args, &name)?;
                self.set_script_status(value);
                Ok(Vec::new())
            }
            "getScriptWaitReason" => {
                // Body 0x1c1830 builds a table from five engine cells:
                // `time` = [engine+0xacc] (when byte +0xad0 is set),
                // `textTween` = true (+0xad1), `textClearTween` = true
                // (+0xad2), `sound` = value at +0xad4 (+0xad3), `video` =
                // value at +0xaf4 (+0xaf0). The adapter's waits are the frame
                // wait and the queue wait; none of the five native sources is
                // driven, so the honest table is empty.
                Ok(vec![Value::Table(lua.new_table())])
            }
            "getScriptStack" => {
                // Body 0x1c1b20 walks the engine stack map ([engine+0xb68],
                // base +0xb74, count +0xb78) bottom-up and appends one table
                // per frame: `index` (the frame's current command ordinal),
                // `file` and `reservedCommands`. The adapter keeps no
                // per-frame reserved-command queue, so that list is empty.
                let stack = lua.new_table();
                for (position, (file, cursor)) in self.script_stack.iter().enumerate() {
                    let entry = lua.new_table();
                    lua.set_field(entry, "index", Value::Int(*cursor as i64))?;
                    lua.set_field(entry, "file", Value::bytes(file.as_bytes()))?;
                    let reserved = lua.new_table();
                    lua.set_field(entry, "reservedCommands", Value::Table(reserved))?;
                    lua.table_mut(stack)?
                        .set(&Value::Int(position as i64 + 1), Value::Table(entry))?;
                }
                Ok(vec![Value::Table(stack)])
            }
            "setScriptStack" => {
                // Body 0x5c23d0: one table (type 5); each table entry may hold
                // a `file` string and an `index` number, and the last value of
                // each wins (the body writes the two current-position cells
                // [engine+0xab0]/[engine+0xac8]). The machine applies the
                // request to its current frame after the call returns.
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:setScriptStack takes a table of {{file=…, index=…}} entries, not a \
                         {} value (native body 0x5c23d0 checks LUA_TTABLE at 0x1c240f)",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:setScriptStack takes a table of {{file=…, index=…}} entries \
                         (native body 0x5c23d0)"
                    ),
                };
                let mut file: Option<String> = None;
                let mut index: Option<i64> = None;
                let mut cursor = Value::Nil;
                while let Some((next, value)) = lua.table(table)?.next(&cursor)? {
                    cursor = next.clone();
                    let Value::Table(entry) = value else {
                        continue;
                    };
                    if let Value::Str(bytes) = lua.table(entry)?.get_str("file") {
                        file = Some(
                            String::from_utf8(bytes.to_vec())
                                .context("e:setScriptStack: `file` is not UTF-8")?,
                        );
                    }
                    if let Some(number) = lua.table(entry)?.get_str("index").as_i64() {
                        index = Some(number);
                    }
                }
                self.pending_stack_set = Some((file, index));
                Ok(Vec::new())
            }
            "random" => {
                // Body 0x1bf1a0: one draw from the engine generator and no
                // argument read. The seed source is not isolated, so the
                // adapter's generator starts from MT19937's default seed and a
                // replay of the same script draws the same sequence.
                ensure!(
                    args.is_empty(),
                    "e:random takes no argument (native body 0x1bf1a0 reads none), got {}",
                    args.len()
                );
                Ok(vec![Value::Int(i64::from(self.rng.next_u32()))])
            }
            "debugSkip" => {
                // Body 0x1bea40: one table (type 5) holding `index` or
                // `label`; the body stores the target at [engine+0x33d0] and
                // the script interpreter at 0x150f00 clears it and fires
                // `onDebugSkipOut` (slot +0x3a00) once the skip completes.
                let table = match args.first() {
                    Some(Value::Table(table)) => *table,
                    Some(other) => bail!(
                        "e:debugSkip takes a table {{index=…}} or {{label=…}}, not a {} value \
                         (native body 0x1bea40 checks LUA_TTABLE at 0x1bea7f)",
                        other.type_name()
                    ),
                    None => bail!(
                        "e:debugSkip takes a table {{index=…}} or {{label=…}} (native body 0x1bea40)"
                    ),
                };
                let mut index: Option<i64> = None;
                let mut label: Option<String> = None;
                let mut cursor = Value::Nil;
                while let Some((next, value)) = lua.table(table)?.next(&cursor)? {
                    cursor = next.clone();
                    let Some(name) = next.as_bytes() else {
                        continue;
                    };
                    match name {
                        b"index" => {
                            index = Some(value.as_i64().ok_or_else(|| {
                                anyhow::anyhow!("e:debugSkip: `index` is not a number")
                            })?)
                        }
                        b"label" => {
                            if let Value::Str(bytes) = &value {
                                label = Some(
                                    String::from_utf8(bytes.to_vec())
                                        .context("e:debugSkip: `label` is not UTF-8")?,
                                );
                            }
                        }
                        _ => {}
                    }
                }
                ensure!(
                    index.is_some() || label.is_some(),
                    "e:debugSkip: one of `index` or `label` is required (native body 0x1bea40 \
                     reports the argument error at file 0x7e1a60)"
                );
                self.pending_debug_skip = Some((index, label));
                Ok(Vec::new())
            }
            "setEventFilter" | "setLogFilter" => {
                // Bodies 0x1c1680/0x1c16c0 require LUA_TFUNCTION (type 6) and
                // store the function on the `CLua` object (+0x2c / +0x34).
                // The native consumer of those slots is not part of this
                // adapter, so registration is the whole implemented contract.
                let body = if name == "setEventFilter" { 0x1c1680 } else { 0x1c16c0 };
                let function = match args.first() {
                    Some(Value::Function(function)) => *function,
                    Some(other) => bail!(
                        "e:{name} takes a Lua function, not a {} value (native body {body:#x} \
                         checks LUA_TFUNCTION)",
                        other.type_name()
                    ),
                    None => bail!("e:{name} takes a Lua function (native body {body:#x})"),
                };
                if name == "setEventFilter" {
                    self.event_filter = Some(function);
                } else {
                    self.log_filter = Some(function);
                }
                Ok(Vec::new())
            }
            "file" => {
                // Body 0x1bfc40: one string (type 4), resolved through the
                // `e:setMagicPath` table (resolver 0x1aac10) and then read
                // whole from the pack. The native body logs「指定されたファイルが
                // 見つかりません」and answers nil when the entry is absent, so a
                // successful answer is the entry's bytes and a miss is nil.
                let path = match args.first() {
                    Some(value) => path_arg(value, "file")?,
                    None => bail!("CLua `file` needs the path as its first argument"),
                };
                let resolved = match self.resolve_magic_path(&path) {
                    MagicPath::Plain(plain) => plain,
                    MagicPath::Resolved(resolved) => resolved,
                    MagicPath::Unknown { name, path } => {
                        log::debug!(
                            target: "crysirror_artemis",
                            "e:file(`{path}`): magic name `{name}` is not bound"
                        );
                        return Ok(vec![Value::Nil]);
                    }
                };
                match self.source.read_script(&resolved) {
                    Ok(bytes) => Ok(vec![Value::bytes(&bytes)]),
                    Err(error) => {
                        log::debug!(
                            target: "crysirror_artemis",
                            "e:file(`{resolved}`): {error}; the native body answers nil"
                        );
                        Ok(vec![Value::Nil])
                    }
                }
            }
            "bindSurface" | "bindSurfaceAsync" => {
                // Bodies 0x1c3840 (sync) and 0x1c3970 (async): one string, then
                // surface-manager virtual slots +4 and +8. Both bind here and
                // complete synchronously; the deferred decode is the recorded
                // boundary.
                self.bind_surface(args, &name)?;
                Ok(Vec::new())
            }
            "unbindSurface" => {
                self.unbind_surface(args, &name)?;
                Ok(Vec::new())
            }
            "isLoadingSurface" => {
                // Body 0x1c3ba0 answers a bool from the surface manager
                // (string argument asks that surface, +0x2c; any other
                // argument asks globally, +0x30). Every binding here completes
                // at bind time, so nothing is ever loading.
                Ok(vec![Value::Bool(false)])
            }
            "clearSurfaceLoadQueue" => {
                // Body 0x1c3b90 calls surface-manager slot +0x28 with no
                // argument. No queue exists here (bindings complete at bind
                // time), so this is a no-op.
                Ok(Vec::new())
            }
            "isPush" => Ok(vec![Value::Bool(self.input.buttons_pressed != 0)]),
            "isDecide" => {
                const DECIDE: u64 = buttons::ENTER | buttons::SPACE | buttons::MOUSE_LEFT;
                Ok(vec![Value::Bool(self.input.buttons_pressed & DECIDE != 0)])
            }
            "getMousePoint" => Ok(vec![
                Value::Int(i64::from(self.input.pointer_x)),
                Value::Int(i64::from(self.input.pointer_y)),
            ]),
            "getTouchPoint" => Ok(vec![
                Value::Int(i64::from(self.input.pointer_x)),
                Value::Int(i64::from(self.input.pointer_y)),
            ]),
            "getTouchCount" => {
                let down = self.input.buttons_down & buttons::MOUSE_LEFT != 0;
                Ok(vec![Value::Int(i64::from(down))])
            }
            "setUseMultiTouch" => {
                self.multi_touch = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setUseTouchHold" => {
                self.touch_hold = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setUseGlobalCapture" => {
                self.global_capture = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setFlickSensitivity" => {
                let value = Self::number_arg(args, &name)?;
                ensure!(
                    (0..=1000).contains(&value),
                    "`e:setFlickSensitivity({value})` is outside 0..=1000"
                );
                self.flick_sensitivity = value as u32;
                Ok(Vec::new())
            }
            other => match row {
                Some(_) => bail!(
                    "e:{other} is marked handled in the contract table but has no host \
                     implementation; the contract and the dispatcher disagree"
                ),
                None => bail!(
                    "CLua method `{other}` is registered but has no implementation in this \
                     adapter and no contract row (docs/native-api/artemis.md), so the call fails \
                     instead of returning an invented value"
                ),
            },
        }
    }

    fn require(&mut self, lua: &mut Lua, name: &str) -> Result<Option<Value>> {
        let Some((resolved, bytes)) = self.resolve(name) else {
            return Ok(None);
        };
        let script = script::parse(&resolved, &bytes)?;
        Ok(Some(script.compile_on(lua)?))
    }

    fn print(&mut self, text: &[u8]) {
        log::debug!(
            target: "crysirror_artemis",
            "script print: {}",
            String::from_utf8_lossy(text)
        );
    }
}

fn path_arg(value: &Value, method: &str) -> Result<String> {
    match value.as_bytes() {
        Some(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
        None => bail!(
            "CLua `{method}` takes a path string, not a {} value",
            value.type_name()
        ),
    }
}

/// Attribute values keep their native string form; a number is written the way
/// the native parser receives it, a boolean keeps its Lua text form, and
/// anything else is a named failure because the tag grammar has no such value
/// kind.
///
/// The boolean arm is what `e:enqueueTag` needs at the retail seam:
/// `system/extend/image_sys.lua:91` queues `calllua` with `sys=(p.sys)` and
/// `eq=true`, and the native conversion (`0x1c0760`, walked from the
/// `enqueueTag` body `0x1c06c0`) does not abort on such a value — a non-string
/// value leaves the string branch at `0x1c0c7c` and the table walk continues
/// at `0x1c115b`. Only a successful full conversion reaches the queue push
/// (`0x17ef40`); a failed one logs「tagの引数が不正です」(`0x7e1b98`) and drops
/// the request, so the adapter keeps the tag instead of stopping the boot.
/// The exact bytes the native queue stores for a boolean are not isolated, and
/// the batch-8 negative in `tag boolean attribute` says they need
/// not be: no native body reads the attribute, so its only reader is a Lua
/// handler receiving the tag map as its `p` argument, and the Lua textual form
/// is the one form that keeps the truthiness `sys=true` carries.
fn attr_value(value: &Value) -> Result<Option<Vec<u8>>> {
    Ok(match value {
        Value::Nil => None,
        Value::Str(bytes) => Some(bytes.to_vec()),
        Value::Int(number) => Some(number.to_string().into_bytes()),
        Value::Num(number) => Some(number.to_string().into_bytes()),
        Value::Bool(flag) => Some(if *flag { b"true".to_vec() } else { b"false".to_vec() }),
        other => bail!("tag attribute value {} has no script form", other.type_name()),
    })
}

// ---- census ----------------------------------------------------------------

/// What the shipped scripts exercise, counted by one implementation shared by
/// the example and the tests.
///
/// The scan is lexical on purpose: it reads the same bytes the VM receives and
/// never executes game code. Rules:
///
/// - `e:<name>` immediately followed by `(` or `{` is a `CLua` call. The
///   receiver must be the identifier `e`, so `file:sub(` does not count.
/// - `tags.<name>` preceded by `function` defines a Lua tag; every other
///   occurrence calls one.
/// - a `.ast` table whose first element is a string is a command entry; the
///   string is the command name (`{"bg", file=…}`).
/// - `.iet` and `.asb` are parsed by [`crate::script`] and every tag record
///   contributes its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    /// `.ast`, `.ipt`, `.lua` and `.iet` entries read.
    pub scripts: usize,
    pub by_extension: BTreeMap<String, usize>,
    /// `.asb` containers parsed to their last byte.
    pub asb_parsed: usize,
    pub clua_used: BTreeSet<String>,
    /// The subset called with `(`, which is the rule the 07.1 probe used. The
    /// difference is methods the framework only calls with a table literal
    /// (`e:debugSkip{…}`); both forms are calls, so both register.
    pub clua_paren: BTreeSet<String>,
    pub tags_defined: BTreeSet<String>,
    pub tags_called: BTreeSet<String>,
    pub ast_commands: BTreeMap<String, u64>,
    /// Tag names appearing in `.iet`/`.asb` records.
    pub container_tags: BTreeSet<String>,
}

impl Census {
    pub fn run(source: &dyn ScriptSource) -> Result<Self> {
        let mut names = source.script_names();
        names.sort();
        let mut census = Census::default();
        for name in names {
            let Some(extension) = extension(&name) else {
                continue;
            };
            match extension.as_str() {
                "ast" | "ipt" | "lua" => {
                    let bytes = source.read_script(&name)?;
                    *census.by_extension.entry(extension.clone()).or_insert(0) += 1;
                    census.scripts += 1;
                    scan_lua(&bytes, &extension, &mut census);
                }
                "iet" | "asb" => {
                    let bytes = source.read_script(&name)?;
                    let script = script::parse(&name, &bytes)?;
                    *census.by_extension.entry(extension.clone()).or_insert(0) += 1;
                    if extension == "asb" {
                        census.asb_parsed += 1;
                    } else {
                        census.scripts += 1;
                    }
                    match &script {
                        script::Script::Tags(items) | script::Script::Asb(items) => {
                            for item in items {
                                if let script::ItemKind::Tag { name, .. } = &item.kind {
                                    census.container_tags.insert(name.clone());
                                }
                            }
                        }
                        script::Script::Lua { .. } => {}
                    }
                }
                _ => continue,
            }
        }
        Ok(census)
    }

    /// Used `CLua` names outside the 44-name static table.
    pub fn clua_used_off_static_table(&self) -> Vec<&str> {
        self.clua_used
            .iter()
            .map(String::as_str)
            .filter(|name| host_map::static_method(name).is_none())
            .collect()
    }

    /// Every tag name the corpus exercises, from `.ast` commands and containers.
    pub fn tag_names(&self) -> BTreeSet<&str> {
        self.ast_commands
            .keys()
            .map(String::as_str)
            .chain(self.container_tags.iter().map(String::as_str))
            .collect()
    }

    /// Exercised tag names that are in the native catalogue.
    pub fn native_tags_used(&self) -> Vec<&str> {
        self.tag_names()
            .into_iter()
            .filter(|name| host_map::native_tag(name).is_some())
            .collect()
    }

    /// Exercised tag names that are Lua-side only.
    pub fn lua_tags_used(&self) -> Vec<&str> {
        self.tag_names()
            .into_iter()
            .filter(|name| host_map::native_tag(name).is_none())
            .collect()
    }
}

fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
}

fn scan_lua(bytes: &[u8], extension: &str, census: &mut Census) {
    scan_clua(bytes, &mut census.clua_used, &mut census.clua_paren);
    scan_tags(bytes, census);
    // Only `.ast` files hold the framework's command tables; a `.lua` table
    // whose first element is a string is ordinary data.
    if extension == "ast" {
        scan_ast_commands(bytes, &mut census.ast_commands);
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `e:<name>` followed by `(` or `{`, with the receiver being the identifier
/// `e` (so `file:sub(` is a string method, not a `CLua` call).
fn scan_clua(bytes: &[u8], out: &mut BTreeSet<String>, paren: &mut BTreeSet<String>) {
    let mut at = 0;
    while at + 2 < bytes.len() {
        if bytes[at] == b'e'
            && bytes[at + 1] == b':'
            && (at == 0 || !is_ident(bytes[at - 1]))
            && is_ident_start(bytes[at + 2])
        {
            let mut end = at + 2;
            while end < bytes.len() && is_ident(bytes[end]) {
                end += 1;
            }
            let mut after = end;
            while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
                after += 1;
            }
            if after < bytes.len() && matches!(bytes[after], b'(' | b'{') {
                let name = String::from_utf8_lossy(&bytes[at + 2..end]).into_owned();
                if bytes[after] == b'(' {
                    paren.insert(name.clone());
                }
                out.insert(name);
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// `function tags.<name>` defines, any other `tags.<name>` calls.
fn scan_tags(bytes: &[u8], census: &mut Census) {
    let mut at = 0;
    while at + 5 < bytes.len() {
        if bytes[at..].starts_with(b"tags.")
            && (at == 0 || !matches!(bytes[at - 1], b'.' | b'_') && !bytes[at - 1].is_ascii_alphanumeric())
            && is_ident_start(bytes[at + 5])
        {
            let mut end = at + 5;
            while end < bytes.len() && is_ident(bytes[end]) {
                end += 1;
            }
            let name = String::from_utf8_lossy(&bytes[at + 5..end]).into_owned();
            let mut before = at;
            while before > 0 && matches!(bytes[before - 1], b' ' | b'\t' | b'\r' | b'\n') {
                before -= 1;
            }
            let defines = before >= 8
                && &bytes[before - 8..before] == b"function"
                && (before == 8 || !is_ident(bytes[before - 9]));
            if defines {
                census.tags_defined.insert(name);
            } else {
                census.tags_called.insert(name);
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// `.ast` command entries: a table whose first element is a string.
fn scan_ast_commands(bytes: &[u8], out: &mut BTreeMap<String, u64>) {
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'{' {
            let mut cursor = at + 1;
            while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | b'\r' | b'\n') {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'"' {
                let start = cursor + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end] != b'"' && bytes[end] != b'\n' {
                    end += 1;
                }
                let mut after = end + 1;
                while after < bytes.len() && matches!(bytes[after], b' ' | b'\t' | b'\r' | b'\n') {
                    after += 1;
                }
                let closes = end < bytes.len()
                    && bytes[end] == b'"'
                    && after < bytes.len()
                    && matches!(bytes[after], b',' | b'}');
                if closes {
                    let name = String::from_utf8_lossy(&bytes[start..end]).into_owned();
                    if !name.is_empty() && name.bytes().all(|b| is_ident(b) || b == b'/') {
                        *out.entry(name).or_insert(0) += 1;
                    }
                }
            }
        }
        at += 1;
    }
}
