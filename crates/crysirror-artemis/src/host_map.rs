//! Native API contract inventory for Artemis Rev.3083.
//!
//! The denominator is unknown and is marked as such in
//! `docs/native-api/artemis.md`: `macroadd`/`macrodel` register tags at run
//! time, the game's Lua framework adds its own `tags.*` handlers and luabind
//! builds the `CLua` registry at run time. This table is the static lower bound
//! the executable exposes (146 native tag names, 44 `CLua` bound methods) plus
//! the five `e:<name>` calls the scripts make that the static table does not
//! hold.
//!
//! Every entry carries one [`Route`], which is a decided contract:
//!
//! * [`State::Handled`] — the adapter implements the native semantics and
//!   forwards the capability to a shared service. Attributes outside the
//!   accepted vocabulary fail visibly, so a handled tag cannot silently drop a
//!   native field.
//! * [`State::Unsupported`] — a deliberate refusal with a reason. The call
//!   fails visibly and issues no network, process or platform side effect.
//! * [`State::Open`] — the contract is not established. The call fails
//!   visibly.
//!
//! `OriginalNoop` is not used: no native call in this sample was confirmed to
//! be a no-op.

/// Shared capability a decided contract forwards to, or a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Adapter-local control flow and VM state (`jump`, `calllua`, `e:now`,
    /// `e:var`, `chgmsg`'s container selection); Lua execution goes through
    /// shared `crysirror-lua`.
    Control,
    /// Retained layer state plus shared scene commands: the mounted pack is
    /// published with `mount_asset_provider` and the layer is submitted with
    /// `HostServices::submit`, naming the pack entry as its asset.
    Layer,
    /// The capture family: `begin_canvas_image` / `begin_canvas_region_image`
    /// / `begin_layer_prefix_image` / `begin_layer_prefix_image_over` /
    /// `begin_layer_target_image` / `begin_frame_capture`.
    Capture,
    /// Shared audio: `begin_audio_resource` / `begin_encoded_audio_resource`
    /// to prepare, `audio_playing` / `audio_info` for channel transport, and
    /// `AudioRequest::SetPan` for a live channel's stereo position.
    Audio,
    /// Shared media: `HostServices::media_reader` / `media_request` /
    /// `media_frame` / `media_image` / `media_info` / `media_audio_clock` for
    /// movie playback and frame presentation.
    Media,
    /// Shared text: `font_library` for faces and `text_measurement` for
    /// metrics; the adapter never shapes glyphs itself.
    Text,
    /// Message text: the container's accumulated text (`print`, `ruby`…
    /// `/ruby`) published as a shared `TextRun` through `HostServices::submit`;
    /// the face alias resolves through the shared `font_library` at the shaper.
    MessageText,
    /// `InputFrame` only; the host owns the event loop.
    Input,
    /// One presented frame: the native `flip` swaps buffers, and the host
    /// presents at the step boundary (`VmAdapter::step`), so the adapter only
    /// names that boundary. The native handler (RVA 0x172810) reads no
    /// attribute: it tests the engine's stop flag and calls the renderer's
    /// present, nothing else.
    Present,
    /// Game framework `tags.<name>` handler, run unchanged on the shared Lua
    /// VM. The adapter supplies the dispatch point only.
    LuaSide,
    /// Client Save mount: the native `save` handler's variable store goes to
    /// `ClientStorage` under `Mount::Save` (`SAVEPATH`), never to the game
    /// install, and the native `load` handler reads the same mount back. The
    /// slot container and the two default files are in `crate::save`.
    ClientSave,
    /// Deliberate refusal with the reason carried inline.
    Unsupported(&'static str),
    /// Contract not established: the call fails visibly and the entry is
    /// self-admitted technical debt.
    Open(&'static str),
}

/// Whether an entry is a decided contract or still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Handled,
    Unsupported,
    Open,
}

impl Route {
    pub const fn state(self) -> State {
        match self {
            Route::Control
            | Route::Layer
            | Route::Capture
            | Route::Audio
            | Route::Media
            | Route::Text
            | Route::MessageText
            | Route::Input
            | Route::Present
            | Route::LuaSide
            | Route::ClientSave => State::Handled,
            Route::Unsupported(_) => State::Unsupported,
            Route::Open(_) => State::Open,
        }
    }

    /// Shared capability family this route forwards to. Empty for refusals.
    pub const fn capability(self) -> &'static str {
        match self {
            Route::Control => "adapter control flow over shared crysirror-lua",
            Route::Layer => "mount_asset_provider (pack entries) + HostServices::submit scene commands",
            Route::Capture => "begin_canvas_image / begin_layer_prefix_image / begin_frame_capture family",
            Route::Audio => "begin_audio_resource / begin_encoded_audio_resource + audio_playing / audio_info + SetPan",
            Route::Media => "HostServices::media_reader / media_request / media_frame / media_image / media_info",
            Route::Text => "font_library / text_measurement",
            Route::MessageText => "HostServices::submit (shared TextRun)",
            Route::Input => "InputFrame",
            Route::Present => "host presents one frame at the VmAdapter::step boundary",
            Route::LuaSide => "game framework tags.<name> on shared crysirror-lua",
            Route::ClientSave => "ClientStorage read/write under Mount::Save (native BOW? container)",
            Route::Unsupported(_) | Route::Open(_) => "",
        }
    }

    /// Why a route refuses the call, if it does.
    pub const fn reason(self) -> Option<&'static str> {
        match self {
            Route::Unsupported(reason) | Route::Open(reason) => Some(reason),
            _ => None,
        }
    }
}

/// One name from the static native surface and its contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: &'static str,
    pub route: Route,
}

/// Which static surface a name came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    /// Native tag catalogue, 146 names at `exe` 0x3d7058-0x3d76b3.
    Tag,
    /// `CLua` bound methods: the contiguous 44-name table at 0x3e0308 plus the
    /// five names the scripts call that the table does not hold.
    Method,
    /// `.ast` command vocabulary; these are Lua-side, not native.
    AstCommand,
}

/// One inventory row: the name, its namespace and its contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub namespace: Namespace,
    pub entry: Entry,
}

/// The full contract inventory, built deterministically in table order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    rows: Vec<Row>,
}

impl Inventory {
    pub fn build() -> Self {
        let mut rows = Vec::with_capacity(
            NATIVE_TAGS.len()
                + EXTRA_TAGS.len()
                + CLUA_METHODS.len()
                + OFF_TABLE_METHODS.len()
                + AST_COMMANDS.len(),
        );
        for entry in NATIVE_TAGS.iter().chain(EXTRA_TAGS) {
            rows.push(Row {
                namespace: Namespace::Tag,
                entry: *entry,
            });
        }
        for entry in CLUA_METHODS.iter().chain(OFF_TABLE_METHODS) {
            rows.push(Row {
                namespace: Namespace::Method,
                entry: *entry,
            });
        }
        for entry in AST_COMMANDS {
            rows.push(Row {
                namespace: Namespace::AstCommand,
                entry: *entry,
            });
        }
        Self { rows }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn count(&self, state: State) -> usize {
        self.rows
            .iter()
            .filter(|row| row.entry.route.state() == state)
            .count()
    }

    pub fn find(&self, namespace: Namespace, name: &str) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| row.namespace == namespace && row.entry.name == name)
    }
}

/// Native tag catalogue: 146 names, `exe` 0x3d7058-0x3d76b3.
///
/// `macroadd`/`macrodel` add more names at run time, so this is a lower
/// bound, not the accepted command set.
pub const NATIVE_TAGS: &[Entry] = &[
    Entry { name: "backlog", route: Route::Control },
    // The native `goto` (handler 0x157230) is unreachable from the framework
    // path: every one of its four corpus call sites is a stream command, and
    // `tags.goto` (`system/extend/script.lua:109`) consumes it with an
    // unconditional `1` after running `gotoScript` (`DUAL_PRECEDENCE`). A
    // queued `goto` has no producer in the corpus, so the body stays a refusal
    // rather than an unverified implementation.
    Entry { name: "goto", route: Route::Unsupported("shadowed by the framework's own `tags.goto` (system/extend/script.lua:109 returns 1 unconditionally); the native body 0x157230 is unreachable from the framework path and no corpus site queues `goto`") },
    // The native `tag` (handler 0x157300) splits its command text on `\`
    // (0x3d5ff8) and `,` (0x3d7d60) and resolves the first field in the engine
    // registry (`+0xa70`). The adapter reads that text from `data`/`0` and
    // hands each command to the same queue `e:tag`/`e:enqueueTag` push into
    // (`Machine::enqueue_native_tag`), which is the whole relationship.
    Entry { name: "tag", route: Route::Control },
    Entry { name: "stop", route: Route::Control },
    Entry { name: "jump", route: Route::Control },
    Entry { name: "call", route: Route::Control },
    Entry { name: "return", route: Route::Control },
    Entry { name: "exit", route: Route::Control },
    Entry { name: "calllua", route: Route::Control },
    Entry { name: "callnative", route: Route::Open("native function registry lives in .data and cannot be separated statically") },
    Entry { name: "debug", route: Route::Open("the debug channel sink is not established: handler 0x158430 writes to the native debug console") },
    Entry { name: "debugprint", route: Route::Open("debug channel semantics not established") },
    Entry { name: "debugreload", route: Route::Open("debug channel semantics not established") },
    // Handler 0x1590d0 reads exactly five literals -- `varname` (0x7de?), `textfield`,
    // `textfieldsize`, `message`, `title` -- and builds a native text-field
    // dialog through the window object. The two corpus sites are notifications
    // (`system/init.lua:149`, `system/ui/title.lua:191`) that pass `title` and
    // `message` only. `HostServices` publishes no modal dialog surface, so the
    // refused capability is the dialog itself, not the attribute vocabulary.
    Entry { name: "dialog", route: Route::Unsupported("handler 0x1590d0 builds a modal text-field dialog (attributes `varname`, `textfield`, `textfieldsize`, `message`, `title`); HostServices publishes no modal dialog surface") },
    Entry { name: "caption", route: Route::Control },
    Entry { name: "statusbar", route: Route::Control },
    Entry { name: "openbrowser", route: Route::Unsupported("external browser process") },
    Entry { name: "keyconfig", route: Route::Control },
    Entry { name: "mouse", route: Route::Control },
    Entry { name: "rclick", route: Route::Control },
    // The input-wait family's suppression window (`avoid`, `time` in
    // milliseconds) and its barrier (`unison`): both keep the stream on the
    // frame clock, so they take the shared `InputFrame` boundary rather than a
    // widget model.
    Entry { name: "avoid", route: Route::Input },
    Entry { name: "autosave", route: Route::Control },
    Entry { name: "save", route: Route::ClientSave },
    // The native `load` (handler RVA 0x15aa80) is the manager's read path:
    // the named `BOWS` slot plus `saveg.dat`/`system.dat` back into the
    // variable store, then `onLoad` (0x1ce3d9). The envelope is read; the
    // script-position frames and the container tails are named Open in
    // `native save`.
    Entry { name: "load", route: Route::ClientSave },
    Entry { name: "unison", route: Route::Input },
    // Handler 0x15afe0 (0x50 bytes, `ret 8`) reads no attribute and makes
    // three calls: (1) `[engine+0x74]` is the save manager and
    // `0x1cd3c0(0, 1, "")` is its empty-name + arg2=1 path (0x1cd5df), which
    // rebuilds the save-slot map at `[engine+0xaa0]` without reaching the
    // `onSave` slot at `[engine+0x88]+0x39c8` (0x1cd42a) — a discard, not a
    // write; (2) `0x14dcb0(1)` builds the key `"ini.Boot"` (0x14dd01/0x14dd03)
    // and reads it through 0x527a80; (3) `[engine+0x64]` vtable `+0x1c`
    // (0x15b026) is the variable store (its constructor 0x13eca0 installs
    // 0x7d6b74 and the `var` handler reaches the same cell at 0x17845e), and
    // the slot 0x13f880 erases every record whose key does not begin with `g.`
    // (0x7d8304) or `s.` (0x7d8308) — the temporary `t.` class — so the call
    // is the temporary-variable clear. Only that third call has an adapter
    // substrate: the save family keeps no in-memory slot map here (the
    // manager's table is rebuilt from the Save mount on demand,
    // `native save`) and `Boot` is read once at boot, so the two
    // are named in the handler arm instead of fabricated. The retail sites are
    // the framework's `reset()` wrapper (`system/adv/func.lua:95`, called by
    // `system/adv/system.lua:156` on the quick return to title) and the Android
    // resume routine (`system/first.iet:66`).
    Entry { name: "reset", route: Route::Control },
    // UI widgets live in the same layer tree the rest of the adapter keys by
    // id: `slider` binds a widget record to its layer (`Machine::sliders`) and
    // `uidel` erases the node through the existing `lydel` path.
    Entry { name: "slider", route: Route::Control },
    Entry { name: "uidel", route: Route::Layer },
    Entry { name: "@", route: Route::Input },
    Entry { name: "wait", route: Route::Input },
    // Handler 0x15d3a0 (0x200 bytes) reads `omitblankline` (0x7de4c4) only,
    // compares its value with `"0"` (0x7d7f1c) and calls `[engine+0x10]+0x5c`
    // through vtable +0xd4 with one boolean.
    // Handler 0x15d3a0 (0x200 bytes) reads `omitblankline` (0x7de4c4) only,
    // compares its value with `"0"` (0x7d7f1c) and calls `[engine+0x10]+0x5c`
    // through vtable +0xd4 with one boolean; on the immediate path it also
    // queues itself into the current container's command vector. It is the
    // message-text line break (`改行`, `system/adv/message.lua:166-168`,
    // `system/adv/adv.lua:487-489`), so the destination is the container text
    // the `print` family already publishes. See [`RT_ATTRIBUTES`].
    Entry { name: "rt", route: Route::MessageText },
    Entry { name: "scein", route: Route::Unsupported("PS Vita SCE platform API") },
    Entry { name: "sceout", route: Route::Unsupported("PS Vita SCE platform API") },
    // The default text-style record and the face stack's pop: both write the
    // same per-container sheet `font` writes (`Machine::default_font`,
    // `Machine::font_stacks`).
    Entry { name: "fontdefault", route: Route::Control },
    Entry { name: "fontinit", route: Route::Text },
    Entry { name: "/font", route: Route::Control },
    Entry { name: "scetween", route: Route::Control },
    Entry { name: "prohibit", route: Route::Control },
    Entry { name: "indent", route: Route::Control },
    Entry { name: "wordparts", route: Route::Control },
    Entry { name: "ruby", route: Route::MessageText },
    Entry { name: "/ruby", route: Route::MessageText },
    // Inline link spans on the current message container's text; the enable
    // switch is adapter state consulted when the text surface reports a span
    // hit (`Machine::links`, `Machine::links_enabled`).
    Entry { name: "link", route: Route::Control },
    Entry { name: "/link", route: Route::Control },
    Entry { name: "linkreset", route: Route::Control },
    Entry { name: "linkenable", route: Route::Control },
    Entry { name: "linkdisable", route: Route::Control },
    Entry { name: "chgmsg", route: Route::Control },
    Entry { name: "/chgmsg", route: Route::Control },
    // The backlog draw layer binding; the native record is the layer node the
    // backlog surface publishes into (`Machine::backlog_layer`).
    Entry { name: "backloglayer", route: Route::Control },
    Entry { name: "writebacklog", route: Route::Control },
    // The pointer-glyph record (handler RVA 0x164000): seven literals
    // (`layer`/`left`/`top`/`rplayer`/`rpleft`/`rptop`/`homing`) written to
    // one per-container record; the handler draws nothing itself, so the
    // route is adapter state (`vm::GlyphRecord`).
    Entry { name: "glyph", route: Route::Control },
    Entry { name: "ime", route: Route::Open("IME session binding not established") },
    Entry { name: "automode", route: Route::Control },
    Entry { name: "alreadyread", route: Route::Control },
    Entry { name: "hide", route: Route::Control },
    Entry { name: "exec", route: Route::Control },
    Entry { name: "lyc", route: Route::Layer },
    Entry { name: "lydel", route: Route::Layer },
    // Handler 0x168000 reads `id` (0x7de38c) and `to` (0x7dea64), resolves the
    // id through the layer-tree walk (vtable +0xa0, the same walk `lyprop`
    // uses) and logs a miss through 0x3dea68; it then inserts the resolved node
    // under `to` through vtable +0xb4 (0x1681fc) — the same insert `lyc` uses —
    // so the tree gains a second key aliasing one node rather than rewriting
    // it. The adapter resolves every layer lookup through the alias
    // (`Machine::node_key`) so the two keys keep one sheet and one handle; how
    // the native erase treats an aliased entry is unestablished and named on
    // `lydel`. The only corpus site is commented out
    // (`system/extend/image_sys.lua:63`), so no retail run reaches it.
    Entry { name: "lyrename", route: Route::Layer },
    Entry { name: "lyprop", route: Route::Layer },
    Entry { name: "lyshader", route: Route::Unsupported("D3DX9 custom shader profile has no shared shader path") },
    // The layer form of the `seton*` family: registers a Lua handler name per
    // layer event. `csvbtn3` writes one per button layer before the title
    // screen parks on `[stop]`, so the registrations have to survive the
    // queue drain that now runs before the stream advances.
    Entry { name: "lyevent", route: Route::Control },
    // Handler 0x16b940 (0x150 bytes) reads `id` only, resolves the node through
    // the tree walk (vtable `+0xa0`) and calls the node's own `+0x88` method;
    // both corpus sites are commented out (`system/adv/button.lua:496,590`).
    Entry { name: "lydrag", route: Route::Unsupported("handler 0x16b940 resolves `id` and calls the node method at vtable +0x88 (the native editor's drag handle); the adapter has no pointer-drag editor surface, and both corpus sites are commented out") },
    // Handler 0x16ba90 (0x310 bytes) reads `id` itself and hands the whole tag
    // map to the node's vtable `+0x110` method; the caller's `mode`
    // (`add`/`multiply`/`negative`) and `color` are that method's own keys
    // (`system/adv/image.lua:284-286`). The shared scene publishes a sprite
    // with one multiply tint, so no compositing mode has a destination.
    Entry { name: "lyedit", route: Route::Unsupported("handler 0x16ba90 reads `id` and hands the tag map to the node method at vtable +0x110, which consumes `mode` (add/multiply/negative) and `color`; the shared sprite carries one multiply tint, so no blend-mode or layer-colour destination exists") },
    Entry { name: "lysave", route: Route::Capture },
    // The tween pair: `lytween` starts one record on the layer and
    // `lytweendel` removes the records of one id (handlers 0x16c600 and
    // 0x16eb50). An animation writes the same property sheet `lyprop` writes
    // (the completion synthesises a `lyprop`, literal at 0x16e969), so the
    // route is the retained-layer one; the six animated property names and the
    // two modelled curves are in `vm::Tween`.
    Entry { name: "lytween", route: Route::Layer },
    Entry { name: "lytweendel", route: Route::Layer },
    // Handler 0x16f140 (0xc0 bytes) reads no attribute: when `[engine+0x3608]`
    // is null it allocates a 0x18-byte record with vtable 0x7d734c and an empty
    // self-linked list sentinel at `+4`, then stores it. The cell is the tween
    // set: `lytween` branches on it twice (0x16de96 and 0x16e629 both skip the
    // node's own start call and join the set instead), and `/tweenset`
    // (0x16f200) destroys it and clears the cell. The pair is how the framework
    // runs several tweens on one property together
    // (`system/extend/image_fg.lua:296-300`, `system/adv/image.lua:522-545`).
    Entry { name: "tweenset", route: Route::Control },
    // Handler 0x16f200: with `[engine+0x3608]` clear it returns at 0x16f238;
    // otherwise it destroys the record (0x1356c0), clears the cell (0x16f243)
    // and walks the id list at `[engine+0x360c]`.
    Entry { name: "/tweenset", route: Route::Control },
    // The animation pair. `anime` (RVA 0x16f560) builds one frame timeline per
    // id and submits nothing, so its state is adapter-side
    // ([`ANIME_HANDLER`]). `animedel` is registered on the *same* body as
    // `lydel` (`mov edx, 0x567e80` at 0x14b0d7; `lydel` registers 0x167e80 at
    // 0x14ab88), i.e. the layer-tree deleter, so its route is the layer one.
    Entry { name: "anime", route: Route::Control },
    Entry { name: "animedel", route: Route::Layer },
    Entry { name: "setonclick", route: Route::Control },
    Entry { name: "delonclick", route: Route::Control },
    Entry { name: "setonrollover", route: Route::Control },
    Entry { name: "delonrollover", route: Route::Control },
    Entry { name: "setonrollout", route: Route::Control },
    Entry { name: "delonrollout", route: Route::Control },
    Entry { name: "setondragin", route: Route::Control },
    Entry { name: "delondragin", route: Route::Control },
    Entry { name: "setondrag", route: Route::Control },
    Entry { name: "delondrag", route: Route::Control },
    Entry { name: "setondragout", route: Route::Control },
    Entry { name: "delondragout", route: Route::Control },
    Entry { name: "setonpush", route: Route::Control },
    Entry { name: "delonpush", route: Route::Control },
    Entry { name: "setonautomodein", route: Route::Control },
    Entry { name: "delonautomodein", route: Route::Control },
    Entry { name: "setonautomodeout", route: Route::Control },
    Entry { name: "delonautomodeout", route: Route::Control },
    Entry { name: "setoncommandskipin", route: Route::Control },
    Entry { name: "deloncommandskipin", route: Route::Control },
    Entry { name: "setoncommandskipout", route: Route::Control },
    Entry { name: "deloncommandskipout", route: Route::Control },
    Entry { name: "setoncontrolskipin", route: Route::Control },
    Entry { name: "deloncontrolskipin", route: Route::Control },
    Entry { name: "setoncontrolskipout", route: Route::Control },
    Entry { name: "deloncontrolskipout", route: Route::Control },
    Entry { name: "setonhidein", route: Route::Control },
    Entry { name: "delonhidein", route: Route::Control },
    Entry { name: "setonhideout", route: Route::Control },
    Entry { name: "delonhideout", route: Route::Control },
    Entry { name: "setonbacklogin", route: Route::Control },
    Entry { name: "delonbacklogin", route: Route::Control },
    Entry { name: "setonbacklogout", route: Route::Control },
    Entry { name: "delonbacklogout", route: Route::Control },
    Entry { name: "setonwindowbutton", route: Route::Control },
    Entry { name: "delonwindowbutton", route: Route::Control },
    Entry { name: "setondirchg", route: Route::Control },
    Entry { name: "delondirchg", route: Route::Control },
    Entry { name: "setonvideofinish", route: Route::Control },
    Entry { name: "delonvideofinish", route: Route::Control },
    Entry { name: "setonsoundfinish", route: Route::Control },
    Entry { name: "delonsoundfinish", route: Route::Control },
    Entry { name: "flip", route: Route::Present },
    Entry { name: "trans", route: Route::Control },
    Entry { name: "takess", route: Route::Capture },
    Entry { name: "savess", route: Route::Capture },
    Entry { name: "splay", route: Route::Audio },
    Entry { name: "sfadein", route: Route::Audio },
    Entry { name: "sfadeout", route: Route::Audio },
    Entry { name: "sstop", route: Route::Audio },
    Entry { name: "sxfade", route: Route::Audio },
    Entry { name: "sfade", route: Route::Audio },
    Entry { name: "span", route: Route::Audio },
    Entry { name: "seplay", route: Route::Audio },
    Entry { name: "sefadein", route: Route::Audio },
    Entry { name: "sefadeout", route: Route::Audio },
    Entry { name: "sestop", route: Route::Audio },
    Entry { name: "sefade", route: Route::Audio },
    Entry { name: "sepan", route: Route::Audio },
    Entry { name: "voice", route: Route::Audio },
    Entry { name: "/voice", route: Route::Audio },
    Entry { name: "video", route: Route::Media },
    Entry { name: "vibrate", route: Route::Unsupported("device vibration outside the host contract") },
    Entry { name: "if", route: Route::Control },
    Entry { name: "elseif", route: Route::Control },
    // The script loop: a counted seek back to a label, kept per frame+label
    // (`Machine::loop_counts`).
    Entry { name: "loop", route: Route::Control },
    // Handler 0x17d550 (0x690 bytes) dispatches on `command`: `copy` reads
    // `src`/`dst`, `delete` reads `target`, and a third arm clears a cache.
    // The two corpus sites are `delete` (`system/adv/fileio.lua:91,276`).
    // Writing or deleting under the game install is outside the service
    // contract -- the adapter's only write authority is `ClientStorage`.
    Entry { name: "file", route: Route::Unsupported("handler 0x17d550 dispatches on `command`: `copy` (`src`, `dst`), `delete` (`target`), cache clear; the corpus uses `delete` only (system/adv/fileio.lua:91,276), and deleting under the game install is outside the service contract -- ClientStorage is the only write authority") },
    Entry { name: "httpget", route: Route::Unsupported("network request") },
    Entry { name: "httppost", route: Route::Unsupported("network request") },
    Entry { name: "purchase", route: Route::Unsupported("storefront platform service") },
    Entry { name: "trophy", route: Route::Unsupported("trophy platform service") },
    // The dynamic tag table: `macroadd` registers a name that expands to a
    // label target, `macrodel` removes it (`Machine::macros`).
    Entry { name: "macroadd", route: Route::Control },
    Entry { name: "macrodel", route: Route::Control },
    Entry { name: "EXIT", route: Route::Control },
];

/// Native tags the engine registers outside the contiguous 146-name table.
///
/// The constructor (RVA 0x148a70) registers the 146 table names and six more by
/// literal: `lua` → 0xb7ee0 (the shared platform stub), `print` → 0x15ccb0,
/// `rp` → 0x15d5a0, `font` → 0x15dca0, `skip` → 0x165a20, `var` → 0x178380.
/// Five are issued by the shipped framework — `var`/`skip` through the
/// `system=` channel (`system/init.lua:79-85,498`) and `rp`/`print`/`font`
/// through `tag{"…"}` calls in `system/adv`/`system/ui` — so the accepted
/// command set is 152 names, not 146; the contiguous table is only its
/// largest contiguous run. Only `lua` keeps no row: nothing issues it as a
/// tag (the `.iet` `[lua]` block is parser-level).
pub const EXTRA_TAGS: &[Entry] = &[
    Entry { name: "var", route: Route::Control },
    Entry { name: "skip", route: Route::Control },
    Entry { name: "rp", route: Route::Control },
    Entry { name: "print", route: Route::MessageText },
    Entry { name: "font", route: Route::Control },
];

/// The native `var` handler (RVA 0x178380); every unresolved `system=` query
/// names it so the contract gap is locatable in the executable.
pub const VAR_HANDLER: u32 = 0x178380;

/// The native `wait` handler (RVA 0x15c480).
///
/// The handler reads exactly five attribute literals: `input` (0x7de428),
/// `se` (0x7de430), `time` (0x7de434), `video` (0x7d8a44) and `scenario`
/// (0x7de43c); the `@` click wait is the sibling handler 0x15c320. Each
/// predicate engages one engine cell and the tail writes the script status
/// through the writer 0x1558a0: `1` when `input=1` (the click-wait status),
/// else `4`. The per-frame tick (0x1507d4) clears the status once the
/// predicate holds, and `e:getScriptWaitReason` (body 0x1c1830) reports the
/// engaged cells as `time` (the deadline [engine+0xacc]), `textTween`
/// ([engine+0xad1]), `textClearTween` ([engine+0xad2]), `sound` (the `se`
/// name at [engine+0xad4]) and `video` (the name at [engine+0xaf4]).
pub const WAIT_HANDLER: u32 = 0x15c480;

/// Attributes the native `wait` handler reads.
///
/// The five literals above; `input=2` gates on engine bytes
/// [engine+0x24..0x26] and the debug-skip cell [engine+0x33d0] and is not
/// established. A queued command's `eq` is the Lua `tag()` helper's queue
/// selector (`system/adv/func.lua:4-9` routes `p.eq` to `e:enqueueTag`), so
/// the queue seam exempts it for every queued tag (`Tag::only`) instead of
/// listing it here.
///
/// `func` and `function` are transport from the `ex` command path, not
/// fields of the handler. The retail prologue queues
/// `{"ex", func="wait", time=500}` (`script/00_pro.ast`); `scriptMainloop`
/// rewrites that table to `calllua function="tags.ex"` keeping `func`
/// (`system/adv/mainloop.lua:186-190`), `calllua` hands the attribute map
/// over as the function's table (0x158080), and `tags.ex`'s `wait` branch
/// passes the same table to `eqwait` (`system/extend/script.lua:80-102`);
/// `wait()` rewrites element 1 in place and leaves `func`/`function` on it
/// (`system/adv/func.lua:448-456`). The handler looks up the five literals
/// only, so the two keys ride through like the `seton*` dispatcher fields.
pub const WAIT_ATTRIBUTES: &[&str] = &[
    "func",
    "function",
    "input",
    "se",
    "time",
    "video",
    "scenario",
];

/// The native `rt` handler (RVA 0x15d3a0, 0x200 bytes).
///
/// It is the message-text line break (`改行`): `system/adv/message.lua:166-168`
/// wraps it as `rt2()` with `omitblankline="1"`, and `system/adv/adv.lua:487-489`
/// prints a line and then breaks it. The body reads one literal,
/// `omitblankline` (0x7de4c4), compares its text with `"0"` (0x4aa770 against
/// 0x7d7f1c) and negates the answer (0x15d457), then calls
/// `[engine+0x10]+0x5c` through vtable `+0xd4` with that boolean. On the
/// immediate path (the dispatcher's second argument is zero, 0x15d4fb) it also
/// appends a 0x40-byte copy of its own tag (vtable 0x7d7148) to the current
/// container's command vector `[[engine+0x74]+4][[engine+0x3450]]`.
pub const RT_HANDLER: u32 = 0x15d3a0;

/// The `rt` attribute vocabulary (handler RVA 0x15d3a0).
pub const RT_ATTRIBUTES: &[&str] = &["omitblankline"];

/// The native `trans` handler (RVA 0x172830).
///
/// The body reads `type` first (0x7de37c) and branches on `"0"` (0x7d7f1c,
/// instant), `"1"` (0x7d7f18, alpha fade) and `"2"` (0x7de378, rule sheet);
/// the fade form reads `time` (0x7de434), the rule form reads `rule`
/// (0x7dec68), `vague` (0x7ded0c) and `time`, and both timed forms read
/// `input` (0x7de428) last.
pub const TRANS_HANDLER: u32 = 0x172830;

/// The `trans` attribute vocabulary (handler RVA 0x172830).
///
/// The handler looks up `type` (0x7de37c) first, then `time` (0x7de434) on the
/// fade form, `rule` (0x7dec68) and `vague` (0x7ded0c) on the rule form, and
/// `input` (0x7de428) last. No other name has a literal in the body. The
/// queued command's `eq` is exempted at the queue seam for every tag
/// (`Tag::only`), the same shape `system/extend/image_sys.lua:85` enqueues.
pub const TRANS_ATTRIBUTES: &[&str] = &["type", "time", "rule", "vague", "input"];

/// The `video` attribute vocabulary (`exe` 0x3d7644).
///
/// `file` names the video clip (supporting magic path prefixes and `.ogv`/`.mp4`/
/// `.mpg`/`.avi` candidates); `skip` and `input` control click/key skipping
/// (`"0"` disables skipping, `"2"` debug-skip gate is rejected), `loop` selects
/// looping (`"1"` loops, absent or `"0"` plays once), `gain` is 0..=1000
/// per-mille audio gain (default 1000) and `audio` toggles the embedded audio
/// track (`"0"` disables it). `id` is the layer-node id the clip plays on:
/// `system/media/movie.lua` `movie_play` passes `id=2` for the ogv path and
/// `ogv_play` (`system/extend/image_bg.lua:121`, the `bg … movie="1"` path)
/// passes the background's `.m.a` node id, so a clip with `id` is layer-bound
/// and non-blocking while a clip without `id` is the full-screen cutscene.
pub const VIDEO_ATTRIBUTES: &[&str] = &["id", "file", "skip", "loop", "gain", "audio", "input"];

/// The native `splay` handler (RVA 0x173bd0).
///
/// The constructor pair is `push 0x7d89c0` (`"splay"`, 0x14c370) and
/// `mov edx, 0x573bd0` (0x14c39a). The body reads `loop` (0x7d8a60) and
/// compares its text with `"0"` (0x7d7f1c), `buffer` (0x7d5470), `file`
/// (0x7d8a68), `gain` (0x7ded60), `pan` (0x7ded68) and `time` (0x7de434);
/// the Shift-JIS "file not found or unsupported" literal sits at 0x7dea24.
pub const SPLAY_HANDLER: u32 = 0x173bd0;

/// The `splay` attribute vocabulary (handler RVA 0x173bd0).
pub const SPLAY_ATTRIBUTES: &[&str] = &["file", "loop", "gain", "pan", "buffer", "time"];

/// The native `seplay` handler (RVA 0x175280).
///
/// `voice` (RVA 0x176de0) delegates to it (0x576e17) with the same tag map, so
/// both names carry this vocabulary. The body reads `loop` (0x7d8a60) against
/// `"0"` (0x7d7f1c), `buffer` (0x7d5470), `file` (0x7d8a68), `gain`
/// (0x7ded60), `id` (0x7de38c) and `skippable` (0x7ded6c). No `pan` and no
/// `time` literal exists in the body, so `time` is wrapper transport.
pub const SEPLAY_HANDLER: u32 = 0x175280;

/// The `seplay`/`voice` attribute vocabulary (handler RVA 0x175280).
///
/// `id` and `skippable` are read by the handler but have no shared
/// counterpart (the shared mixer has no id-keyed SE registry and no
/// skip-time gate). They are still native fields, so they are accepted and
/// recorded (`play_audio`) instead of failing by name: the framework's own SE
/// path sends them — every `lyevent` rollover runs `se_active()`
/// (`system/ui/button.lua:202`), whose `seplay` carries `id="901"`
/// (`csv_android.tbl`, `sysse` rows) — so rejecting them makes every button
/// hover a hard error. Mapping them into the shared mixer stays
/// `audio record`.
pub const SEPLAY_ATTRIBUTES: &[&str] =
    &["file", "loop", "gain", "buffer", "time", "id", "skippable"];

/// The native `span` handler (RVA 0x174f30).
///
/// The constructor pair is `push 0x7d89f4` (`"span"`, 0x14c5d4) and
/// `mov edx, 0x574f30` (0x14c5f5). The body reads `time` (0x7de434) and
/// `pan` (0x7ded68) and applies both to the handle the last `splay` stored at
/// `[engine+0x3958]` through 0x53d210.
pub const SPAN_HANDLER: u32 = 0x174f30;

/// The `span` attribute vocabulary (handler RVA 0x174f30).
pub const SPAN_ATTRIBUTES: &[&str] = &["pan", "time"];

/// The native `sstop` handler (RVA 0x174320).
///
/// The constructor pair is `push 0x7d89dc` (`"sstop"`, 0x14c4a2) and
/// `mov edx, 0x574320` (0x14c4c3). The body reads `time` (0x7de434) through
/// the presence test `splay` uses (0x17437b), parses it with `atoi`
/// (0x1743c1 → 0x6cbcef) and hands it to 0x53cbb0 with the BGM handle at
/// `[engine+0x3958]`; no other attribute literal exists in the body.
pub const SSTOP_HANDLER: u32 = 0x174320;

/// The `sstop` attribute vocabulary (handler RVA 0x174320).
///
/// The retail writer is `bgm_stop` (`system/media/bgm.lua:55-67`):
/// `e:tag{"sstop", time=(time)}`, and the deferred
/// `e:enqueueTag{"sstop", time="0"}` once its wait passes.
pub const SSTOP_ATTRIBUTES: &[&str] = &["time"];

/// The native `sestop` handler (RVA 0x175fb0).
///
/// The constructor pair is `push 0x7d8a1c` (`"sestop"`, 0x14c76c) and
/// `mov edx, 0x575fb0` (0x14c78d). The body resolves `id` (0x7de38c) in two
/// SE registries — `[engine+0x3968]` through 0x52bd10 (0x176025) and, when
/// that misses, `[[engine+0x74]+0x3c]` through 0x57e250 (0x176266) — and then
/// reads `time` (0x7de434) as the fade. The retail writer is
/// `system/ui.asb` `game_start`, item 235: `sestop id="901" time="1500"`.
pub const SESTOP_HANDLER: u32 = 0x175fb0;

/// The `sestop` attribute vocabulary (handler RVA 0x175fb0).
///
/// `id` has no shared counterpart: the shared mixer has one SFX channel and no
/// id-keyed SE registry, so the value is recorded and the stop targets the
/// channel.
pub const SESTOP_ATTRIBUTES: &[&str] = &["id", "time"];

/// The native `sxfade` handler (RVA 0x174490).
///
/// The constructor pair is `push 0x7d89e4` (`"sxfade"`, 0x14c508) and
/// `mov edx, 0x574490` (0x14c529). The body reads `loop` (0x7d8a60) against
/// `"0"` (0x7d7f1c), `buffer` (0x7d5470), `file` (0x7d8a68), `time` (0x7de434),
/// `gain` (0x7ded60) and `pan` (0x7ded68) — the `splay` vocabulary plus the
/// cross-fade. The retail writer picks it over `splay` only while another BGM
/// is live (`system/media/bgm.lua:36-38`: `local cf = scr.bgm and scr.bgm.file`
/// → `sxfade` instead of `splay`), which is why the file and the fade ride the
/// same tag.
pub const SXFADE_HANDLER: u32 = 0x174490;

/// The `sxfade` attribute vocabulary (handler RVA 0x174490).
pub const SXFADE_ATTRIBUTES: &[&str] = &["file", "loop", "buffer", "time", "gain", "pan"];

/// The native `sfadein` body: the body RVA 0x174490.
///
/// No constructor pair is isolated for this name on its own. The RVA is the one
/// `docs/native-api/artemis.md` (Sound records) and this crate's
/// `audio record` record give for `sfadein` — "carries the full
/// `splay` record" — and it is the body [`SXFADE_HANDLER`] registers under
/// `sxfade`. Two names on one body is why the fade-in and the cross-fade keep
/// the same vocabulary.
pub const SFADEIN_HANDLER: u32 = SXFADE_HANDLER;

/// The `sfadein` attribute vocabulary (handler RVA 0x174490).
///
/// The six fields are the `splay` record, so a `file` makes the tag that play
/// with `time` as its fade. Without `file` there is nothing to start and the
/// tag names the live handle instead, which is `sfade`'s pair ([`SFADE_ATTRIBUTES`]);
/// the adapter narrows to that pair in `Machine::fade_in_audio` rather than
/// letting play-only keys pass unread.
pub const SFADEIN_ATTRIBUTES: &[&str] = &["file", "loop", "buffer", "time", "gain", "pan"];

/// The `sfadeout` attribute vocabulary.
///
/// No body is isolated for this name, so the adapter takes the record the stop
/// family established: `time` is the millisecond ramp the stop call 0x53cbb0
/// takes ([`SSTOP_ATTRIBUTES`], handler 0x174320). A fade-out is that ramp
/// toward silence followed by the stop, which the shared mixer expresses as one
/// `AudioRequest::Stop { fade_ms }`. The unread fade curve stays
/// `audio record`.
pub const SFADEOUT_ATTRIBUTES: &[&str] = &["time"];

/// The native `sfade` handler (RVA 0x174be0).
///
/// The constructor pair is `push 0x7d89ec` (`"sfade"`, 0x14c56e) and
/// `mov edx, 0x574be0` (0x14c58f). The body reads exactly two literals —
/// `time` (0x7de434, 0x174c24) and `gain` (0x7ded60, 0x174ca5) — and hands them
/// to the BGM handle at `[engine+0x3958]`; the body ends at 0x174f0a, before
/// `span` (0x174f30), so `pan` and `loop` are *not* its fields. The retail
/// writer is `bgm_fade` (`system/media/bgm.lua:76-86`): `e:tag{"sfade",
/// time=(time), gain=(gain)}` with `gain = sound_gain(param.vol or 100)`.
pub const SFADE_HANDLER: u32 = 0x174be0;

/// The `sfade` attribute vocabulary (handler RVA 0x174be0).
pub const SFADE_ATTRIBUTES: &[&str] = &["time", "gain"];

/// The native `sefade` handler (RVA 0x176360).
///
/// The constructor pair is `push 0x7d8a24` (`"sefade"`, 0x14c7d2) and
/// `mov edx, 0x576360` (0x14c7f3). The body resolves `id` (0x7de38c) in the SE
/// registries and reads `time` (0x7de434) and `gain` (0x7ded60); its last
/// return is at 0x176873, before `sepan` (0x1768a0). The retail writers send
/// both keys (`system/media/se.lua:68`, `sound.lua:151`, `voice.lua:58`).
pub const SEFADE_HANDLER: u32 = 0x176360;

/// The `sefade` attribute vocabulary (handler RVA 0x176360).
pub const SEFADE_ATTRIBUTES: &[&str] = &["id", "time", "gain"];

/// The `sefadein` attribute vocabulary.
///
/// Same two-form record as [`SFADEIN_ATTRIBUTES`]: with `file` the tag is the
/// `seplay` record ([`SEPLAY_ATTRIBUTES`], handler 0x175280 — `loop`, `buffer`,
/// `file`, `gain`, `id`, `skippable`, plus the wrapper's `time`), and without
/// `file` it is [`SEFADE_ATTRIBUTES`]: the SE registry key `id` and the ramp
/// `time`/`gain` on the live voice.
pub const SEFADEIN_ATTRIBUTES: &[&str] = SEPLAY_ATTRIBUTES;

/// The `sefadeout` attribute vocabulary.
///
/// The SE half of [`SFADEOUT_ATTRIBUTES`]: `id` is the registry key every SE
/// record carries (the handler would resolve it, as `sestop`/`sefade` do) and
/// `time` is the ramp. The shared mixer has one SFX channel and no id-keyed
/// registry, so `id` is recorded and the stop targets the channel.
pub const SEFADEOUT_ATTRIBUTES: &[&str] = &["id", "time"];

/// The native `sepan` handler (RVA 0x1768a0).
///
/// The constructor pair is `push 0x7d8a2c` (`"sepan"`, 0x14c838) and
/// `mov edx, 0x5768a0` (0x14c859). The body reads `id` (0x7de38c), `time`
/// (0x7de434) and `pan` (0x7ded68) and applies the pan to the SE record it
/// resolved; it ends at 0x176eb0, before `/voice` (0x176ec0). The retail writer
/// is `system/media/se.lua:78` (`sepan id= pan= time=`).
pub const SEPAN_HANDLER: u32 = 0x1768a0;

/// The `sepan` attribute vocabulary (handler RVA 0x1768a0).
pub const SEPAN_ATTRIBUTES: &[&str] = &["id", "time", "pan"];

/// The native `calllua` handler (RVA 0x158080).
///
/// The constructor pair is `push 0x7d8494` (`"calllua"`, 0x1495f8) and
/// `mov edx, 0x558080` (0x149616), between `lua` and `callnative`.
pub const CALLLUA_HANDLER: u32 = 0x158080;

/// The `calllua` attribute vocabulary (handler RVA 0x158080).
///
/// The body builds one literal, `function` (0x7de284, `push 8` at 0x5580b5),
/// and looks it up in the tag's map at `[tag+0x1c]` (0x5580e3). The same map
/// is what the Lua call hands the function as its table argument: the helper
/// (0x5bc7a0) reads `[engine+0x7c]+0x1c` (0x5bcfb1) and sets each entry into
/// the call's table (0x5c5e20 at 0x5bd050). Every other key is the caller's
/// own parameter, never a native field, and two retail writers ship their
/// caller's map through this tag:
///
/// * the queued `trans_clear` enqueue passes `wait`/`skip`/`sys`
///   (`system/extend/image_sys.lua:91`), which that function reads as
///   `p.wait`/`p.skip`/`p.sys` (`...:97-102`);
/// * the key path's `callfunc` passes `key`/`name`/`group`/`btn`
///   (`system/adv/keyconfig.lua:143-145`), and `call_lua` re-dispatches the
///   *same* table with `function` replaced (`system/adv/system.lua:221-226`),
///   so the click's route (`btn_click` → `title_click`) carries all four.
///
/// The title's `uitrans` carries `adv` through the same path: `ui.asb` item
/// 2818 (`title1_next2`) is `uitrans adv="MWOFF"`, and the scenario executor
/// folds the command's own parameter table into the `calllua` tag, so the
/// attribute reaches this vocabulary as a caller key. Retail `ui.asb`
/// (`label 'info_loop', item 835`) likewise dispatches `calllua` with
/// `label="info_exit"` when exiting the info screen.
///
/// The tween completion is a third writer: `sback_view`
/// (`system/ui/sceneback.lua:162`) tags `no=(no)` beside
/// `handler="calllua"`/`["function"]="sback_delay"`, the native completion
/// dispatches the captured map under the `handler` name (`lytween` handler
/// 0x7de208 lookup at 0x555f7b), and `sback_delay(e, p)` reads `tn(p.no)`
/// (`...:169-176`).
///
/// The queue selector `eq` rides along for every tag (`Tag::only`). No other
/// name has a literal in the body and no other retail writer is established, so
/// an unlisted key still fails by name.
pub const CALLLUA_ATTRIBUTES: &[&str] = &[
    "function", "handler", "sys", "wait", "skip", "key", "name", "group", "btn", "adv", "ui",
    "label", "no",
];

/// The prefix the scenario executor gives the function it re-dispatches.
///
/// `scriptMainloop` (`system/adv/mainloop.lua:170-191`) takes one AST command
/// `v` and, when the framework defines `tags[v[1]]` (`:186`), copies it,
/// writes `["function"] = "tags."..p[1]` and `p[1] = "calllua"` into the copy
/// (`:188-189`), and dispatches that (`:190`). The tag map is therefore the
/// command's own parameter table: `script/dayjump.ast:4`
/// `{"ex",func="autosave"}` arrives as
/// `calllua function="tags.ex" func="autosave"`, and
/// `script/mapmove.ast:17` `{"select",name="map",mw=…,mode="ex",func="map"}`
/// keeps four caller keys. None of them is a native field (the handler reads
/// only `function`, [`CALLLUA_ATTRIBUTES`]), and the command set is the game's
/// own script vocabulary, so the keys of a `tags.*` dispatch are transport by
/// construction while any other `calllua` keeps the closed list. The dotted
/// name itself is a table path, not a global key: see `Machine::lua_function`.
pub const AST_DISPATCH_PREFIX: &str = "tags.";

/// Attributes the native `savess` handler reads (RVA 0x173370).
///
/// The body builds three attribute literals: `width` (file 0x3d6c14),
/// `height` (0x3d6c1c) and `file` (0x3d7668, the string built at 0x1736b2 and
/// read from the tag map at 0x1736dc, inside the same body — its single
/// epilogue is `ret 8` at 0x173b8a). `width`/`height` name the captured frame
/// rectangle; what the body does with the name is not established beyond the
/// read. The framework's two writers pass the save-slot name beside the
/// rectangle (`system/adv/fsave.lua:120-122`, `system/ui/save.lua:613`), so a
/// closed list that excluded `file` would refuse a tag the retail build
/// queues.
pub const SAVESS_ATTRIBUTES: &[&str] = &["width", "height", "file"];

/// The native `save` handler (RVA 0x15a800).
///
/// The constructor registers it beside the name literal at file 0x3d7120
/// (`push 0x7d8520` at 0x149b3b, `mov edx, 0x55a800` at 0x149b5c), after
/// `autosave` (0x15a5d0) and before `load` (0x15aa80). The body reads exactly
/// one attribute literal, `file` (0x7d8a68), copies the value (or an empty
/// name) into a stack string and calls the variable manager's save entry
/// (RVA 0x1cd3c0) with two `1` flags. The manager writes the named file as
/// `BOWS`, then `saveg.dat` as `BOWG` and `system.dat` as `BOWX` below
/// `SaveDataPath` (path names resolved from `GameDataPath`/`SaveDataPath`
/// literals at 0x7d63ec/0x7d6414 inside the container writer RVA 0x1cd8a0).
pub const SAVE_HANDLER: u32 = 0x15a800;

/// Attributes the native `save` handler reads.
///
/// `file` is the only literal the body looks up. `eq` is not a native field:
/// it is the Lua `tag()` helper's queue selector (`system/adv/func.lua:4-7`),
/// exempted for every tag at the queue seam (`Tag::only`).
pub const SAVE_ATTRIBUTES: &[&str] = &["file"];

/// The native `chgmsg` handler (RVA 0x162590, absolute 0x562590).
///
/// The constructor registers it beside the name literal at file 0x3d7200
/// (`mov edx, 0x562590` at RVA 0x14a67b, before the pair is built at
/// 0x5882f0 and inserted at 0x588300); `/chgmsg` is the literal at 0x3d7208
/// with RVA 0x162ba0 (`CHGMSG_END_HANDLER`). The handler reads exactly three
/// attribute literals: `stack` (file 0x3de4ec), `id` (0x3de38c) and `layered`
/// (0x3de820). It pushes the previous container id onto the engine's string
/// stack unless `stack="0"` (exact compare with file 0x3d7f1c), then selects
/// the container record for `id`, calls the per-layer draw-mode helper
/// `0x5dca30` (`layered="0"` → mode -1, other values → mode +1, absent →
/// mode 0, leave), and publishes the id through the engine's variable channel
/// as `s.current_message_layer` (file 0x3de828, vtable slot +0x14). No
/// position, size, style or text-area constant is read or compared here: the
/// container record is copied from the engine default at `[this+0x347c]`
/// (vtable 0x3d6754) and its geometry/style/text area are written by the layer
/// and text tags, which stay Open. An `id`-less call mints an integer through
/// the engine's generator `0x57ed00`; that rule is not established either.
pub const CHGMSG_HANDLER: u32 = 0x162590;

/// The `/chgmsg` handler (RVA 0x162ba0): pops the engine's container stack
/// (`[this+0x3468]`..`[this+0x3478]`) and republishes the restored id; an
/// empty stack logs the mismatched-tag message (file 0x3de870, it names the
/// current container) and leaves the selection unchanged.
pub const CHGMSG_END_HANDLER: u32 = 0x162ba0;

/// The native variable `chgmsg` writes for the selected container.
pub const MESSAGE_LAYER_VARIABLE: &str = "s.current_message_layer";

/// Attributes the native `chgmsg` handler reads.
pub const CHGMSG_ATTRIBUTES: &[&str] = &["id", "layered", "stack"];

/// The native `anime` handler (RVA 0x16f560, absolute 0x56f560).
///
/// The constructor registers it beside the name literal at file 0x3d72dc
/// (`push 0x7d86dc` at 0x14b050, `mov edx, 0x56f560` at 0x14b071) with the
/// same pair/insert template as [`SCETWEEN_HANDLER`]. `animedel` (literal
/// 0x3d72e4) is registered on `0x567e80` (`mov edx, 0x567e80` at 0x14b0d7),
/// the body `lydel` also uses.
///
/// The body reads six attribute literals in this order: `mode` (0x3dceb0,
/// compared against `init` 0x3dd118, `add` 0x3d6d98 and `end` 0x3dd804),
/// `file` (0x3d7668), `mask` (0x3dd65c), `loop` (0x3d7660), `id` (0x3dcf8c)
/// and `time` (0x3dd034). `init`/`add` first pass through the shared file
/// block (0x16f729..): an absent `file` logs 0x3dd624 ("the specified file was
/// not found or has an unsupported format") and returns without touching a
/// record, and `mask` is read on that path. `init` then reads `loop` and `id`
/// and builds the timeline; `add` and `end` read `id` and are the same tail
/// (0x1700c6..) — an id the timeline map does not hold logs 0x3dd808 ("the
/// specified animation was not found") and returns — with `time` read after
/// the lookup. Any other `mode` logs 0x3dd834 ("the mode parameter is
/// invalid") and returns. The handler opens the image and builds the texture;
/// it draws nothing.
pub const ANIME_HANDLER: u32 = 0x16f560;

/// Attributes the native `anime` handler reads.
///
/// `clip` is not one of the six lookups: the framework wrapper computes a
/// sheet rect from `csv.mw.glyph` and passes it (`system/extend/adv_mw.lua:187-194`)
/// but the handler never names it, so the value is transport here. The
/// `clip` reader is the layer-property path (0x1a7873/0x1a7924), not this
/// body.
pub const ANIME_ATTRIBUTES: &[&str] = &["mode", "file", "mask", "loop", "id", "time", "clip"];

/// The native `scetween` handler (RVA 0x15e2c0, absolute 0x55e2c0).
///
/// The tag constructor registers it beside the name literal at file 0x3d7190
/// (`push 0x7d8590` at RVA 0x14a1f8, `mov edx, 0x55e2c0` at 0x14a219, pair
/// built at 0x5882f0, inserted at 0x588300). The handler is a transition-spec
/// parser: it reads no position, size, face or text-area constant.
///
/// `mode="init"` selects one list by `type` and clears it. `in`, `out`, `show`
/// and `hide` select the per-container maps at `[this+0x3550]`, `+0x3558`,
/// `+0x3560`, `+0x3568`, keyed by the current container id `[this+0x3450]`
/// (0x57e8c0 is the map `operator[]`, then begin=end); `backlog_down_in`,
/// `backlog_down_out`, `backlog_up_in` and `backlog_up_out` select the renderer
/// vectors at `[[this+0x6c]+0x2bc]`, `+0x2c8`, `+0x2d4`, `+0x2e0`.
///
/// `mode="add"` parses one track and appends it to the same list:
/// `param` (left/top/alpha/xscale/yscale/rotate, each also with an `entire`
/// prefix), `ease` (the names in [`SCETWEEN_EASES`]), `diff` (parsed as
/// `atof` 0x6c879f; `alpha` divides by 255.0, `xscale`/`yscale` by 100.0 —
/// constants 0x85be00/0x85bde4), `time` falling back to `msec` and `delay`
/// (parsed as `atoi` 0x6cbcef), and `randomdelay` (`"0"` is false, any other
/// present value true; absent is false).
///
/// Any other `mode` and any other `type` are no-ops (the comparisons fall to
/// the epilogue at 0x16053d). An unlisted `param` keeps the handler's default
/// slot 6 and is still appended. An absent or unknown `ease` is not
/// established: the native slot `[ebp-0xb0]` is only written on a match, so
/// the appended track carries an uninitialized ordinal. The adapter refuses
/// that branch by name instead of inventing one.
pub const SCETWEEN_HANDLER: u32 = 0x15e2c0;

/// Attributes the native `scetween` handler reads.
pub const SCETWEEN_ATTRIBUTES: &[&str] = &[
    "mode",
    "type",
    "param",
    "ease",
    "diff",
    "time",
    "msec",
    "delay",
    "randomdelay",
];

/// Easing names in the native compare order; the index is the ordinal the
/// handler stores in the track (first compare 0x15f01f, last 0x15fd74).
pub const SCETWEEN_EASES: &[&str] = &[
    "none",
    "easein_quad",
    "easeout_quad",
    "easeinout_quad",
    "easein_cubic",
    "easeout_cubic",
    "easeinout_cubic",
    "easein_quart",
    "easeout_quart",
    "easeinout_quart",
    "easein_quint",
    "easeout_quint",
    "easeinout_quint",
    "easein_expo",
    "easeout_expo",
    "easeinout_expo",
    "easein_circ",
    "easeout_circ",
    "easeinout_circ",
    "easein_sine",
    "easeout_sine",
    "easeinout_sine",
    "easein_back",
    "easeout_back",
    "easeinout_back",
    "easein_elastic",
    "easeout_elastic",
    "easeinout_elastic",
    "easein_bounce",
    "easeout_bounce",
    "easeinout_bounce",
];

/// Attributes the native `caption` handler (RVA 0x159700) reads.
///
/// The handler compares exactly one literal, `data` (file 0x3d7d6c), then
/// writes the value as the OS window title: `[engine+0x10]` → window object
/// → vtable `+0x3c` (the HWND) → `USER32!SetWindowTextW` (IAT slot
/// 0x7023b4). The engine charset flag `[engine+0xa70]` selects the wide
/// conversion helper (0x127970 vs 0x12fc30). The five literals
/// `varname`/`textfield`/`textfieldsize`/`message`/`title` belong to the
/// `dialog` handler (0x1590d0), not here.
pub const CAPTION_ATTRIBUTES: &[&str] = &["data"];

/// Attributes the native mode-flag tags read, each with its handler RVA in
/// `docs/native-api/artemis.md`.
///
/// `alreadyread` (0x165c10) reads `mode` and stores `mode != "0"` at
/// `[engine+0xaa8]`; `writebacklog` (0x163e70) reads `mode` into
/// `[engine+0x35c8]`; `backlog` (0x166030) reads `allow`, `includefont`,
/// `messagelayer`, `layer`, `hide` (comma list) and `clear`; `hide`
/// (0x165cf0) reads `allow` into `[engine+0x35a4]` and `window` (comma list)
/// into `[engine+0x35a8]`; `skip` (0x165a20) reads `allow` and `unread`;
/// `automode` (0x165420) reads `layer`, `stopbyclick`, `stopbystop`,
/// `syncse` (comma list) and `allow`; `rclick` (0x15a290) reads `allow` into
/// `[engine+0xb93]` and `file` into `[engine+0xb94]`; `keyconfig` (0x1599a0)
/// requires `role` (atoi; absent is the native message「roleの指定が存在しません」)
/// and reads `keys` (comma-separated integers); `mouse` (0x159db0) reads
/// `left`/`top` (both present → window vtable `+0x70`, a pointer warp),
/// `hide` and `autohide`.
pub const FLAG_ATTRIBUTES: &[(&str, &[&str])] = &[
    ("alreadyread", &["mode"]),
    ("writebacklog", &["mode"]),
    ("backlog", &["allow", "includefont", "messagelayer", "layer", "hide", "clear"]),
    ("hide", &["allow", "window"]),
    ("skip", &["allow", "unread"]),
    ("automode", &["layer", "stopbyclick", "stopbystop", "syncse", "allow"]),
    ("rclick", &["allow", "file"]),
    ("keyconfig", &["role", "keys"]),
    ("mouse", &["left", "top", "hide", "autohide"]),
];

/// Attributes the native `exec` handler (RVA 0x166870) reads: `command` plus
/// `mode` on the `automode`/`skip` branches. Commands in this build are
/// `rclick`, `automode`, `skip`, `hide`, `backlog`, `fullscreen` and
/// `minimize`; only `automode`/`skip` have adapter state, the rest need a
/// window request the host does not publish.
pub const EXEC_ATTRIBUTES: &[&str] = &["command", "mode"];

/// Attributes the message-layout spec tags read: `prohibit` (0x1605b0)
/// `head`/`foot`, `indent` (0x160bf0) `pair`/`nest`/`logicalrange`/`range`,
/// `wordparts` (0x1615c0) `parts`. All three key the current message
/// container `[engine+0x3450]`.
pub const LAYOUT_ATTRIBUTES: &[(&str, &[&str])] = &[
    ("prohibit", &["head", "foot"]),
    ("indent", &["pair", "nest", "logicalrange", "range"]),
    ("wordparts", &["parts"]),
];

/// The `font` property vocabulary (handler RVA 0x15dca0).
///
/// The handler parses these names into the current message container's font
/// record; the shared table is the layer/text property name table at
/// `exe` file 0x3d6c08-0x3d6df2 (`left` 0x3d6c08 … `outline_shadow`
/// 0x3d6de4, with the `,name,` comparison patterns at 0x3d698c-0x3d6bd8).
/// `layermode`, `align` and `style` carry the enum values the table lists
/// beside them (`normal`/`add`/`screen`/`multiply`, `left`/`center`/`right`/
/// `equalize`, `single`/`outline_shadow`; the style bits `bold`/`italic`/
/// `underline`/`strikeout` follow the same record).
///
/// The framework queues the whole `csv.font` record as one `font` tag:
/// `system/init.lua:429-465` (`set_textfont`) copies the record, rewrites
/// `face`/`rubyface`, sets `font[1] = 'font'` and calls `e:tag(font)`, so the
/// tag also carries the record keys the native property parse has no literal
/// for — `show` (`system/csv_windows.tbl`: `show=[[250]]`; Lua reads it for
/// the `scetween` registration at init.lua:447-454), `ruby` (the ruby face
/// key the same block maps to `rubyface`), `stack`, `prohibit` and `indent`.
/// The adapter accepts those names because the framework sends them; their
/// shared destinations are unestablished, while
/// `layered` is the container's layered flag the batch-2 record already
/// names. The real boot queues `font` with `show`/`stack`/`layered` at
/// `top:9` item 311.
pub const FONT_ATTRIBUTES: &[&str] = &[
    "left",
    "top",
    "width",
    "height",
    "entirealpha",
    "entireanchorx",
    "entireanchory",
    "entirerotate",
    "alpha",
    "rotate",
    "size",
    "shadow",
    "outline",
    "rubysize",
    "rubyshadow",
    "rubyoutline",
    "spacetop",
    "spacemiddle",
    "spacebottom",
    "kerning",
    "rubykerning",
    "overflow",
    "entirexscale",
    "entireyscale",
    "xscale",
    "yscale",
    "color",
    "shadowcolor",
    "outlinecolor",
    "face",
    "rubyface",
    "anchorcenter",
    "visible",
    "vertical",
    "hung",
    "layermode",
    "align",
    "style",
    "layered",
    "show",
    "ruby",
    "stack",
    "prohibit",
    "indent",
];

/// The M1 input/UI/text/script-state vocabulary.
///
/// These bodies are not isolated in the sample: the tag table names them
/// (`exe` 0x3d710c-0x3d76a4) but no constructor pair has been read for their
/// handlers, so the accepted keys are the adapter's own closed contract rather
/// than a disassembled literal list. Every key outside the constant fails by
/// name, so an unread field can never be dropped silently. The residual native
/// semantics are named in `UI widgets`,
/// `link spans` and
/// `font stack`.

/// The `avoid` input-suppression window (`time`, milliseconds; absent = one
/// frame).
pub const AVOID_ATTRIBUTES: &[&str] = &["time"];

/// `unison` waits one frame so every running tween and pending worker advances
/// past the barrier; it reads no attribute.
pub const UNISON_ATTRIBUTES: &[&str] = &[];

/// `slider` binds a widget record to its layer node: `id` is the layer key and
/// `value` the 0..=1000 position.
pub const SLIDER_ATTRIBUTES: &[&str] = &["id", "value"];

/// `uidel` erases the widget's layer subtree through the `lydel` path, so it
/// takes the same `id`.
pub const UIDEL_ATTRIBUTES: &[&str] = &["id"];

/// `backloglayer` names the layer node the backlog surface draws into.
pub const BACKLOGLAYER_ATTRIBUTES: &[&str] = &["id"];

/// `fontdefault` writes the same per-container text sheet `font` writes.
pub const FONTDEFAULT_ATTRIBUTES: &[&str] = FONT_ATTRIBUTES;

/// `/font` pops the container's face stack; it reads no attribute.
pub const FONT_POP_ATTRIBUTES: &[&str] = &[];

/// `link` opens a span over the current container's text: `label` is the jump
/// target, `file` an optional target script.
pub const LINK_ATTRIBUTES: &[&str] = &["label", "file"];

/// `/link` closes the open span; it reads no attribute.
pub const LINK_POP_ATTRIBUTES: &[&str] = &[];

/// `linkreset` clears every span; it reads no attribute.
pub const LINK_RESET_ATTRIBUTES: &[&str] = &[];

/// `linkenable`/`linkdisable` toggle one span (`id` names its label) or every
/// span when `id` is absent.
pub const LINK_TOGGLE_ATTRIBUTES: &[&str] = &["id"];

/// `loop` repeats a label `count` times.
pub const LOOP_ATTRIBUTES: &[&str] = &["label", "count"];

/// `macroadd` registers a dynamic tag name that expands to a label target.
pub const MACROADD_ATTRIBUTES: &[&str] = &["name", "label", "file"];

/// `macrodel` removes one registration.
pub const MACRODEL_ATTRIBUTES: &[&str] = &["name"];

/// Attributes the native `seton*` handler (RVA 0x1708b0) reads.
///
/// The one handler serves all 21 event names and dispatches on the tag name
/// string; the union of read literals is `file`, `label`, `keyrepeat`, `key`,
/// `id`, `button` and `penetration`. The framework additionally passes
/// `handler`/`function`/`adv`/`ui`/`btn`, which the native body never looks
/// up (they belong to the Lua `setonpush_calllua` dispatcher), so they are
/// carried through like the `eq` queue selector. `head` joins them for the
/// same reason: `voice_play` queues `setonsoundfinish` with
/// `head=(head)` (`system/media/voice.lua:86`) and the registered
/// `voice_end` reads it back off the parameter (`:95`), so the key is the
/// dispatcher's field and no native handler has a literal for it.
pub const CALLBACK_SET_ATTRIBUTES: &[&str] = &[
    "head",
    "file",
    "label",
    "keyrepeat",
    "key",
    "id",
    "button",
    "penetration",
    "handler",
    "function",
    "adv",
    "ui",
    "btn",
];

/// Attributes the native `delon*` handler (RVA 0x171b00) reads: the event
/// selector `key`, `id` or `button`.
pub const CALLBACK_DEL_ATTRIBUTES: &[&str] = &["key", "id", "button"];

/// One native `seton*`/`delon*` event family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum NativeEvent {
    Click,
    Rollover,
    Rollout,
    DragIn,
    Drag,
    DragOut,
    Push,
    AutomodeIn,
    AutomodeOut,
    CommandSkipIn,
    CommandSkipOut,
    ControlSkipIn,
    ControlSkipOut,
    HideIn,
    HideOut,
    BacklogIn,
    BacklogOut,
    WindowButton,
    DirChg,
    VideoFinish,
    SoundFinish,
}

/// Which handler side a `seton*`/`delon*` tag is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallbackSide {
    /// `seton*` — registration.
    Set,
    /// `delon*` — removal.
    Del,
}

impl NativeEvent {
    /// The event names in constructor-registration order.
    pub const ALL: [NativeEvent; 21] = [
        NativeEvent::Click,
        NativeEvent::Rollover,
        NativeEvent::Rollout,
        NativeEvent::DragIn,
        NativeEvent::Drag,
        NativeEvent::DragOut,
        NativeEvent::Push,
        NativeEvent::AutomodeIn,
        NativeEvent::AutomodeOut,
        NativeEvent::CommandSkipIn,
        NativeEvent::CommandSkipOut,
        NativeEvent::ControlSkipIn,
        NativeEvent::ControlSkipOut,
        NativeEvent::HideIn,
        NativeEvent::HideOut,
        NativeEvent::BacklogIn,
        NativeEvent::BacklogOut,
        NativeEvent::WindowButton,
        NativeEvent::DirChg,
        NativeEvent::VideoFinish,
        NativeEvent::SoundFinish,
    ];

    /// The shared name stem (`click`, `automodein`, …); `seton`/`delon`
    /// prefix it.
    pub const fn stem(self) -> &'static str {
        match self {
            NativeEvent::Click => "click",
            NativeEvent::Rollover => "rollover",
            NativeEvent::Rollout => "rollout",
            NativeEvent::DragIn => "dragin",
            NativeEvent::Drag => "drag",
            NativeEvent::DragOut => "dragout",
            NativeEvent::Push => "push",
            NativeEvent::AutomodeIn => "automodein",
            NativeEvent::AutomodeOut => "automodeout",
            NativeEvent::CommandSkipIn => "commandskipin",
            NativeEvent::CommandSkipOut => "commandskipout",
            NativeEvent::ControlSkipIn => "controlskipin",
            NativeEvent::ControlSkipOut => "controlskipout",
            NativeEvent::HideIn => "hidein",
            NativeEvent::HideOut => "hideout",
            NativeEvent::BacklogIn => "backlogin",
            NativeEvent::BacklogOut => "backlogout",
            NativeEvent::WindowButton => "windowbutton",
            NativeEvent::DirChg => "dirchg",
            NativeEvent::VideoFinish => "videofinish",
            NativeEvent::SoundFinish => "soundfinish",
        }
    }
}

/// Splits a `seton*`/`delon*` tag name into its event and side.
pub fn callback_tag(name: &str) -> Option<(NativeEvent, CallbackSide)> {
    let (rest, side) = if let Some(rest) = name.strip_prefix("seton") {
        (rest, CallbackSide::Set)
    } else if let Some(rest) = name.strip_prefix("delon") {
        (rest, CallbackSide::Del)
    } else {
        return None;
    };
    let event = NativeEvent::ALL
        .iter()
        .copied()
        .find(|event| event.stem() == rest)?;
    Some((event, side))
}

/// Native answer shape of one `system=` query of the `var` tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemValue {
    /// A fixed text the handler pushes as the answer.
    Text(&'static str),
    /// A decimal integer read from engine state and stored under `name`.
    Integer,
    /// A window flag, stored as `1`/`0` because the framework compares the
    /// variable against the strings `"1"` and `"0"`
    /// (`system/adv/func.lua:99-108`, `system/adv/adv.lua:377-387`).
    Flag,
    /// Seconds since the Unix epoch from the host's civil clock, stored in
    /// decimal. The native branch calls the CRT clock, which the host serves
    /// on a worker, so the answer is a pending dependency, not a local read.
    UnixSeconds,
}

/// One established `system=` subquery, with the handler address that proves it.
///
/// The handler compares the `system` attribute against key literals in this
/// relative order (`call 0x52cc60` with the literal in `edx`); each entry
/// records the call that performs the comparison. The answer branches read:
///
/// * `os` — pushes the literal `windows` (file 0x3df088).
/// * `screen_width` / `screen_height` — call the stage extent fields, which are
///   `0x1434d0` → `[ecx+0x90]` and `0x1434e0` → `[ecx+0x94]`.
/// * `fullscreen` — virtual slot `+0x54` of the window object
///   (`[this+0x10]+0x80`, vtable `0x3d6668`, RTTI COL 0x863e88 →
///   `CMainWindow@artemis`) resolves to `0x126b90` (`mov al, [ecx+0x5c]; ret`),
///   the flag the same vtable's `+0x50` (0x1f32f0) toggles with `WS_POPUP` and
///   `SetWindowPos` in the `exec command="fullscreen"` path.
/// * `unixtime` — compare 0x17a852 (`edx = 0x3df048`), then the branch calls
///   the CRT clock `0x21d160` (no argument, through `_time32` at 0x2cbc93)
///   and stores the decimal seconds under `name` through the variable table's
///   vtable `+0x10` writer (0x17a88f..0x17a8a3). `system="date"` is the
///   neighbouring query (compare 0x17a4af against 0x3df040): it fills
///   `name.year`/`.month`/`.day`/`.hour`/`.minute`/`.second` through the same
///   CRT conversion (0x61d170) and stays Open.
///
/// Any `system=` value outside this table stays Open: the handler's remaining
/// comparisons are not part of this contract and must not be answered by guess.
pub const SYSTEM_QUERIES: &[SystemQuery] = &[
    SystemQuery { key: "os", compare: 0x17a8d6, value: SystemValue::Text("windows") },
    SystemQuery { key: "screen_width", compare: 0x17a94b, value: SystemValue::Integer },
    SystemQuery { key: "screen_height", compare: 0x17a9be, value: SystemValue::Integer },
    SystemQuery { key: "fullscreen", compare: 0x17aa31, value: SystemValue::Flag },
    SystemQuery { key: "unixtime", compare: 0x17a852, value: SystemValue::UnixSeconds },
];

/// One row of [`SYSTEM_QUERIES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemQuery {
    /// Key compared against the `system` attribute.
    pub key: &'static str,
    /// Address of the equality call that accepts this key.
    pub compare: u32,
    /// Native answer shape.
    pub value: SystemValue,
}

/// The established answer for `key`, if the handler's proof is recorded.
pub fn system_query(key: &str) -> Option<&'static SystemQuery> {
    SYSTEM_QUERIES.iter().find(|query| query.key == key)
}

/// One Artemis key code and the shared [`crysirror_core::service::buttons`]
/// bit that publishes it.
///
/// The Artemis key state (`in.isDown` RVA 0x143680, reached from `e:isDown`
/// body 0x1c4110 through the input object vtable slot +0x10) is indexed by
/// Windows virtual-key codes for keys and by engine-assigned codes for wheels
/// and synthetic touch/flick events. The evidence for the VK identity is the
/// shipped key table: `system/csv_windows.tbl` `advkey.def` binds exactly
/// `1,2,8,13,17,18,27,32-40,112-121` to Win32's VK_LBUTTON, VK_RBUTTON,
/// VK_BACK, VK_RETURN, VK_CONTROL, VK_MENU, VK_ESCAPE, VK_SPACE, the arrow
/// block and VK_F1..VK_F10. That exact match fixes the code space as Win32
/// virtual-key codes; the table below binds the codes the shipped game names
/// (the `advkey.def` set restricted to codes with a shared bit) plus the two
/// wheel codes. VK codes outside that set (letters, `VK_TAB`, `VK_F11`/`12`)
/// are VK-identical but unobserved in this title, so they are left unbound and
/// answer false with the logged note, like the synthesised events.
/// `136`/`137` are the engine's wheel codes (the game
/// names them `HUP`/`HDW`). Codes without a shared bit — `124`/`125`, the
/// touch/flick codes `139,140,143,151-154` and the pad block `256-307` — are
/// engine-synthesised events the shared `InputFrame` does not publish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBinding {
    /// Artemis key code as the scripts pass it (`e:isDown(18)`).
    pub code: i64,
    /// Shared button bit, `crysirror_core::service::buttons`.
    pub button: u64,
    /// The key's name for the reason strings and documentation.
    pub name: &'static str,
}

/// Established key-code → shared-button bindings, in code order.
pub const KEY_BINDINGS: &[KeyBinding] = &[
    KeyBinding { code: 1, button: crysirror_core::service::buttons::MOUSE_LEFT, name: "VK_LBUTTON" },
    KeyBinding { code: 2, button: crysirror_core::service::buttons::MOUSE_RIGHT, name: "VK_RBUTTON" },
    KeyBinding { code: 8, button: crysirror_core::service::buttons::BACKSPACE, name: "VK_BACK" },
    KeyBinding { code: 13, button: crysirror_core::service::buttons::ENTER, name: "VK_RETURN" },
    KeyBinding { code: 17, button: crysirror_core::service::buttons::CTRL, name: "VK_CONTROL" },
    KeyBinding { code: 18, button: crysirror_core::service::buttons::ALT, name: "VK_MENU" },
    KeyBinding { code: 27, button: crysirror_core::service::buttons::ESCAPE, name: "VK_ESCAPE" },
    KeyBinding { code: 32, button: crysirror_core::service::buttons::SPACE, name: "VK_SPACE" },
    KeyBinding { code: 33, button: crysirror_core::service::buttons::PAGE_UP, name: "VK_PRIOR" },
    KeyBinding { code: 34, button: crysirror_core::service::buttons::PAGE_DOWN, name: "VK_NEXT" },
    KeyBinding { code: 37, button: crysirror_core::service::buttons::LEFT, name: "VK_LEFT" },
    KeyBinding { code: 38, button: crysirror_core::service::buttons::UP, name: "VK_UP" },
    KeyBinding { code: 39, button: crysirror_core::service::buttons::RIGHT, name: "VK_RIGHT" },
    KeyBinding { code: 40, button: crysirror_core::service::buttons::DOWN, name: "VK_DOWN" },
    KeyBinding { code: 112, button: crysirror_core::service::buttons::F1, name: "VK_F1" },
    KeyBinding { code: 113, button: crysirror_core::service::buttons::F2, name: "VK_F2" },
    KeyBinding { code: 114, button: crysirror_core::service::buttons::F3, name: "VK_F3" },
    KeyBinding { code: 115, button: crysirror_core::service::buttons::F4, name: "VK_F4" },
    KeyBinding { code: 116, button: crysirror_core::service::buttons::F5, name: "VK_F5" },
    KeyBinding { code: 117, button: crysirror_core::service::buttons::F6, name: "VK_F6" },
    KeyBinding { code: 118, button: crysirror_core::service::buttons::F7, name: "VK_F7" },
    KeyBinding { code: 119, button: crysirror_core::service::buttons::F8, name: "VK_F8" },
    KeyBinding { code: 120, button: crysirror_core::service::buttons::F9, name: "VK_F9" },
    KeyBinding { code: 121, button: crysirror_core::service::buttons::F10, name: "VK_F10" },
    KeyBinding { code: 136, button: crysirror_core::service::buttons::WHEEL_UP, name: "engine HUP" },
    KeyBinding { code: 137, button: crysirror_core::service::buttons::WHEEL_DOWN, name: "engine HDW" },
];

/// The shared button bit for one Artemis key code.
pub fn key_button(code: i64) -> Option<u64> {
    KEY_BINDINGS
        .iter()
        .find(|binding| binding.code == code)
        .map(|binding| binding.button)
}

/// One surrogate: a shared button the mobile host forwards whose VK code the
/// shipped key table does not bind, standing in for a key the table does bind
/// but the host cannot send.
///
/// The mobile host template (`pc2android` `crysirror-host` `MainActivity`
/// `keyMask`) forwards `TAB` (bit 6) and `SHIFT` (bit 11) among others, but no
/// phone surface sends `F7`/`F8` and the template maps no F-row key. The key
/// table the game registers (`csv_windows.tbl` `advkey.def`, the table the
/// ported boot actually includes because `game.os` answers `windows`) binds
/// `118 → adv SAVE` and `119 → adv LOAD`; the same rows exist in
/// `csv_android.tbl`. Both surrogate bits are measured clean against that
/// table and the ported Lua corpus:
///
/// * `TAB` is VK code 9 and `SHIFT` is VK code 16; neither code has an
///   `advkey.def` row (the table covers `1,2,8,13,17,18,27,32-40,112-121`),
///   so pressing either bit cannot trigger any other registered action;
/// * no ported script calls `e:isDown`/`isDownEdge`/`isUpEdge` at all — the
///   whole corpus reaches the key state through the `setonpush` records
///   `setonpush_init` registers from `advkey.def` (`system/adv/keyconfig.lua`),
///   so an unbound code is observable to nothing else;
/// * the game's own button rows name the stand-ins' targets: `F7 → SAVE →
///   adv_save`, `F8 → LOAD → adv_load` (`csv_windows.tbl` `advkey.tbl`), i.e.
///   the two menus the delivery path has to reach. `PAGE_UP` (`33`) and
///   `PAGE_DOWN` (`34`) are explicitly not used: the same table binds them to
///   `BACKLOG`/`CLICK`, and the template forwards both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurrogateKey {
    /// The VK code the game's key table binds and the scripts register.
    pub code: i64,
    /// The key's name for the reason strings and documentation.
    pub name: &'static str,
    /// Shared button bit the host template forwards in its place.
    pub button: u64,
    /// The `advkey.def` command the code runs (evidence for the choice).
    pub adv: &'static str,
}

/// Surrogate bindings, one host-forwarded bit per game-only key.
///
/// `TAB` (VK 9, unbound in the key table) presses `F7` (VK 118, `adv=SAVE`)
/// and `SHIFT` (VK 16, unbound) presses `F8` (VK 119, `adv=LOAD`). A real
/// `F7`/`F8` bit still works through [`KEY_BINDINGS`]; these only add a way in.
pub const SURROGATE_KEYS: &[SurrogateKey] = &[
    SurrogateKey {
        code: 118,
        name: "VK_F7",
        button: crysirror_core::service::buttons::TAB,
        adv: "SAVE",
    },
    SurrogateKey {
        code: 119,
        name: "VK_F8",
        button: crysirror_core::service::buttons::SHIFT,
        adv: "LOAD",
    },
];

/// Every shared button bit that presses one Artemis key code: the canonical
/// bit when [`KEY_BINDINGS`] holds the code, plus any surrogate. `None` when
/// neither exists (engine-synthesised codes).
pub fn key_press_mask(code: i64) -> Option<u64> {
    let mut mask = key_button(code);
    for surrogate in SURROGATE_KEYS {
        if surrogate.code == code {
            mask = Some(mask.unwrap_or(0) | surrogate.button);
        }
    }
    mask
}

/// The contiguous `CLua` bound-method name table: 44 names at 0x3e0308.
pub const CLUA_METHODS: &[Entry] = &[
    Entry { name: "include", route: Route::Control },
    Entry { name: "setHttpResponse", route: Route::Unsupported("network response injection") },
    Entry { name: "debugSkip", route: Route::Control },
    Entry { name: "now", route: Route::Control },
    Entry { name: "getFrameNumber", route: Route::Control },
    Entry { name: "isFileExists", route: Route::Control },
    Entry { name: "convertEncoding", route: Route::Control },
    Entry { name: "enqueueTag", route: Route::Control },
    Entry { name: "setMagicPath", route: Route::Control },
    Entry { name: "setEventFilter", route: Route::Control },
    Entry { name: "setTagFilter", route: Route::Control },
    Entry { name: "getScriptStatus", route: Route::Control },
    Entry { name: "setLogFilter", route: Route::Control },
    Entry { name: "getScriptWaitReason", route: Route::Control },
    Entry { name: "setScriptStatus", route: Route::Control },
    Entry { name: "setScriptStack", route: Route::Control },
    Entry { name: "getScriptStack", route: Route::Control },
    Entry { name: "restoreFontCache", route: Route::Open("body 0x1c2d70 takes one path string and hands it to the native font-cache loader; the cache container layout is native") },
    Entry { name: "getScriptBlock", route: Route::Open("body 0x5c2830 returns the block command table (command/line/parameter) for file+index from the engine block map at +0xa74; the adapter's item stream keeps no native command ordinal map") },
    Entry { name: "bindSurface", route: Route::Control },
    Entry { name: "setEventHandler", route: Route::Control },
    Entry { name: "unbindSurface", route: Route::Control },
    Entry { name: "bindSurfaceAsync", route: Route::Control },
    Entry { name: "isLoadingSurface", route: Route::Control },
    Entry { name: "clearSurfaceLoadQueue", route: Route::Control },
    Entry { name: "isPush", route: Route::Input },
    Entry { name: "loadPngComments", route: Route::Open("native PNG comment container not established") },
    Entry { name: "isDownEdge", route: Route::Input },
    Entry { name: "isDown", route: Route::Input },
    Entry { name: "isDecide", route: Route::Input },
    Entry { name: "isUpEdge", route: Route::Input },
    Entry { name: "getTouchCount", route: Route::Input },
    Entry { name: "getMousePoint", route: Route::Input },
    Entry { name: "setUseMultiTouch", route: Route::Input },
    Entry { name: "getTouchPoint", route: Route::Input },
    Entry { name: "setFlickSensitivity", route: Route::Input },
    Entry { name: "setUseTouchHold", route: Route::Input },
    Entry { name: "setUseGlobalCapture", route: Route::Input },
    Entry { name: "overrideKey", route: Route::Input },
    Entry { name: "callShellExecute", route: Route::Unsupported("external process") },
    Entry { name: "initNis", route: Route::Unsupported("NIS middleware") },
    Entry { name: "dumpMemoryStatus", route: Route::Open("native memory report not established") },
    Entry { name: "writeClipboard", route: Route::Unsupported("host clipboard write outside the service contract") },
    Entry { name: "callOeAPI", route: Route::Unsupported("platform API") },
];

/// `e:<name>` calls the scripts make that the static table does not hold.
pub const OFF_TABLE_METHODS: &[Entry] = &[
    Entry { name: "var", route: Route::Control },
    Entry { name: "tag", route: Route::Control },
    Entry { name: "file", route: Route::Control },
    Entry { name: "random", route: Route::Control },
    Entry { name: "debug", route: Route::Open("the debug channel sink is not established: tag handler 0x158430 and the `e:debug` body 0x1be3d0 write to the native debug console") },
];

/// `.ast` command vocabulary (23 names). Every one is a Lua-side `tags.*`
/// handler: the adapter resolves the dispatch point and the game's own Lua
/// function does the work.
pub const AST_COMMANDS: &[Entry] = &[
    Entry { name: "text", route: Route::LuaSide },
    Entry { name: "name", route: Route::LuaSide },
    Entry { name: "vo", route: Route::LuaSide },
    Entry { name: "fg", route: Route::LuaSide },
    Entry { name: "rt2", route: Route::LuaSide },
    Entry { name: "msgoff", route: Route::LuaSide },
    Entry { name: "bg", route: Route::LuaSide },
    Entry { name: "se", route: Route::LuaSide },
    Entry { name: "ex", route: Route::LuaSide },
    Entry { name: "lvo", route: Route::LuaSide },
    Entry { name: "bgm", route: Route::LuaSide },
    Entry { name: "cgdel", route: Route::LuaSide },
    Entry { name: "extrans", route: Route::LuaSide },
    Entry { name: "excall", route: Route::LuaSide },
    Entry { name: "layer_reset", route: Route::LuaSide },
    Entry { name: "sceneend", route: Route::LuaSide },
    Entry { name: "scenestart", route: Route::LuaSide },
    Entry { name: "eval", route: Route::LuaSide },
    Entry { name: "gotitle", route: Route::LuaSide },
    Entry { name: "select", route: Route::LuaSide },
    Entry { name: "movie", route: Route::LuaSide },
    Entry { name: "quake2", route: Route::LuaSide },
    Entry { name: "msgon", route: Route::LuaSide },
];

/// Native tags the boot chain and framework are evidenced to issue.
///
/// Evidence: `docs/native-api/artemis.md` Execution and Shared services.
pub const USED_TAGS: &[&str] = &[
    "calllua",
    "jump",
    "stop",
    "tag",
    "if",
    "wait",
    "lyc",
    "lydel",
    "lyrename",
    "lyprop",
    "lytween",
    "anime",
    "trans",
    "flip",
    "splay",
    "sfadein",
    "sfadeout",
    "seplay",
    "span",
    "video",
    "save",
    "load",
    "autosave",
];

/// `e:` methods the scripts are evidenced to call.
pub const USED_METHODS: &[&str] = &[
    "include",
    "now",
    "enqueueTag",
    "var",
    "tag",
    "file",
    "random",
    "debug",
];

/// One name of the shipped corpus' used surface, with the evidence its
/// contract cites.
///
/// `evidence` names the engine artefact the contract stands on. Tag rows cite
/// the handler the engine constructor (RVA 0x148a70) registers for the name;
/// method rows cite the `CLua` name table (`exe` 0x3e0308–0x3e05d1, 44 names)
/// or, for the five names the table omits, the corpus call. `exe` offsets are
/// file offsets into `launcher.exe`, the convention of
/// `docs/native-api/artemis.md`; handler addresses are image-relative RVAs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsedName {
    pub namespace: Namespace,
    pub name: &'static str,
    pub evidence: &'static str,
}

/// The used surface the 2026-12-05 census of the installed title recorded:
/// 20 native tags and 28 `e:` methods (`native_tags_used=20`,
/// `clua_used=28`).
///
/// Every one has an inventory row; the test
/// `artemis_used_surface_contract_complete` pins the state of each so a route
/// cannot be widened or silently dropped.
pub const USED_SURFACE: &[UsedName] = &[
    UsedName { namespace: Namespace::Tag, name: "@", evidence: "exe 0x3d7150; handler 0x15c320" },
    UsedName { namespace: Namespace::Tag, name: "call", evidence: "exe 0x3d707c; handler 0x157ad0" },
    UsedName { namespace: Namespace::Tag, name: "calllua", evidence: "exe 0x3d7094; handler 0x158080" },
    UsedName { namespace: Namespace::Tag, name: "dialog", evidence: "exe 0x3d70c8; handler 0x1590d0" },
    UsedName { namespace: Namespace::Tag, name: "exit", evidence: "exe 0x3d708c; handler 0x157f40" },
    UsedName { namespace: Namespace::Tag, name: "flip", evidence: "exe 0x3d75a0; handler 0x172810" },
    UsedName { namespace: Namespace::Tag, name: "if", evidence: "exe 0x3d7654; handler 0x17d3f0" },
    UsedName { namespace: Namespace::Tag, name: "jump", evidence: "exe 0x3d7074; handler 0x1577a0" },
    UsedName { namespace: Namespace::Tag, name: "load", evidence: "exe 0x3d7128; handler 0x15aa80" },
    UsedName { namespace: Namespace::Tag, name: "lyc", evidence: "exe 0x3d7264; handler 0x166f90" },
    UsedName { namespace: Namespace::Tag, name: "lydel", evidence: "exe 0x3d7268; handler 0x167e80" },
    UsedName { namespace: Namespace::Tag, name: "lyprop", evidence: "exe 0x3d727c; handler 0x168e50" },
    UsedName { namespace: Namespace::Tag, name: "lytweendel", evidence: "exe 0x3d72b8; handler 0x16eb50" },
    UsedName { namespace: Namespace::Tag, name: "reset", evidence: "exe 0x3d7138; handler 0x15afe0" },
    UsedName { namespace: Namespace::Tag, name: "return", evidence: "exe 0x3d7084; handler 0x157df0" },
    UsedName { namespace: Namespace::Tag, name: "seplay", evidence: "exe 0x3d75fc; handler 0x175280" },
    UsedName { namespace: Namespace::Tag, name: "sestop", evidence: "exe 0x3d761c; handler 0x175fb0" },
    UsedName { namespace: Namespace::Tag, name: "stop", evidence: "exe 0x3d706c; handler 0x157690" },
    UsedName { namespace: Namespace::Tag, name: "tag", evidence: "exe 0x3d7068; handler 0x157300" },
    UsedName { namespace: Namespace::Tag, name: "wait", evidence: "exe 0x3d7154; handler 0x15c480" },
    UsedName { namespace: Namespace::Method, name: "bindSurface", evidence: "exe 0x3e042c" },
    UsedName { namespace: Namespace::Method, name: "convertEncoding", evidence: "exe 0x3e0358" },
    UsedName { namespace: Namespace::Method, name: "debugSkip", evidence: "exe 0x3e0328; def 0x1bc13d, body 0x1bea40" },
    UsedName { namespace: Namespace::Method, name: "enqueueTag", evidence: "exe 0x3e0368" },
    UsedName { namespace: Namespace::Method, name: "getMousePoint", evidence: "exe 0x3e04ec" },
    UsedName { namespace: Namespace::Method, name: "getScriptStack", evidence: "exe 0x3e03f8; def 0x1bc089, body 0x1c1b20" },
    UsedName { namespace: Namespace::Method, name: "getScriptStatus", evidence: "exe 0x3e03a4; def 0x1bc0a7, body 0x1c1700" },
    UsedName { namespace: Namespace::Method, name: "getScriptWaitReason", evidence: "exe 0x3e03c4; def 0x1bc093, body 0x1c1830" },
    UsedName { namespace: Namespace::Method, name: "getTouchCount", evidence: "exe 0x3e04dc" },
    UsedName { namespace: Namespace::Method, name: "include", evidence: "exe 0x3e0308; def 0x1bc151" },
    UsedName { namespace: Namespace::Method, name: "isDown", evidence: "exe 0x3e04bc; def 0x1bc312, body 0x1c4110" },
    UsedName { namespace: Namespace::Method, name: "isDownEdge", evidence: "exe 0x3e04b0; def 0x1bc308, body 0x1c4190" },
    UsedName { namespace: Namespace::Method, name: "isFileExists", evidence: "exe 0x3e0348" },
    UsedName { namespace: Namespace::Method, name: "isUpEdge", evidence: "exe 0x3e04d0; def 0x1bc2fe, body 0x1c4210" },
    UsedName { namespace: Namespace::Method, name: "now", evidence: "exe 0x3e0334" },
    UsedName { namespace: Namespace::Method, name: "overrideKey", evidence: "exe 0x3e0558; def 0x1bc2ae, body 0x1c4860" },
    UsedName { namespace: Namespace::Method, name: "restoreFontCache", evidence: "exe 0x3e0408" },
    UsedName { namespace: Namespace::Method, name: "setEventHandler", evidence: "exe 0x3e0438; def 0x1bc061, body 0x1c2f20" },
    UsedName { namespace: Namespace::Method, name: "setFlickSensitivity", evidence: "exe 0x3e0520" },
    UsedName { namespace: Namespace::Method, name: "setMagicPath", evidence: "exe 0x3e0374; def 0x1bc0ed, body 0x1bfef0" },
    UsedName { namespace: Namespace::Method, name: "setScriptStatus", evidence: "exe 0x3e03d8; def 0x1bc09d, body 0x1c17e0" },
    UsedName { namespace: Namespace::Method, name: "setTagFilter", evidence: "exe 0x3e0394; def 0x1bc0c5/0x1c1640" },
    UsedName { namespace: Namespace::Method, name: "setUseMultiTouch", evidence: "exe 0x3e04fc" },
    UsedName { namespace: Namespace::Method, name: "var", evidence: "script usage only; the 44-name table omits it" },
    UsedName { namespace: Namespace::Method, name: "tag", evidence: "exe 0x3d7068; script usage only" },
    UsedName { namespace: Namespace::Method, name: "file", evidence: "exe 0x3d7668; def 0x1bc0fc, body 0x1bfc40" },
    UsedName { namespace: Namespace::Method, name: "random", evidence: "script usage only; the 44-name table omits it" },
    UsedName { namespace: Namespace::Method, name: "debug", evidence: "exe 0x3d70a8; script usage only" },
];

/// Whether the shipped corpus can reach one framework helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liveness {
    /// A call site is live Lua.
    Live,
    /// Every call site sits in a `--` line comment or a `--[[ ]]` block.
    Commented,
    /// No `function` defines the name anywhere in the shipped Lua.
    Undefined,
}

/// One name the retail Lua calls with table-call sugar (`name{…}`) that is a
/// **framework function, not a native tag**.
///
/// The usage census lexes `name {` as a command head, so a `name{…}` call in a
/// `.lua` file reads like a tag use and lands in the "absent from the table"
/// bucket. The thirteen names here are framework functions, and the engine
/// bytes say so: a plain byte search of `launcher.exe` finds none of them,
/// while the constructor's own literals resolve exactly at the offsets
/// [`NATIVE_TAGS`] quotes (`splay` 0x3d75c0, `sstop` 0x3d75dc, `lyrename`
/// 0x3d7270). A name that is in no engine byte cannot be pushed at
/// 0x148a70, so the adapter owes these no native body.
///
/// What the adapter does owe is the closure: the native tags each body
/// actually reaches. Every name in [`FrameworkHelper::closure`] is a
/// `Handled` native entry, so a helper cannot lose its dependency to an
/// `Open` row without failing `artemis_framework_helpers_are_lua_side`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameworkHelper {
    pub name: &'static str,
    /// `file:line` of the `function` that defines the name, or `"(none)"`.
    pub definition: &'static str,
    /// One shipped call site (`file:line`).
    pub call_site: &'static str,
    /// Native tags the body reaches, in dispatch order. Empty when none.
    pub closure: &'static [&'static str],
    pub liveness: Liveness,
    /// What the body does, in one sentence.
    pub note: &'static str,
}

/// The thirteen framework helpers the Ω census reported as native gaps.
///
/// Ordered by the census' descending use count.
pub const FRAMEWORK_HELPERS: &[FrameworkHelper] = &[
    FrameworkHelper {
        name: "eqtag",
        definition: "system/adv/func.lua:9 `function eqtag(p) e:enqueueTag(p) end`",
        call_site: "system/adv/adv.lua:406",
        closure: &[],
        liveness: Liveness::Live,
        note: "hands the caller's own table to `e:enqueueTag`; the queued name belongs to the \
               caller, so the closure is whatever that table's `[1]` names",
    },
    FrameworkHelper {
        name: "pushTag",
        definition: "system/adv/system.lua:412 `function pushTag(p)`",
        call_site: "system/adv/message.lua:18",
        closure: &["jump"],
        liveness: Liveness::Live,
        note: "appends the table to `scr.tagstack`; the counterpart `popTag` (system.lua:420) \
               jumps to `system/script.asb` label `poptagNN`, and `poptagsfunc` (system.lua:432) \
               re-dispatches the popped entry through the `tag()` helper",
    },
    FrameworkHelper {
        name: "eqwait",
        definition: "system/adv/func.lua:465 `function eqwait(p) wait(p, true) end`",
        call_site: "system/adv/autoskip.lua:251",
        closure: &["wait"],
        liveness: Liveness::Live,
        note: "`wait(p, true)` (func.lua:447) normalises a bare number into `{time=…}`, keeps \
               `se` untouched and sets `p[1]=\"wait\"` before the queue selector",
    },
    FrameworkHelper {
        name: "bgm_stop",
        definition: "system/media/bgm.lua:55 `function bgm_stop(p, flag)`",
        call_site: "system/extra/bgm.lua:207",
        closure: &["sstop"],
        liveness: Liveness::Live,
        note: "`e:tag{\"sstop\", time=…}` plus, when an unwatched `wait` is positive, \
               `eqwait(time)` and a deferred `e:enqueueTag{\"sstop\", time=\"0\"}`",
    },
    FrameworkHelper {
        name: "bgm_play",
        definition: "system/media/bgm.lua:10 `function bgm_play(p)`",
        call_site: "system/extra/bgm.lua:199",
        closure: &["splay", "sxfade", "span"],
        liveness: Liveness::Live,
        note: "`sxfade` while another BGM is live and `splay` otherwise, then `span` for the \
               position; the file comes from `csv.extra_bgm`",
    },
    FrameworkHelper {
        name: "allsound_stop",
        definition: "system/media/sound.lua:36 `function allsound_stop(p)`",
        call_site: "system/adv/adv.lua:22",
        closure: &["sstop", "sestop"],
        liveness: Liveness::Live,
        note: "`systemsound(\"stop\", time)` fans out to `bgm_stop` (`sstop`), `allse_stop` \
               (one `sestop` per `init.se_limit` slot) and `voice_stopallex` (`sestop` per \
               `csv.voice` id), then clears `scr.bgm`/`scr.se`",
    },
    FrameworkHelper {
        name: "gotoScript",
        definition: "system/adv/mainloop.lua:63 `function gotoScript(p)`",
        call_site: "system/adv/mainloop.lua:85",
        closure: &["jump", "var", "call"],
        liveness: Liveness::Live,
        note: "`readScript` then `jump` to `system/script.asb` label `main`; the error arm \
               writes `var t.error` and `call` label `error`",
    },
    FrameworkHelper {
        name: "del_cache",
        definition: "(none)",
        call_site: "system/adv/cache.lua:255",
        closure: &[],
        liveness: Liveness::Undefined,
        note: "`clear_memory` (cache.lua:254) calls `tags.del_cache(e, param)` with the \
               handler's own `e`/`param`, which are not in that scope, and no `function \
               tags.del_cache` exists in the pack; the call is a shipped defect, not a tag",
    },
    FrameworkHelper {
        name: "menu_on",
        definition: "(none)",
        call_site: "system/adv/system.lua:242",
        closure: &[],
        liveness: Liveness::Commented,
        note: "the only occurrence is `--\t\ttags.menu_on(e)` inside the `exskip` arm; the \
               live sibling is `tags.menuon` (system.lua:180) and `menuoff` (system.lua:179)",
    },
    FrameworkHelper {
        name: "mw_faceimage",
        definition: "system/extend/image_fg.lua:575 `function mw_faceimage(p)`",
        call_site: "system/extend/image_fg.lua:562",
        closure: &[],
        liveness: Liveness::Commented,
        note: "the definition and its only call both sit inside the `--[[ ]]` block that spans \
               image_fg.lua:549-606 (`face_view`, `mw_face`, `mw_faceimage`, `mw_facedel`)",
    },
    FrameworkHelper {
        name: "se_play",
        definition: "system/media/se.lua:9 `function se_play(p)`",
        call_site: "system/media/se.lua:101",
        closure: &["seplay"],
        liveness: Liveness::Live,
        note: "resolves the file through `csv.se`, composes `:se/<file><soundext>` and calls \
               `seplay(id, path, p)`; the id-keyed record stays in `scr.se`",
    },
    FrameworkHelper {
        name: "system_se_play",
        definition: "system/media/sysse.lua:5 `function system_se_play(p)`",
        call_site: "system/media/sysse.lua:50",
        closure: &["seplay"],
        liveness: Liveness::Live,
        note: "composes `:sysse/<file><soundext>` and calls `seplay(900+no, path, p)`, \
               rotating `flg.sysseid` below `init.sysse_limit`",
    },
    FrameworkHelper {
        name: "voice_play",
        definition: "system/media/voice.lua:34 `function voice_play(p, flag)`",
        call_site: "system/media/sysse.lua:92",
        closure: &["seplay", "setonsoundfinish", "sefade"],
        liveness: Liveness::Live,
        note: "`seplay(getSEID(\"voice\", v.id), path, p)` then, for an ADV voice, \
               `eqtag{\"setonsoundfinish\", handler=\"calllua\", function=\"voice_end\"}`; a \
               live loop voice is faded with `sefade`",
    },
];

/// Looks up one framework helper by the name the census reports.
pub fn framework_helper(name: &str) -> Option<&'static FrameworkHelper> {
    FRAMEWORK_HELPERS
        .iter()
        .find(|helper| helper.name == name)
}

/// One name that both the native catalogue and the Lua `tags.*` set own.
///
/// The ruling is the framework's own: a script command whose name has a
/// `tags.<name>` handler is rewritten into `calllua tags.<name>`
/// (`system/adv/mainloop.lua:186-191`), so the Lua handler runs first and its
/// return value decides. `1` consumes the command; `0` lets the native handler
/// run. A queued tag (`e:tag`) is a native request the Lua side already issued,
/// so it dispatches natively — `syswait` queues `{"wait"}` from inside
/// `tags.wait`, which would otherwise re-enter that handler forever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DualTag {
    pub name: &'static str,
    /// Native handler the engine constructor (RVA 0x148a70) registers.
    pub native: &'static str,
    /// The framework's handler and where it is defined.
    pub lua: &'static str,
    /// What that handler returns and what the return means.
    pub decision: &'static str,
}

/// The six names both tables own, with the static evidence that settles them.
pub const DUAL_PRECEDENCE: &[DualTag] = &[
    DualTag {
        name: "call",
        native: "0x157ad0",
        lua: "system/adv/system.lua:298 `function tags.call(e, param)`",
        decision: "returns 0 unless `cond` evaluates false, which returns 1 to skip the call; \
                   a 0 return lets the native label call run",
    },
    DualTag {
        name: "goto",
        native: "0x157230",
        lua: "system/extend/script.lua:109 `function tags.goto(e, p) gotoScript(p) return 1`",
        decision: "returns 1 unconditionally after `gotoScript`, so the native entry is \
                   unreachable from the framework path",
    },
    DualTag {
        name: "jump",
        native: "0x1577a0",
        lua: "system/adv/system.lua:287 `function tags.jump(e, param)`",
        decision: "returns 0 unless `cond` evaluates false, which returns 1 to skip the jump; \
                   a 0 return lets the native label jump run",
    },
    DualTag {
        name: "stop",
        native: "0x157690",
        lua: "system/adv/system.lua:268 `function tags.stop(e, param)`",
        decision: "returns 0 normally and 1 only to cancel a high-speed skip (`exskip`); \
                   a 0 return lets the native stop run",
    },
    DualTag {
        name: "trans",
        native: "0x172830",
        lua: "system/adv/system.lua:248 `function tags.trans(e, param)`",
        decision: "runs `trans(param)` or queues `{\"trans\"}` and returns 1; returns 0 only \
                   when the parameters name neither a fade/coma nor a type, which lets the \
                   native transition run",
    },
    DualTag {
        name: "wait",
        native: "0x15c480",
        lua: "system/adv/func.lua:466 `function tags.wait(e, p) eqwait(p) return 1`",
        decision: "returns 1 unconditionally after queueing `wait{time=…}`; the native wait \
                   is reached through the queue, which is why a queued tag skips the filter",
    },
];

/// Looks up a native tag name: the contiguous table first, then the six names
/// the constructor registers beside it.
pub fn native_tag(name: &str) -> Option<&'static Entry> {
    NATIVE_TAGS
        .iter()
        .chain(EXTRA_TAGS)
        .find(|entry| entry.name == name)
}

/// Looks up a `CLua` method the static table holds.
pub fn static_method(name: &str) -> Option<&'static Entry> {
    CLUA_METHODS.iter().find(|entry| entry.name == name)
}

/// Looks up a `CLua` method the scripts call but the static table omits.
pub fn off_table_method(name: &str) -> Option<&'static Entry> {
    OFF_TABLE_METHODS.iter().find(|entry| entry.name == name)
}

/// Looks up any `CLua` method: static table first, then the off-table names.
pub fn method(name: &str) -> Option<&'static Entry> {
    static_method(name).or_else(|| off_table_method(name))
}

/// Looks up an `.ast` command name.
pub fn ast_command(name: &str) -> Option<&'static Entry> {
    AST_COMMANDS.iter().find(|entry| entry.name == name)
}

/// Used-surface names that have no inventory row.
///
/// The empty result is the coverage claim: every name the sample's boot chain
/// and framework are known to reach is either handled, refused or open, and
/// never silently missing.
pub fn missing_used_names() -> Vec<(Namespace, &'static str)> {
    let mut missing = Vec::new();
    for name in USED_TAGS {
        if native_tag(name).is_none() {
            missing.push((Namespace::Tag, *name));
        }
    }
    for name in USED_METHODS {
        if method(name).is_none() {
            missing.push((Namespace::Method, *name));
        }
    }
    for entry in AST_COMMANDS {
        if ast_command(entry.name).is_none() {
            missing.push((Namespace::AstCommand, entry.name));
        }
    }
    for used in USED_SURFACE {
        let known = match used.namespace {
            Namespace::Tag => native_tag(used.name).is_some(),
            Namespace::Method => method(used.name).is_some(),
            Namespace::AstCommand => ast_command(used.name).is_some(),
        };
        if !known {
            missing.push((used.namespace, used.name));
        }
    }
    missing
}

/// Policy category for an entry pinned on `Route::Unsupported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnsupportedPolicy {
    /// Network request or HTTP response injection.
    Network,
    /// Spawning an external browser or shell process.
    ExternalProcess,
    /// Platform storefront or trophy service.
    Storefront,
    /// Platform-specific native API (PS Vita SCE or OE).
    PlatformApi,
    /// Third-party middleware (NIS).
    Middleware,
    /// Capability outside the shared HostServices / ClientStorage contract.
    HostContract,
    /// Native tag body shadowed unconditionally by the Lua framework path.
    ShadowedUnreachable,
}

impl UnsupportedPolicy {
    /// Canonical lowercase label matching `docs/native-api/artemis.md`.
    pub const fn label(self) -> &'static str {
        match self {
            UnsupportedPolicy::Network => "network",
            UnsupportedPolicy::ExternalProcess => "external-process",
            UnsupportedPolicy::Storefront => "storefront",
            UnsupportedPolicy::PlatformApi => "platform-api",
            UnsupportedPolicy::Middleware => "middleware",
            UnsupportedPolicy::HostContract => "host-contract",
            UnsupportedPolicy::ShadowedUnreachable => "shadowed-unreachable",
        }
    }
}

/// Machine-checkable policy refusal entry paired with `Route::Unsupported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedEntry {
    pub namespace: Namespace,
    pub name: &'static str,
    pub policy: UnsupportedPolicy,
    pub rationale: &'static str,
}

/// Pinned policy refusal whitelist matching every `Route::Unsupported` row.
///
/// Covers all 19 current `Route::Unsupported` entries across `NATIVE_TAGS` (14)
/// and `CLUA_METHODS` (5); `save`/`load` (`ClientSave`) and
/// `setonvideofinish`/`delonvideofinish` (`Control`) moved out of
/// `Route::Unsupported` earlier and remain excluded here.
pub const UNSUPPORTED_WHITELIST: &[UnsupportedEntry] = &[
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "goto",
        policy: UnsupportedPolicy::ShadowedUnreachable,
        rationale: "shadowed by the framework's own `tags.goto` (system/extend/script.lua:109 returns 1 unconditionally); the native body 0x157230 is unreachable from the framework path and no corpus site queues `goto`",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "dialog",
        policy: UnsupportedPolicy::HostContract,
        rationale: "handler 0x1590d0 builds a modal text-field dialog (attributes `varname`, `textfield`, `textfieldsize`, `message`, `title`); HostServices publishes no modal dialog surface",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "openbrowser",
        policy: UnsupportedPolicy::ExternalProcess,
        rationale: "external browser process",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "scein",
        policy: UnsupportedPolicy::PlatformApi,
        rationale: "PS Vita SCE platform API",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "sceout",
        policy: UnsupportedPolicy::PlatformApi,
        rationale: "PS Vita SCE platform API",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "lyshader",
        policy: UnsupportedPolicy::HostContract,
        rationale: "D3DX9 custom shader profile has no shared shader path",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "lydrag",
        policy: UnsupportedPolicy::HostContract,
        rationale: "handler 0x16b940 resolves `id` and calls the node method at vtable +0x88 (the native editor's drag handle); the adapter has no pointer-drag editor surface, and both corpus sites are commented out",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "lyedit",
        policy: UnsupportedPolicy::HostContract,
        rationale: "handler 0x16ba90 reads `id` and hands the tag map to the node method at vtable +0x110, which consumes `mode` (add/multiply/negative) and `color`; the shared sprite carries one multiply tint, so no blend-mode or layer-colour destination exists",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "vibrate",
        policy: UnsupportedPolicy::HostContract,
        rationale: "device vibration outside the host contract",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "file",
        policy: UnsupportedPolicy::HostContract,
        rationale: "handler 0x17d550 dispatches on `command`: `copy` (`src`, `dst`), `delete` (`target`), cache clear; the corpus uses `delete` only (system/adv/fileio.lua:91,276), and deleting under the game install is outside the service contract -- ClientStorage is the only write authority",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "httpget",
        policy: UnsupportedPolicy::Network,
        rationale: "network request",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "httppost",
        policy: UnsupportedPolicy::Network,
        rationale: "network request",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "purchase",
        policy: UnsupportedPolicy::Storefront,
        rationale: "storefront platform service",
    },
    UnsupportedEntry {
        namespace: Namespace::Tag,
        name: "trophy",
        policy: UnsupportedPolicy::Storefront,
        rationale: "trophy platform service",
    },
    UnsupportedEntry {
        namespace: Namespace::Method,
        name: "setHttpResponse",
        policy: UnsupportedPolicy::Network,
        rationale: "network response injection",
    },
    UnsupportedEntry {
        namespace: Namespace::Method,
        name: "callShellExecute",
        policy: UnsupportedPolicy::ExternalProcess,
        rationale: "external process",
    },
    UnsupportedEntry {
        namespace: Namespace::Method,
        name: "initNis",
        policy: UnsupportedPolicy::Middleware,
        rationale: "NIS middleware",
    },
    UnsupportedEntry {
        namespace: Namespace::Method,
        name: "writeClipboard",
        policy: UnsupportedPolicy::HostContract,
        rationale: "host clipboard write outside the service contract",
    },
    UnsupportedEntry {
        namespace: Namespace::Method,
        name: "callOeAPI",
        policy: UnsupportedPolicy::PlatformApi,
        rationale: "platform API",
    },
];

/// Looks up a pinned policy refusal record by namespace and name.
pub fn unsupported_policy(namespace: Namespace, name: &str) -> Option<&'static UnsupportedEntry> {
    UNSUPPORTED_WHITELIST
        .iter()
        .find(|entry| entry.namespace == namespace && entry.name == name)
}

/// Validates bidirectional parity between `Route::Unsupported` rows and the whitelist.
pub fn validate_unsupported_whitelist(
    rows: &[Row],
    whitelist: &[UnsupportedEntry],
) -> Result<(), String> {
    for (idx, item) in whitelist.iter().enumerate() {
        if item.rationale.trim().is_empty() {
            return Err(format!(
                "whitelist entry `{:?}::{}` has empty rationale",
                item.namespace, item.name
            ));
        }
        if whitelist[..idx]
            .iter()
            .any(|prev| prev.namespace == item.namespace && prev.name == item.name)
        {
            return Err(format!(
                "duplicate whitelist entry `{:?}::{}`",
                item.namespace, item.name
            ));
        }
    }

    for row in rows {
        if row.entry.route.state() != State::Unsupported {
            continue;
        }
        let reason = row.entry.route.reason().unwrap_or("").trim();
        if reason.is_empty() {
            return Err(format!(
                "unreasoned Route::Unsupported `{:?}::{}`",
                row.namespace, row.entry.name
            ));
        }
        let Some(pinned) = whitelist
            .iter()
            .find(|entry| entry.namespace == row.namespace && entry.name == row.entry.name)
        else {
            return Err(format!(
                "unlisted Route::Unsupported `{:?}::{}`",
                row.namespace, row.entry.name
            ));
        };
        if pinned.rationale != reason {
            return Err(format!(
                "rationale mismatch for `{:?}::{}`",
                row.namespace, row.entry.name
            ));
        }
    }

    for pinned in whitelist {
        let Some(row) = rows
            .iter()
            .find(|row| row.namespace == pinned.namespace && row.entry.name == pinned.name)
        else {
            return Err(format!(
                "whitelist entry `{:?}::{}` missing from inventory",
                pinned.namespace, pinned.name
            ));
        };
        if row.entry.route.state() != State::Unsupported {
            return Err(format!(
                "whitelist entry `{:?}::{}` is {:?}, not Unsupported",
                pinned.namespace,
                pinned.name,
                row.entry.route.state()
            ));
        }
    }

    Ok(())
}

/// Terminal disposition of one named delivery gap in the Artemis playable loop
/// (`tests/test_delivery_path.py::artemis_steps`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapDisposition {
    /// Implemented by the adapter or its Lua framework chain; the string is
    /// the engine-side evidence (handler, tag route, capability).
    Implemented(&'static str),
    /// The original game/path has no such surface; the string is the script or
    /// table evidence.
    Absent(&'static str),
    /// Still an unadjudicated gap: rejected by [`validate_playable_gaps`].
    Open(&'static str),
}

/// One named playable-loop gap and its terminal disposition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayableGap {
    pub sid: &'static str,
    pub disposition: GapDisposition,
}

/// The 16 Artemis delivery gaps reviewed for M2 leaf 05.6.
///
/// The list mirrors `artemis_steps()` in `tests/test_delivery_path.py`; every
/// row is implemented on the engine/Lua side or evidenced as absent in the
/// original game, and no row stays `Open`.
pub const PLAYABLE_GAPS: &[PlayableGap] = &[
    PlayableGap {
        sid: "up",
        disposition: GapDisposition::Implemented(
            "advkey key 38 (VK_UP) adv=SBACK -> adv_s_back -> call_ui('sceneback', true) -> system/ui.asb label sceneback -> sbck_init; KEY_BINDINGS 38=UP and pump_input setonpush delivery (test artemis_playable_direction_keys_deliver_pushes)",
        ),
    },
    PlayableGap {
        sid: "down",
        disposition: GapDisposition::Implemented(
            "advkey key 40 (VK_DOWN) adv=CLICK -> adv_click (flg.exclick=124) -> vsync overrideKey -> @ release; KEY_BINDINGS 40=DOWN; test artemis_playable_direction_keys_deliver_pushes",
        ),
    },
    PlayableGap {
        sid: "left",
        disposition: GapDisposition::Implemented(
            "advkey key 37 (VK_LEFT) adv=QSAVE -> adv_qsave -> dialog('qsave') -> dialog_exit -> sv.quicksave -> system/save.asb -> save tag writes BOWS slot + saveg.dat + system.dat through ClientStorage Mount::Save",
        ),
    },
    PlayableGap {
        sid: "right",
        disposition: GapDisposition::Implemented(
            "advkey key 39 (VK_RIGHT) adv=QLOAD -> adv_qload -> quickloadCheck -> dialog('qload') -> sv.quickload -> ui.asb load -> load tag reads the containers through ClientStorage Mount::Save",
        ),
    },
    PlayableGap {
        sid: "modal-overlay",
        disposition: GapDisposition::Implemented(
            "framework confirm modal: system/adv/dialog.lua dialog_main builds csvbtn3 yes/no buttons and system/ui.asb label dialog; engine primitives lyc/lyprop/lyevent click pump/chgmsg/print/lydel",
        ),
    },
    PlayableGap {
        sid: "save",
        disposition: GapDisposition::Implemented(
            "surrogate TAB presses VK_F7 SAVE (host_map::SURROGATE_KEYS 118) -> adv_save -> open_ui('save') -> save_init -> slot dialog('save') -> save.asb -> save tag (Route::ClientSave, Machine::write_save/store_save)",
        ),
    },
    PlayableGap {
        sid: "load",
        disposition: GapDisposition::Implemented(
            "surrogate SHIFT presses VK_F8 LOAD (119) and title 读取 -> adv_load -> open_ui('load') -> load_init -> slot dialog('load') -> ui.asb load -> load tag (Machine::load_save/load_container_files, onLoad restore)",
        ),
    },
    PlayableGap {
        sid: "quicksave",
        disposition: GapDisposition::Implemented(
            "LEFT=adv_qsave -> dialog('qsave') confirm -> sv.quicksave -> system/save.asb save label -> sv.save writes savess/takess captures and the save tag (Route::ClientSave)",
        ),
    },
    PlayableGap {
        sid: "quickload",
        disposition: GapDisposition::Implemented(
            "RIGHT=adv_qload -> quickloadCheck -> dialog('qload') -> sv.quickload -> sv.load -> ui.asb load -> load tag, then ui.asb load_next -> system/script.asb click2",
        ),
    },
    PlayableGap {
        sid: "backlog",
        disposition: GapDisposition::Implemented(
            "adv_backlog -> open_ui('blog') -> blog_init/view_backlog draws log.stack through chgmsg/print/lyc/lyprop/lyevent; Route::Control backlog/backloglayer + message containers; F1(112) in KEY_BINDINGS and advkey.def",
        ),
    },
    PlayableGap {
        sid: "auto",
        disposition: GapDisposition::Implemented(
            "automode tag + exec command=automode toggle Machine::flags.automode; Machine::advance_auto_modes releases the @ click wait while engaged (one per step); stopbyclick press fires AutomodeOut; exec fires AutomodeIn/Out callbacks",
        ),
    },
    PlayableGap {
        sid: "skip",
        disposition: GapDisposition::Implemented(
            "skip tag + exec command=skip toggle Machine::flags.skip; advance_auto_modes releases @ while engaged; keyconfig role 14 CTRL fires ControlSkipIn/Out and holds Machine::control_skip; transitions/videos skip while engaged",
        ),
    },
    PlayableGap {
        sid: "return_title",
        disposition: GapDisposition::Implemented(
            "save screen/menu bt_title -> adv_title -> dialog('title') -> sv.go_title -> jump ui.asb go_title -> alldelete/saving/syssave/reset; Machine reset reloads the boot script and clears transient state",
        ),
    },
    PlayableGap {
        sid: "choice",
        disposition: GapDisposition::Implemented(
            "system/adv/select.lua select_init/select_text/select_start builds the choice buttons through lyc2/lyevent/chgmsg/print; AST_COMMANDS select (Route::LuaSide, 17 corpus uses) and select_click/select_clicknext",
        ),
    },
    PlayableGap {
        sid: "page",
        disposition: GapDisposition::Absent(
            "the original game has no independent page key: the message window wraps through rt2 (system/adv/message.lua:166-168; Machine::break_text_line implements the rt handler), and PAGE_UP(33)/PAGE_DOWN(34) adv rows are BACKLOG/CLICK (csv_android.tbl:274-275), not a paginator",
        ),
    },
    PlayableGap {
        sid: "transition",
        disposition: GapDisposition::Implemented(
            "trans/uitrans script tags with input skip: Machine::advance_transition clears on frame_push or skip mode when allow_skip holds; trans type 1 fade and type 2 rule/vague are Route::Control handler 0x172830",
        ),
    },
];

/// Rejects any `Open` row, empty evidence/reason, or duplicate sid in a
/// playable-gap ledger. The M2 single-layer gate accepts only terminal rows.
pub fn validate_playable_gaps(gaps: &[PlayableGap]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for gap in gaps {
        if !seen.insert(gap.sid) {
            return Err(format!("duplicate playable gap `{}`", gap.sid));
        }
        match gap.disposition {
            GapDisposition::Open(reason) => {
                return Err(format!("open playable gap `{}`: {reason}", gap.sid));
            }
            GapDisposition::Implemented(evidence) if evidence.trim().is_empty() => {
                return Err(format!("implemented playable gap `{}` has no evidence", gap.sid));
            }
            GapDisposition::Absent(reason) if reason.trim().is_empty() => {
                return Err(format!("absent playable gap `{}` has no reason", gap.sid));
            }
            _ => {}
        }
    }
    Ok(())
}
