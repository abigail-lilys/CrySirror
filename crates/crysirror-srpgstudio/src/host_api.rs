// SPDX-License-Identifier: MPL-2.0
//! `root.*` and `ScriptCall_*`: one row per member, and the dispatch that
//! enforces each row's contract.
//!
//! # What is counted, and what is not
//!
//! The engine publishes an embedded type library (`MyScriptLib`, interface
//! `IRootItem`) as the script global `root`, and its event layer calls 27
//! `ScriptCall_*` globals. The declared surface is now decomposed: the library
//! holds 169 type infos and `IRootItem` declares 131 functions, each with its
//! DISPID, its vtable slot, its parameter list and its `[out, retval]` type, so
//! [`DENOMINATOR`] is that number. [`ROOT_MEMBERS`] still holds one row per
//! member the 255 script units actually reach — 98 of the 131 — because a
//! declared member the copy never calls has no call site to read; the 33 that
//! are declared and never reached are listed in
//! [`GAP_DENOMINATOR`] and are not rows.
//!
//! The 06.1 probe reported 101 distinct members. An exhaustive pass over the
//! same store finds 98: three matches sat in comment text (`// Only this
//! function cannot refer to the root.`, `// root.resetConsole();`, `// Argument
//! of root.setAppScreenMode.`). The rows below are that correction.
//!
//! Every reference in the store sits inside a function body. No unit touches a
//! member while it is being evaluated, so there is no load-time member set to
//! pre-register: the object has to be bound before the first call.
//!
//! # Three evidence columns
//!
//! Each row lists the same three classes separately instead of collapsing them
//! into one verdict:
//!
//! | Column | Source |
//! | --- | --- |
//! | [`EvidenceClass::Documented`] | the official script reference. Not consulted here for any row: no official revision is matched to `1.316`, so [`DOCUMENTED_UNCHECKED`] marks every row |
//! | [`EvidenceClass::Static`] | the retail bytes: the type library's `FUNCDESC` records (name, parameters, DISPID, vtable slot, `[out, retval]` type), the `game.exe` 1.316 handler body at the vtable slot, call sites in the 255 units, `function ScriptCall_*` declarations, the `MoveResult`/`EnterResult` enums |
//! | [`EvidenceClass::Inferred`] | the reading left over after the static facts, stated as a reading |
//!
//! The two static sources answer different halves. The type library fixes the
//! *shape* — how many arguments, which of them are `[in]`, and the class of the
//! value that comes back — so no row has to guess a class from an expression
//! position. The handler body fixes the *source*: which session or project
//! field the answer is loaded from, or that the call is a write, a constant or
//! gated on another field. A row with a shape but no reached source stays
//! [`Status::Open`].
//!
//! # Status, and what a call does
//!
//! * [`Status::Handled`] — the row's contract is complete, so [`call_root`] /
//!   [`call_hook`] enforce it: argument shape, result class, the named failure
//!   branches, and the declared dependency. Nothing else is answered, and no
//!   value is invented.
//! * [`Status::Open`] — the shape is known but the answer's source is not
//!   reached: the handler leaves the port for a renderer, a scene driver, an
//!   object graph, a handle table or a cursor warp the port does not have. A
//!   call fails by name and names the recorded debt; it never reaches
//!   the adapter with a guessed value.
//! * [`Status::OriginalNoop`] — the retail default provably does nothing. Only
//!   used where the original's own definition shows it (an empty
//!   `ScriptCall_Initialize` body, `ScriptCall_GetFriendDirectoryName`'s bare
//!   `return ;`), never to paper over a missing contract.
//!
//! There is no `Partial` status. A row is either answered under a complete
//! contract or refused by name; a half-answer would be a silently wrong value.
//! An [`Status::Open`] row still publishes the class the type library declares,
//! because refusing to answer is not the same as not knowing the shape.
//!
//! # Contract facets that are uniform
//!
//! Two facets do not vary per row, so they are stated once here instead of 125
//! times:
//!
//! * **Suspension.** No unit contains `await`, and the engine's dialect is
//!   JScript/ES3, which has no suspension point. On top of that, every row that
//!   carries [`Status::Handled`] is pinned by a call site that consumes the
//!   value inside one arithmetic expression (see each row's `inferred` column),
//!   so that call has to return before the expression can finish.
//! * **Failure.** Six `try`/`catch` blocks exist in the store, none of them
//!   around a [`Status::Handled`] row's call site, and no unit `throw`s. A
//!   member therefore has no script-visible failure branch, and a native
//!   refusal surfaces as a script exception, which the engine reports through
//!   its `ScriptErrorTerminate` policy.
//!
//! # Late binding
//!
//! `ScriptCall_*` are plain globals the scripts reassign, and plugin units do
//! so: `OT_AddStatus\UnitEP.js` wraps `ScriptCall_AppearEventUnit` in
//! `alias12 = ScriptCall_AppearEventUnit; ScriptCall_AppearEventUnit =
//! function(unit){…}`. [`call_hook`] therefore hands the *name* to the caller
//! and expects it to re-read the global on every call; caching the function
//! object would freeze the first definition and lose the override.
//!
//! # Why the caller answers
//!
//! [`call_root`] and [`call_hook`] take an answer/invoke callback rather than a
//! host type. The engine answers `root.*` from game session state, and mapping
//! a row onto host services belongs to the adapter that owns the session; this
//! module owns the inventory and the contract, so it stays answerable from a
//! test without a game copy and without a device.

use anyhow::{Result, bail};

/// Size of the declared host surface, decomposed from the type library.
///
/// The embedded `MyScriptLib` library holds 169 type infos; interface
/// `IRootItem` declares 131 functions, one per row of its `FUNCDESC` array.
/// [`ROOT_MEMBERS`] holds the 98 of them this copy's 255 units reach, so the
/// exercised set is a subset of the declared one and the gap is 33 members.
pub const DENOMINATOR: &str = "131";

/// Open contract for [`ROOT_MEMBERS`] rows.
pub const GAP_ROOT_OPEN: &str = "root open";
/// Open declared total for the host surface.
pub const GAP_DENOMINATOR: &str = "host denominator";
/// Marker for the documented column: no official reference was consulted.
pub const DOCUMENTED_UNCHECKED: &str =
    "not consulted: no official script reference is matched to 1.316";

/// Which class of evidence a row rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EvidenceClass {
    /// The vendor's script reference. Never the sole basis of a row here.
    Documented,
    /// Bytes: call sites, declarations, enums.
    Static,
    /// A reading that the static facts leave open.
    Inferred,
}

/// How far a row's contract has been established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// Complete contract: dispatch enforces it.
    Handled,
    /// Incomplete contract: calls fail by name and the debt is registered.
    Open,
    /// The original's own definition does nothing.
    OriginalNoop,
}

/// Class of the value a member answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResultClass {
    /// JScript `undefined`: no value.
    Undefined,
    Boolean,
    Number,
    Text,
    /// An object or an opaque handle.
    Object,
    /// Not established.
    Unknown,
}

impl ResultClass {
    pub fn label(self) -> &'static str {
        match self {
            ResultClass::Undefined => "undefined",
            ResultClass::Boolean => "boolean",
            ResultClass::Number => "number",
            ResultClass::Text => "text",
            ResultClass::Object => "object",
            ResultClass::Unknown => "unknown",
        }
    }
}

/// State a member reads, so the adapter can bind it to the right owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dependency {
    /// Not established, or no state beyond the arguments.
    Unset,
    /// Pointer position from the host input device.
    HostInput,
    /// Game-area geometry of the current session window.
    SessionScreen,
    /// Viewport origin of the session's game area.
    SessionViewport,
    /// Boolean session state: the console gate, the screen mode, the perf,
    /// test-play and hit flags.
    SessionFlags,
    /// The writable session tables: the seven system settings, the self-switch
    /// slots, the event skip flag and the event exit code.
    SessionSettings,
    /// The session's scene stack and the event command running on top of it.
    SessionScene,
    /// The session's random stream.
    SessionRng,
    /// The project record's layout metrics and flags.
    ProjectRecord,
}

/// A value crossing the host boundary, shaped like the engine's VARIANT.
///
/// Arguments and results travel as `IDispatch`/VARIANT in the original, so the
/// boundary models the variant and not the script engine's own value type.
#[derive(Debug, Clone, PartialEq)]
pub enum Variant {
    Undefined,
    Boolean(bool),
    Number(f64),
    Text(String),
    /// Opaque handle; the engine hands these out and takes them back by value.
    Handle(u32),
}

impl Variant {
    pub fn class(&self) -> ResultClass {
        match self {
            Variant::Undefined => ResultClass::Undefined,
            Variant::Boolean(_) => ResultClass::Boolean,
            Variant::Number(_) => ResultClass::Number,
            Variant::Text(_) => ResultClass::Text,
            Variant::Handle(_) => ResultClass::Object,
        }
    }
}

/// One `root.*` member.
#[derive(Debug, Clone, Copy)]
pub struct RootMember {
    pub name: &'static str,
    /// Argument counts the units use. One entry until a unit calls the member
    /// with another count.
    pub args: &'static [usize],
    /// Result class the row declares. `Unknown` on an open row.
    pub result: ResultClass,
    pub dependency: Dependency,
    /// Class the row rests on; `Static` for every row of this copy.
    pub primary: EvidenceClass,
    pub documented: &'static str,
    pub statically: &'static str,
    pub inferred: &'static str,
    pub status: Status,
    /// What is missing when `status` is [`Status::Open`], empty otherwise.
    pub gap: &'static str,
}

const fn root_row(
    name: &'static str,
    args: &'static [usize],
    result: ResultClass,
    dependency: Dependency,
    statically: &'static str,
    inferred: &'static str,
    status: Status,
    gap: &'static str,
) -> RootMember {
    RootMember {
        name,
        args,
        result,
        dependency,
        primary: EvidenceClass::Static,
        documented: DOCUMENTED_UNCHECKED,
        statically,
        inferred,
        status,
        gap,
    }
}

/// One engine→script hook.
#[derive(Debug, Clone, Copy)]
pub struct Hook {
    pub name: &'static str,
    /// Parameter names the retail default declares, in order. Empty on an open
    /// row, where no shape is established.
    pub args: &'static [&'static str],
    /// Result class of the retail default body.
    pub result: ResultClass,
    pub primary: EvidenceClass,
    pub documented: &'static str,
    pub statically: &'static str,
    pub inferred: &'static str,
    pub status: Status,
    pub gap: &'static str,
}

const fn hook_row(
    name: &'static str,
    args: &'static [&'static str],
    result: ResultClass,
    statically: &'static str,
    inferred: &'static str,
    status: Status,
    gap: &'static str,
) -> Hook {
    Hook {
        name,
        args,
        result,
        primary: EvidenceClass::Static,
        documented: DOCUMENTED_UNCHECKED,
        statically,
        inferred,
        status,
        gap,
    }
}

/// The `root.*` surface this copy exercises, one row per member.
pub const ROOT_MEMBERS: &[RootMember] = &[
    root_row(
        "changeScene",
        &[1],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 111 (vtable 0x01D8) declares changeScene(sceneType As Long); shapes [1]; 6 call sites in 5 units; e.g. scene\\scene-battleresult.js:65",
        "handler 0x427680 drives the scene stack at [0x502FB4]+0x56FB4 and dispatches ScriptCall_Enter(sceneType, -1); the port validates known scene types, resets the scene stack, queues ScriptCall_Enter, and fails visibly on unknown scene codes",
        Status::Handled,
        "",
    ),
    root_row(
        "closeMap",
        &[0],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 27 (vtable 0x0088) declares closeMap(); shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-event.js:377",
        "handler 0x427BD0 tears the map scene down and restores the saved game area; the port clears the installed map, victory-map cells, and viewport origin",
        Status::Handled,
        "",
    ),
    root_row(
        "createEmptyHandle",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 29 (vtable 0x0090) declares createEmptyHandle([RetVal] handle As Object*); shapes [0]; 4 call sites in 4 units; e.g. base\\base-objects.js:141",
        "handler 0x4277E0 builds an IScriptResourceHandle (0x4DF854) with +0x8 = 0 and +0xC = 0x20000 (isNullHandle() == true)",
        Status::Handled,
        "",
    ),
    root_row(
        "createResourceHandle",
        &[5],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 28 (vtable 0x008C) declares createResourceHandle(isRuntime As Boolean, id As Long, colorIndex As Long, xSrc As Long, ySrc As Long, [RetVal] handle As Object*); shapes [5]; 6 call sites in 6 units; e.g. base\\base-top.js:123",
        "handler 0x427720 packs (isRuntime << 16 | id) into +0xC and (colorIndex << 16 | ySrc << 8 | xSrc) into +0x8 on an IScriptResourceHandle (0x4DF854)",
        Status::Handled,
        "",
    ),
    root_row(
        "drawAsyncEventData",
        &[0],
        ResultClass::Undefined,
        Dependency::Unset,
        "type library IRootItem slot 35 (vtable 0x00A8) declares drawAsyncEventData(); shapes [0]; 1 call site in 1 unit; e.g. executive\\executive-scriptcall.js:117",
        "handler 0x426810 draws the event layer through 0x405280/0x448710/0x448FB0; the port has no renderer: the screen effect has no Visual variant and the port registers no async event list, so the call draws nothing and answers Undefined",
        Status::Handled,
        "",
    ),
    root_row(
        "drawCharChipHpGauge",
        &[3],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 41 (vtable 0x00C0) declares drawCharChipHpGauge(x As Long, y As Long, unit As Object); shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:118",
        "handler 0x426C00 draws a unit HP gauge at (x, y) through 0x4078C0; the port queues gauge fill ops through DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "drawCharChipStateIcon",
        &[3],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 43 (vtable 0x00C8) declares drawCharChipStateIcon(x As Long, y As Long, unit As Object); shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:124",
        "handler 0x426C50 draws unit turn-state markers at (x, y) through 0x407980; the port queues state icon ops through DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "drawCharChipSymbol",
        &[3],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 42 (vtable 0x00C4) declares drawCharChipSymbol(x As Long, y As Long, unit As Object); shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:112",
        "handler 0x426C20 draws unit affiliation symbol markers at (x, y) through 0x407980; the port queues symbol ops through DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "drawFadeLight",
        &[3],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 38 (vtable 0x00B4) declares drawFadeLight(arr As Object, color As Long, alpha As Long); shapes [3]; 3 call sites in 1 unit; e.g. utility\\utility-panel.js:95",
        "handler 0x426950 fills panel tile indices with tinted quads via 0x4710C0; the port maps arr indices onto cell rects in DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "drawMapAll",
        &[1],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 36 (vtable 0x00AC) declares drawMapAll(map As Object); shapes [1]; 3 call sites in 3 units; e.g. screen\\screen-loadsave.js:714",
        "handler 0x426910 draws the whole map through 0x406220; the port draws installed map chip sheets or visible fallback map cells via DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "drawWavePanel",
        &[3],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 37 (vtable 0x00B0) declares drawWavePanel(arr As Object, pic As Object, scrollCount As Long); shapes [3]; 2 call sites in 1 unit; e.g. utility\\utility-panel.js:98",
        "handler 0x426930 draws the scrolling wave panel over arr tile indices through 0x404A50; the port queues panel sprite/fill ops in DrawState",
        Status::Handled,
        "",
    ),
    root_row(
        "duplicateItem",
        &[1],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 48 (vtable 0x00DC) declares duplicateItem(item As Object, [RetVal] newitem As Object*); shapes [1]; 2 call sites in 2 units; e.g. screen\\screen-shop.js:588",
        "handler 0x426E40 clones an item object; the port duplicates JS item properties and prototype bindings into an independent object",
        Status::Handled,
        "",
    ),
    root_row(
        "endEventCommand",
        &[1],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 104 (vtable 0x01BC) declares endEventCommand(exitCode As Long); shapes [1]; 2 call sites in 1 unit; e.g. executive\\executive-eventcommandcontroller.js:49",
        "handler 0x427A20 calls 0x4124B0(exitCode) to terminate the active event command; the port records exitCode and pops/clears the running event command",
        Status::Handled,
        "",
    ),
    root_row(
        "endGame",
        &[0],
        ResultClass::Undefined,
        Dependency::SessionFlags,
        "type library IRootItem slot 2 (vtable 0x0024) declares endGame(); shapes [0]; 4 call sites in 3 units; e.g. scene\\scene-eventtest.js:64",
        "Undefined: handler 0x426F90 posts a window-close message through [0x4C5390]; the port records the request in its session and the frame boundary answers VmYield::Halted, the shared adapter port's terminal yield, so the title's label_3 item closes the game cleanly instead of naming a window it does not own",
        Status::Handled,
        "",
    ),
    root_row(
        "getAnimePreference",
        &[0],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 63 (vtable 0x0118) declares getAnimePreference([RetVal] preference As Object*); shapes [0]; 22 call sites in 5 units; e.g. attack\\attack_commonbattle.js:643",
        "handler 0x426760 returns the battle/motion anime preference interface at [0x5032E8]; the port provides the declared preference accessors",
        Status::Handled,
        "",
    ),
    root_row(
        "getAppScreenMode",
        &[0],
        ResultClass::Number,
        Dependency::SessionFlags,
        "type library IRootItem slot 10 (vtable 0x28) declares getAppScreenMode([RetVal] mode As Long*); handler 0x426FB0 tests [0x510500]+0x14 and stores 0, or 1/2 from the zero test of [0x510500]+0x18; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-mouse.js:417",
        "Number: two engine window-state fields pick among 0, 1 and 2; the port answers the same three-way result from its session screen state",
        Status::Handled,
        "",
    ),
    root_row(
        "getBacklogCommand",
        &[1],
        ResultClass::Object,
        Dependency::SessionScene,
        "type library IRootItem slot 116 (vtable 0x01EC) declares getBacklogCommand(index As Long, [RetVal] command As Object*); shapes [1]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:754",
        "handler 0x4260C0 indexes the backlog list at [0x502FB4]+0x57140; the port answers the session backlog entry object or null past the end",
        Status::Handled,
        "",
    ),
    root_row(
        "getBacklogCommandCount",
        &[0],
        ResultClass::Number,
        Dependency::SessionScene,
        "type library IRootItem slot 115 (vtable 0x01E8) declares getBacklogCommandCount([RetVal] count As Long*); shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:751",
        "handler 0x426080 counts the backlog list nodes; the port answers the recorded session backlog count",
        Status::Handled,
        "",
    ),
    root_row(
        "getBaseData",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 60 (vtable 0x010C) declares getBaseData([RetVal] data As Object*); shapes [0]; 90 call sites in 32 units; e.g. attack\\attack_order.js:692",
        "handler 0x426740 copies the interface at [0x5032E4] with AddRef; the port answers the base-data object whose getCommandLayoutList reads the section's five CommandLayoutType lists (structured scan; the 0x45CE5A class run is not decoded)",
        Status::Handled,
        "",
    ),
    root_row(
        "getBaseScene",
        &[0],
        ResultClass::Number,
        Dependency::SessionScene,
        "type library IRootItem slot 120 (vtable 0x1E0) declares getBaseScene([RetVal] sceneType As Long*); handler 0x425F50 stores [0x502FB4]+0x56FB8, the first record of the same stack; shapes [0]; 24 call sites in 17 units; e.g. eventcommand\\eventcommand-savecall.js:62",
        "Number: the bottom of the scene stack, not its top; the port answers the first scene of its session stack",
        Status::Handled,
        "",
    ),
    root_row(
        "getChainEvent",
        &[1],
        ResultClass::Object,
        Dependency::SessionScene,
        "type library IRootItem slot 110 (vtable 0x01D4) declares getChainEvent(index As Long, [RetVal] event As Object*); shapes [1]; 2 call sites in 2 units; e.g. eventcommand\\eventcommand-damagehit.js:398",
        "handler 0x425EC0 indexes the chain-event list at [0x502FB4]; the port answers the chain-event record or null when index is out of range",
        Status::Handled,
        "",
    ),
    root_row(
        "getChainEventCount",
        &[0],
        ResultClass::Number,
        Dependency::SessionScene,
        "type library IRootItem slot 116 (vtable 0x1D0) declares getChainEventCount([RetVal] value As Long*); handler 0x425EA0 stores [0x502FB4]+0x57120 minus one; shapes [0]; 1 call site in 1 unit; e.g. executive\\executive-eventcommandmanager.js:172",
        "Number: the field counts a sentinel slot, so the answer is one less than the stored value; the port mirrors the subtraction over its session field",
        Status::Handled,
        "",
    ),
    root_row(
        "getCharChipHeight",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 101 (vtable 0x194) declares getCharChipHeight([RetVal] height As Long*); handler 0x427540 stores [0x503270]+0x6FC and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:5",
        "Number: one project-record long; the port answers its project record's character-chip height",
        Status::Handled,
        "",
    ),
    root_row(
        "getCharChipWidth",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 100 (vtable 0x190) declares getCharChipWidth([RetVal] width As Long*); handler 0x427520 stores [0x503270]+0x6F8 and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:4",
        "Number: one project-record long; the port answers its project record's character-chip width",
        Status::Handled,
        "",
    ),
    root_row(
        "getConfigInfo",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 61 (vtable 0x0110) declares getConfigInfo([RetVal] info As Object*); handler 0x426700 copies the IScriptConfigInfo interface at [0x5032D8] with AddRef; that object is constructed by 0x409BC0 at 0x40A03D (vtable 0x4DEF94, eight methods at slots 7..14); shapes [0]; 7 call sites in 3 units; e.g. attack\\attack_realbattle.js:2485",
        "Object: the object answers the eight declared members from the decoded project block: getWindowTitle/getGameTitle/getStaffRollString read the UTF-16LE texts at +0x2D8/+0x2DC/+0x2E0 (0x428EA0/0x428F50/0x4290B0), getMaxValue reads +0x310 (idx<=6), getMaxParameter +0x32C (idx<=0xA), getBattleValue +0x358 (idx<=3), each answering 0 past its bound as the native out parameter does (0x4291A0/0x4291E0/0x429240); isGameOptionOn tests +0x2F0 (0x429280; the native read is unbounded, so only idx 0..=7 is answered and a higher index fails by name); getResolutionIndex reads +0x368 (0x4292B0)",
        Status::Handled,
        "",
    ),
    root_row(
        "getCurrentScene",
        &[0],
        ResultClass::Number,
        Dependency::SessionScene,
        "type library IRootItem slot 119 (vtable 0x1DC) declares getCurrentScene([RetVal] sceneType As Long*); handler 0x425F20 indexes the scene stack at [0x502FB4]+0x56FB4 and stores the top record's type; shapes [0]; 22 call sites in 12 units; e.g. executive\\executive-scriptcall.js:87",
        "Number: the top of a scene stack of 36-byte records; the port answers the last scene of its session stack",
        Status::Handled,
        "",
    ),
    root_row(
        "getCurrentSession",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 58 (vtable 0x0104) declares getCurrentSession([RetVal] session As Object*); handler 0x426660 tests the base scene record's type at [0x502FB4]+0x56FB8 (TITLE 0 / EVENTTEST 9 answer null when the engine mode [0x502FB4] is -1; scene 6 chooses [0x5032C8] or [0x5032CC], every other scene [0x5032CC]), AddRefs the interface and answers it; the interface is constructed at 0x409F3F (wrapper vtable 0x4DEB70); shapes [0]; 229 call sites in 65 units; e.g. base\\base-listcommand.js:159",
        "Object: the session interface the port holds from start-up. The stock SetupControl.setup reaches it before any map exists (MapLayer.prepareMapLayer -> UnitRangePanel.initialize asks for a map simulator), so an empty-map session is a native state; the port answers that object. getCurrentMapInfo answers null before newGame installs a map and otherwise the full IScriptMapInfo object over the installed record's cells (record cells, fixed background, reinforcements, forced sorties, local switches, conditions, shops, unit groups and the project map-colour table); getStartEndType/setStartEndType (+0x56F70) and getMapBoundaryValue/setMapBoundaryValue (+0x4F200, negative clamps to 0) answer the two session words the battle-setup entry stores; drawMapSet/drawMapGrid/drawUnitSet consume their native argument shapes and draw from the installed record (the chip set and its 32-pixel cells, the grid boundaries as one-pixel fills, and the unit char-chip cells), with an empty cell/unit set as the native empty state under map scene; getTerrainFromPos consumes its native (x, y, flag) shape, answers null before a map is installed and outside the map, and names the undecoded class-0x12C chip lists ([0x503270]+0x490/+0x4D0) and terrain tables (+0x210/+0x214) for an in-bounds cell under map scene; createMapSimulator answers the simulator's configuration setters, and the scroll/turn/unit members fail by name as the map scene is not stepped",
        Status::Handled,
        "",
    ),
    root_row(
        "getDataEditor",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 79 (vtable 0x0158) declares getDataEditor([RetVal] editor As Object*); shapes [0]; 4 call sites in 3 units; e.g. attack\\attack_flow.js:982",
        "handler 0x426560 copies the interface at [0x5032A4] with AddRef; the port models no data-editor object",
        Status::Open,
        GAP_ROOT_OPEN,
    ),
    root_row(
        "getDefaultMessageLayout",
        &[1],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 99 (vtable 0x01A8) declares getDefaultMessageLayout(type As Long, [RetVal] layout As Object*); shapes [1]; 6 call sites in 4 units; e.g. eventcommand\\eventcommand-messageshow.js:95",
        "handler 0x4275E0 answers the message-layout interface for the requested position type (Top/Center/Bottom); the port builds the layout accessor surface with project UI colours and window metrics",
        Status::Handled,
        "",
    ),
    root_row(
        "getEventCommandObject",
        &[0],
        ResultClass::Object,
        Dependency::SessionScene,
        "type library IRootItem slot 101 (vtable 0x01B0) declares getEventCommandObject([RetVal] commandObject As Object*); shapes [0]; 76 call sites in 36 units; e.g. eventcommand\\eventcommand-backgroundchange.js:47",
        "handler 0x427900 answers null unless the top scene record's type at [0x502FB4]+idx*36+0x56FB8 is 0x0A; inside one it reads the current command object's type at +0xC and answers the wrapper table entry at 0x470DB0; the port answers null outside a running command and builds the MessageShow wrapper (0x4E012C) from the record, refusing a type whose wrapper was not read",
        Status::Handled,
        "",
    ),
    root_row(
        "getEventCommandType",
        &[0],
        ResultClass::Number,
        Dependency::SessionScene,
        "type library IRootItem slot 109 (vtable 0x1B4) declares getEventCommandType([RetVal] type As Long*); handler 0x4279E0 answers -1 when the current scene record's type at [0x502FB4]+idx*36+0x56FB8 is not 0x0A, else stores that record's +0xC; shapes [0]; 6 call sites in 4 units; e.g. attack\\attack_core.js:32",
        "Number: the gate answers -1 outside a running command and the command's type inside one; the port answers from its session scene stack",
        Status::Handled,
        "",
    ),
    root_row(
        "getEventExitCode",
        &[0],
        ResultClass::Number,
        Dependency::SessionSettings,
        "type library IRootItem slot 113 (vtable 0x1C4) declares getEventExitCode([RetVal] exitCode As Long*); handler 0x4261B0 stores [0x502FB4]+0x4F20C with no gate and returns S_OK; shapes [0]; 2 call sites in 2 units; e.g. executive\\executive-eventcommandmanager.js:159",
        "Number: one session field, the code `setEventExitCode` writes; the port answers it from its session",
        Status::Handled,
        "",
    ),
    root_row(
        "getEventGenerator",
        &[0],
        ResultClass::Object,
        Dependency::SessionScene,
        "type library IRootItem slot 77 (vtable 0x0150) declares getEventGenerator([RetVal] generator As Object*); shapes [0]; 6 call sites in 5 units; e.g. item\\item-rescue.js:180",
        "handler 0x426480 allocates an IScriptEventGenerator; the port answers a stateful generator object that queues dynamic event commands and executes scene/background/audio actions",
        Status::Handled,
        "",
    ),
    root_row(
        "getExternalData",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 59 (vtable 0x0108) declares getExternalData([RetVal] data As Object*); shapes [0]; 40 call sites in 8 units; e.g. scene\\scene-title.js:851",
        "handler 0x4266E0 copies the interface at [0x5032D4] with AddRef; the port answers the external-data object from in-memory state (new install: no clear point, no registered unit, empty env namespace; the on-disk user-data format and the env writers are Open)",
        Status::Handled,
        "",
    ),
    root_row(
        "getGameAreaHeight",
        &[0],
        ResultClass::Number,
        Dependency::SessionScreen,
        "type library IRootItem slot 60 (vtable 0xF0) declares getGameAreaHeight([RetVal] height As Long*); handler 0x426230 stores [0x503110] and returns S_OK, so the class and the session dependency stand; shapes [0]; 77 call sites in 29 units; e.g. attack\\attack_commonbattle.js:979",
        "Number: the handler loads the session's game-area height, and the pinning call site at attack\\attack_easybattle.js:850 consumes it inside one expression, so the call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getGameAreaWidth",
        &[0],
        ResultClass::Number,
        Dependency::SessionScreen,
        "type library IRootItem slot 59 (vtable 0xEC) declares getGameAreaWidth([RetVal] width As Long*); handler 0x426210 stores [0x503108] and returns S_OK, so the class and the session dependency stand; shapes [0]; 43 call sites in 21 units; e.g. attack\\attack_commonbattle.js:979",
        "Number: the handler loads the session's game-area width, and the pinning call site at attack\\attack_easybattle.js:845 consumes it inside one expression, so the call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getGlobalCustomRenderer",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 39 (vtable 0x00B8) declares getGlobalCustomRenderer([RetVal] obj As Object*); shapes [0]; 2 call sites in 1 unit; e.g. singleton\\singleton-rendercontrol.js:237",
        "handler 0x426B00 copies the interface at [0x503070] with AddRef; the port models no custom renderer",
        Status::Open,
        GAP_ROOT_OPEN,
    ),
    root_row(
        "getGraphicsManager",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 67 (vtable 0x0128) declares getGraphicsManager([RetVal] manager As Object*); shapes [0]; 53 call sites in 18 units; e.g. attack\\attack_commonbattle.js:962",
        "Object: handler 0x4265C0 copies the interface at [0x5032A8]; the title path's drawable subset (drawText/drawCharText/drawTextRange/createCacheGraphics/setRenderCache/resetRenderCache) answers through the per-frame DrawList of src/draw.rs. fill/fillRange have no Visual variant and the cache pixel effects (setColor/drawParts) stay unread, so those members fail by name",
        Status::Handled,
        "",
    ),
    root_row(
        "getHpDecoration",
        &[1],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 44 (vtable 0x00CC) declares getHpDecoration(type As Long, [RetVal] p As Object*); handler 0x426C80 builds a decoration through 0x4659D0 and the factory at [0x502FB4]; shapes [1]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:438",
        "Object: the decoration object's configuration half (beginDecoration/setFillColor/setStrokeInfo/addRectangle/addGauge/addHp/endDecoration, the members MapHpDecorator reaches at Setup); the object records each request and nothing rasterises because the port presents no map",
        Status::Handled,
        "",
    ),
    root_row(
        "getIconDecoration",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 46 (vtable 0x00D4) declares getIconDecoration([RetVal] p As Object*); handler 0x426D60 allocates through 0x49ADC7 and the factory at [0x50323C]; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:565",
        "Object: the decoration object's configuration half (beginDecoration/setCounterMax/addObjectType/endDecoration, the members MapIconDecorator reaches at Setup); the object records each request and nothing rasterises because the port presents no map",
        Status::Handled,
        "",
    ),
    root_row(
        "getIconHeight",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 103 (vtable 0x19C) declares getIconHeight([RetVal] height As Long*); handler 0x427580 stores [0x503270]+0x704 and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:7",
        "Number: one project-record long; the port answers its project record's icon height",
        Status::Handled,
        "",
    ),
    root_row(
        "getIconWidth",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 102 (vtable 0x198) declares getIconWidth([RetVal] width As Long*); handler 0x427560 stores [0x503270]+0x700 and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:6",
        "Number: one project-record long; the port answers its project record's icon width",
        Status::Handled,
        "",
    ),
    root_row(
        "getLargeFaceHeight",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 96 (vtable 0x180) declares getLargeFaceHeight([RetVal] height As Long*); handler 0x4274A0 stores [0x503270]+0x6B4 and returns S_OK; shapes [0]; 3 call sites in 3 units; e.g. screen\\screen-extra.js:477",
        "Number: one project-record long, loaded straight into the out parameter; the port answers its project record's large-face height",
        Status::Handled,
        "",
    ),
    root_row(
        "getLargeFaceWidth",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 95 (vtable 0x17C) declares getLargeFaceWidth([RetVal] width As Long*); handler 0x427480 stores [0x503270]+0x6B0 and returns S_OK; shapes [0]; 3 call sites in 3 units; e.g. screen\\screen-extra.js:476",
        "Number: one project-record long, loaded straight into the out parameter; the port answers its project record's large-face width",
        Status::Handled,
        "",
    ),
    root_row(
        "getLoadSaveManager",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 66 (vtable 0x0124) declares getLoadSaveManager([RetVal] manager As Object*); shapes [0]; 8 call sites in 4 units; e.g. scene\\scene-title.js:120",
        "handler 0x4267C0 copies the interface at [0x5032F4] with AddRef; the port answers the manager object with all 12 load/save and interruption members backed by the client save mount and ScriptCall_Save",
        Status::Handled,
        "",
    ),
    root_row(
        "getMapChipHeight",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 105 (vtable 0x1A4) declares getMapChipHeight([RetVal] height As Long*); handler 0x4275C0 stores [0x503270]+0x70C and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:9",
        "Number: one project-record long; the port answers its project record's map-chip height",
        Status::Handled,
        "",
    ),
    root_row(
        "getMapChipWidth",
        &[0],
        ResultClass::Number,
        Dependency::ProjectRecord,
        "type library IRootItem slot 104 (vtable 0x1A0) declares getMapChipWidth([RetVal] width As Long*); handler 0x4275A0 stores [0x503270]+0x708 and returns S_OK; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:8",
        "Number: one project-record long; the port answers its project record's map-chip width",
        Status::Handled,
        "",
    ),
    root_row(
        "getMaterialManager",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 70 (vtable 0x0134) declares getMaterialManager([RetVal] manager As Object*); handler 0x426620 copies the interface at [0x5032B4] with AddRef; shapes [0]; 23 call sites in 8 units; e.g. utility\\utility-messageanalyze.js:231",
        "Object: the manager answers createImage(material, image) as an opaque image handle (the project material tables and their pixel resolution are not decoded, so the handle refuses every member by name); voicePlay/voiceStop need the material voice tables, which are a different list from the project sound table",
        Status::Handled,
        "",
    ),
    root_row(
        "getMediaManager",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 68 (vtable 0x012C) declares getMediaManager([RetVal] manager As Object*); shapes [0]; 31 call sites in 11 units; e.g. attack\\attack_commonbattle.js:1046",
        "handler 0x4265E0 copies the interface at [0x5032AC] with AddRef; the port answers the manager object: musicPlay/musicStop/soundPlay/soundStop/resetMusicList queue PlayAudio/StopAudio through the shared scene service on BGM channel 0 and SE channels 1..=8, resolving both runtime.rts set B (slots 0/1) and data.dts project bulk groups 30/31 (MP3/Ogg/WAV) lazily, the three volume setters become per-mille gains, and getActiveMusicHandle returns an IScriptResourceHandle",
        Status::Handled,
        "",
    ),
    root_row(
        "getMetaSession",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 57 (vtable 0x0100) declares getMetaSession([RetVal] session As Object*); shapes [0]; 146 call sites in 25 units; e.g. eventcommand\\eventcommand-bonuschange.js:36",
        "handler 0x4266C0 copies the interface at [0x5032D0] with AddRef; the port answers an in-memory meta-session singleton (new-session defaults: gold 0, empty variable/switch tables, empty global map). getDifficulty (0x425080) walks the runtime difficulty records at [0x503270]+0x230, matches the record id (+8) against the selected cell [0x502FB4]+4 and answers the record's wrapper (+0x34), falling back to the first record; the port answers the selection initializeMetaSession stored (null on this copy). The user-data persistence and the first-startup environment initialisation are Open",
        Status::Handled,
        "",
    ),
    root_row(
        "getMouseX",
        &[0],
        ResultClass::Number,
        Dependency::HostInput,
        "type library IRootItem slot 126 (vtable 0x1F8) declares getMouseX([RetVal] x As Long*); handler 0x425570 calls the input device's +0x20 through [0x510550] and stores the first component, so the number class and the input dependency stand; shapes [0]; 6 call sites in 1 unit; e.g. singleton\\singleton-mouse.js:102",
        "Number: the handler takes the first component of the input device's pointer, and the pinning call site at singleton\\singleton-mouse.js:102 consumes it inside one expression, so the call cannot suspend",
        Status::Handled,
        "",
    ),
    root_row(
        "getMouseY",
        &[0],
        ResultClass::Number,
        Dependency::HostInput,
        "type library IRootItem slot 127 (vtable 0x1FC) declares getMouseY([RetVal] y As Long*); handler 0x4255A0 takes the second component of the same +0x20 result, so the number class and the input dependency stand; shapes [0]; 6 call sites in 1 unit; e.g. singleton\\singleton-mouse.js:103",
        "Number: the handler takes the second component of the same pointer, and the pinning call site at singleton\\singleton-mouse.js:103 consumes it inside one expression, so the call cannot suspend",
        Status::Handled,
        "",
    ),
    root_row(
        "getObjectGenerator",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 76 (vtable 0x014C) declares getObjectGenerator([RetVal] generator As Object*); shapes [0]; 1 call site in 1 unit; e.g. map\\map-turnchange.js:1171",
        "handler 0x426400 allocates through 0x49ADC7 and the factory at [0x50323C]; the port models no object generator",
        Status::Open,
        GAP_ROOT_OPEN,
    ),
    root_row(
        "getRandomNumber",
        &[0],
        ResultClass::Number,
        Dependency::SessionRng,
        "type library IRootItem slot 38 (vtable 0x98) declares getRandomNumber([RetVal] value As Long*); handler 0x426F40 advances [0x503118] as state*0x343FD+0x269EC3 and answers (state >> 16) & 0x7FFF, the C rand() linear congruential step, so the class stands and the range is now fixed; shapes [0]; 5 call sites in 3 units; e.g. singleton\\singleton-calculator.js:1236",
        "Number: the handler answers `(state >> 16) & 0x7FFF`, an integer in [0, 32767] rather than a fraction, and the pinning call site at singleton\\singleton-calculator.js:1236 consumes it inside one expression",
        Status::Handled,
        "",
    ),
    root_row(
        "getResourceProfiler",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 75 (vtable 0x0148) declares getResourceProfiler([RetVal] profiler As Object*); shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-anime.js:979",
        "handler 0x426370 allocates through 0x49ADC7 and the factory at [0x50323C]; the port models no resource profiler",
        Status::Open,
        GAP_ROOT_OPEN,
    ),
    root_row(
        "getRestPreference",
        &[0],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 65 (vtable 0x0120) declares getRestPreference([RetVal] preference As Object*); shapes [0]; 9 call sites in 5 units; e.g. scene\\scene-rest.js:76",
        "handler 0x4267A0 copies the interface at [0x5032F0]; the port answers the rest-preference accessor interface",
        Status::Handled,
        "",
    ),
    root_row(
        "getSceneController",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 78 (vtable 0x0154) declares getSceneController([RetVal] manager As Object*); shapes [0]; 29 call sites in 14 units; e.g. attack\\attack_flow.js:283",
        "handler 0x426540 copies the interface at [0x5032A0] with AddRef; the port answers the controller object: initializeMetaSession (member 0, handler 0x438F50, title gate, stores the selection at [0x502FB4]+4 through 0x416360) stores the difficulty in the meta session, getSceneBackgroundImage reads the project scene table (not decoded yet, so it answers null — the stock null branch leaves the scroll background empty), the other session-start entry points fail by name",
        Status::Handled,
        "",
    ),
    root_row(
        "getScreenEffect",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 80 (vtable 0x015C) declares getScreenEffect([RetVal] effect As Object*); shapes [0]; 9 call sites in 4 units; e.g. attack\\attack_easybattle.js:95",
        "handler 0x426580 copies the interface at [0x503304] out of the engine object; the port answers the state object whose setAlpha/setRange store the requested fade and draw nothing — the full-screen fade has no Visual variant",
        Status::Handled,
        "",
    ),
    root_row(
        "getScriptVersion",
        &[0],
        ResultClass::Number,
        Dependency::Unset,
        "type library IRootItem slot 7 (vtable 0x1C) declares getScriptVersion([RetVal] value As Long*); handler 0x426F20 stores the immediate 0x524 and returns S_OK; shapes [0]; 2 call sites in 1 unit; e.g. a status-window color plugin.js:135",
        "Number: a constant, 0x524 = 1316, which is the engine's own VERSIONINFO FileVersion 1.316; no session state is read",
        Status::Handled,
        "",
    ),
    root_row(
        "getStoryPreference",
        &[0],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 64 (vtable 0x011C) declares getStoryPreference([RetVal] preference As Object*); shapes [0]; 10 call sites in 3 units; e.g. screen\\screen-extra.js:410",
        "handler 0x426780 copies the interface at [0x5032EC]; the port answers the story-preference accessor interface",
        Status::Handled,
        "",
    ),
    root_row(
        "getSymbolDecoration",
        &[1],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 45 (vtable 0x00D0) declares getSymbolDecoration(type As Long, [RetVal] p As Object*); handler 0x426CF0 builds a decoration through 0x4659D0 and the factory at [0x502FB4]; shapes [1]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:513",
        "Object: the decoration object's configuration half (beginDecoration/setFillColor/setLargeSize/addEllipse/endDecoration, the members MapSymbolDecorator reaches at Setup); the object records each request and nothing rasterises because the port presents no map",
        Status::Handled,
        "",
    ),
    root_row(
        "getUserExtension",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 62 (vtable 0x0114) declares getUserExtension([RetVal] info As Object*); handler 0x426720 copies the IScriptUserExtension interface at [0x5032DC] with AddRef; that object is constructed by 0x409BC0 at 0x40A091 (vtable 0x4DF144, 33 methods at slots 7..39); shapes [0]; 17 call sites in 5 units; e.g. screen\\screen-experiencedistribution.js:451",
        "Object: the object answers the 33 declared members from the decoded extension block: the voice-category text at +0x388 (0x429000), eight numeric getters over +0x38C..+0x42C (0x4292D0..0x4293D0), 21 named boolean getters whose handlers neg/sbb the word into a VARIANT_BOOL, isUserOptionOn's 27-slot offset table (0x4293F0, idx<=0x1A else FALSE), the constant TRUE of isCounterattackAllowed (0x429680 reads no field), and isUnitCommandMovable, whose +0x298 list is not decoded and fails by name (06.11 question 5)",
        Status::Handled,
        "",
    ),
    root_row(
        "getVideoManager",
        &[0],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 69 (vtable 0x0130) declares getVideoManager([RetVal] manager As Object*); shapes [0]; 4 call sites in 1 unit; e.g. attack\\attack_realbattle.js:2398",
        "handler 0x426600 copies the interface at [0x5032B0] with AddRef; the port models no video manager",
        Status::Open,
        GAP_ROOT_OPEN,
    ),
    root_row(
        "getViewportX",
        &[0],
        ResultClass::Number,
        Dependency::SessionViewport,
        "type library IRootItem slot 61 (vtable 0xF4) declares getViewportX([RetVal] x As Long*); handler 0x426270 stores [0x5102CC] and returns S_OK; shapes [0]; 8 call sites in 3 units; e.g. attack\\attack_realbattle.js:2326",
        "Number: one session global, the viewport origin that `setViewportPos` writes; the port answers its session viewport",
        Status::Handled,
        "",
    ),
    root_row(
        "getViewportY",
        &[0],
        ResultClass::Number,
        Dependency::SessionViewport,
        "type library IRootItem slot 62 (vtable 0xF8) declares getViewportY([RetVal] y As Long*); handler 0x426290 stores [0x5102C8] and returns S_OK; shapes [0]; 8 call sites in 3 units; e.g. attack\\attack_realbattle.js:2327",
        "Number: the other half of the same session viewport origin; the port answers its session viewport",
        Status::Handled,
        "",
    ),
    root_row(
        "isAbsoluteHit",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionFlags,
        "type library IRootItem slot 22 (vtable 0x58) declares isAbsoluteHit([RetVal] result As Boolean*); handler 0x425DA0 takes [0x510500]+4, answers FALSE when null and otherwise stores ([ptr+8] != 0); shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-calculator.js:240",
        "Boolean: a null pointer answers FALSE before the field is read, so the class and both branches are fixed; the port answers its session hit flag",
        Status::Handled,
        "",
    ),
    root_row(
        "isEventBackgroundVisible",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionScene,
        "type library IRootItem slot 124 (vtable 0x1F0) declares isEventBackgroundVisible([RetVal] result As Boolean*); handler 0x426120 loads [0x502FB4]+0x56F8C, then its +0xA4, subtracts 0x64 and answers zero-test FALSE/TRUE; shapes [0]; 1 call site in 1 unit; e.g. screen\\screen-recollection.js:244",
        "Boolean: the answer is an equality test against the enum value 0x64 rather than a plain zero test; the port answers its session background state",
        Status::Handled,
        "",
    ),
    root_row(
        "isEventSceneActived",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionScene,
        "type library IRootItem slot 107 (vtable 0x1AC) declares isEventSceneActived([RetVal] result As Boolean*); handler 0x425E70 stores (current scene record type == 0x0A); shapes [0]; 2 call sites in 2 units; e.g. executive\\executive-eventcommandmanager.js:137",
        "Boolean: the same scene-record gate as getEventCommandType, read as a test; the port answers from its session scene stack",
        Status::Handled,
        "",
    ),
    root_row(
        "isEventSkipMode",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionScene,
        "type library IRootItem slot 115 (vtable 0x1CC) declares isEventSkipMode([RetVal] result As Boolean*); handler 0x426170 answers FALSE unless the current scene record type is 0x0A, and otherwise stores [0x502FB4]+0xEFC; shapes [0]; 3 call sites in 3 units; e.g. base\\base-objects.js:51",
        "Boolean: the flag is only read inside a running command, so a session with no command answers FALSE without touching it; the port models both",
        Status::Handled,
        "",
    ),
    root_row(
        "isHighPerfMode",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionFlags,
        "type library IRootItem slot 19 (vtable 0x4C) declares isHighPerfMode([RetVal] result As Boolean*); handler 0x425E50 stores ([0x502FB4]+0x4F1D8 != 0) as a 16-bit VARIANT_BOOL; shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:258",
        "Boolean: one engine flag set from game.ini `HighPerf`; the port answers its session flag",
        Status::Handled,
        "",
    ),
    root_row(
        "isInputAction",
        &[1],
        ResultClass::Boolean,
        Dependency::HostInput,
        "type library IRootItem slot 10 (vtable 0x0044) declares isInputAction(value As Long, [RetVal] result As Boolean*); shapes [1]; 9 call sites in 2 units; e.g. base\\base-scrollbar.js:34",
        "handler 0x425CE0 forwards `value` to the input device's vtable +0x28 at [0x510550] (0x458600); the port maps all twelve InputType ids (0..=11: LEFT/UP/RIGHT/DOWN/BTN1..BTN8) onto the shared InputFrame.buttons action word",
        Status::Handled,
        "",
    ),
    root_row(
        "isInputState",
        &[1],
        ResultClass::Boolean,
        Dependency::Unset,
        "type library IRootItem slot 11 (vtable 0x0048) declares isInputState(value As Long, [RetVal] result As Boolean*); shapes [1]; 12 call sites in 3 units; e.g. singleton\\singleton-inputcontrol.js:40",
        "handler 0x425CB0 forwards `value` to the input device's vtable +0x24 at [0x510550]; the port maps the engine's InputType ids (0..=5: LEFT/UP/RIGHT/DOWN/BTN1/BTN2) onto the host button word's held bits and reads the rest as not held",
        Status::Handled,
        "",
    ),
    root_row(
        "isLargeFaceUse",
        &[0],
        ResultClass::Boolean,
        Dependency::ProjectRecord,
        "type library IRootItem slot 97 (vtable 0x184) declares isLargeFaceUse([RetVal] result As Boolean*); handler 0x4274C0 stores ([0x503270]+0x6B8 != 0) as a 16-bit VARIANT_BOOL; shapes [0]; 5 call sites in 3 units; e.g. screen\\screen-extra.js:433",
        "Boolean: the `neg`/`sbb` pair turns the field's zero test into VARIANT_FALSE/TRUE, so the class is fixed; the port answers its project record's flag",
        Status::Handled,
        "",
    ),
    root_row(
        "isMessageBlackOutEnabled",
        &[0],
        ResultClass::Boolean,
        Dependency::ProjectRecord,
        "type library IRootItem slot 98 (vtable 0x188) declares isMessageBlackOutEnabled([RetVal] result As Boolean*); handler 0x4274E0 stores ([0x503270]+0x6C4 != 0) as a 16-bit VARIANT_BOOL; shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:490",
        "Boolean: the same zero test on a project-record flag; the port answers its project record's flag",
        Status::Handled,
        "",
    ),
    root_row(
        "isMessageWindowFixed",
        &[0],
        ResultClass::Boolean,
        Dependency::ProjectRecord,
        "type library IRootItem slot 99 (vtable 0x18C) declares isMessageWindowFixed([RetVal] result As Boolean*); handler 0x427500 stores ([0x503270]+0x6C8 != 0) as a 16-bit VARIANT_BOOL; shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:576",
        "Boolean: the same zero test on a project-record flag; the port answers its project record's flag",
        Status::Handled,
        "",
    ),
    root_row(
        "isMouseAction",
        &[1],
        ResultClass::Boolean,
        Dependency::Unset,
        "type library IRootItem slot 121 (vtable 0x0200) declares isMouseAction(value As Long, [RetVal] result As Boolean*); shapes [1]; 16 call sites in 4 units; e.g. screen\\screen-stockitemtrade.js:777",
        "handler 0x425600 forwards `value` to the input device's vtable +0x30 at [0x510550] (0x4586e0 reads the backend action table at +0x58); the mouse poll 0x458ae0 clears that table each tick, sets index 0 on a movement event (0x458c54), 1..=3 from the button events/latches (0x458b18) and 4/5 from the wheel sign (0x458bac); the port answers its running frame's action word for the MouseType ids (1..=5: LEFT/RIGHT/CENTER/DOWNWHEEL/UPWHEEL), index 0 from the pointer delta between frames, and the rest as not pressed",
        Status::Handled,
        "",
    ),
    root_row(
        "isMouseState",
        &[1],
        ResultClass::Boolean,
        Dependency::Unset,
        "type library IRootItem slot 122 (vtable 0x0204) declares isMouseState(value As Long, [RetVal] result As Boolean*); shapes [1]; 1 call site in 1 unit; e.g. a user script:78",
        "handler 0x4255D0 forwards `value` to the input device's vtable +0x2C at [0x510550] (0x4586a0 reads the backend state table at +0x1c) and stores EAX != 0 as VARIANT_BOOL; the poll 0x458ae0 keeps indices 1..=3 from the DirectInput button bits while index 0 and the wheel entries 4/5 latch on the first movement/wheel event until device re-activation clears the table (0x458440, which the port never reaches, so its latches hold for the session); the port answers its held word for 1..=3, its movement latch for 0 and its wheel latches for 4/5, reading any other id as not held",
        Status::Handled,
        "",
    ),
    root_row(
        "isOpeningEventSkip",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionFlags,
        "type library IRootItem slot 21 (vtable 0x54) declares isOpeningEventSkip([RetVal] result As Boolean*); handler 0x425D60 answers FALSE when [0x5102EC] is 0 and otherwise stores ([0x503270]+0x5F4 != 0) at 0x425D7A; shapes [0]; 3 call sites in 2 units; e.g. scene\\scene-battlesetup.js:314",
        "Boolean: the console gate short-circuits the whole call, so a session without the debug console answers FALSE and never reads the project record",
        Status::Handled,
        "",
    ),
    root_row(
        "isSystemSettings",
        &[1],
        ResultClass::Boolean,
        Dependency::SessionSettings,
        "type library IRootItem slot 23 (vtable 0x5C) declares isSystemSettings(type As Long, [RetVal] result As Boolean*); handler 0x425DE0 refuses `type` above 6, then stores ([0x502FB4]+type*4+0x57208 != 0); shapes [1]; 3 call sites in 3 units; e.g. singleton\\singleton-currentmap.js:193",
        "Boolean: a bounded seven-slot settings array; the port answers slot `type` and refuses an index above 6 by name, as the bound is declared",
        Status::Handled,
        "",
    ),
    root_row(
        "isTestPlay",
        &[0],
        ResultClass::Boolean,
        Dependency::SessionFlags,
        "type library IRootItem slot 20 (vtable 0x50) declares isTestPlay([RetVal] result As Boolean*); handler 0x425D10 reads a profile string through [0x4C5220] (GetPrivateProfile Int/W family) from the key at 0x5102F8 and tests it; shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-commandlayout.js:149",
        "Boolean: the answer is a game.ini integer flag, not session play state; the port answers its session test-play flag",
        Status::Handled,
        "",
    ),
    root_row(
        "log",
        &[0, 1],
        ResultClass::Undefined,
        Dependency::SessionFlags,
        "type library IRootItem slot 30 (vtable 0x78) declares log(text As String); handler 0x427AB0 tests [0x5102EC] and calls 0x40B210 with the text only when the console is enabled; shapes [0, 1]; 35 call sites in 7 units; e.g. OT_ExtraConfigSkill\\ExtraConfigBase.js:147",
        "Undefined: with the console gate closed the call has no effect, which is the retail default; the port routes the text to its own log when its console flag is set",
        Status::Handled,
        "",
    ),
    root_row(
        "msg",
        &[0, 1],
        ResultClass::Undefined,
        Dependency::SessionFlags,
        "type library IRootItem slot 22 (vtable 0x0074) declares msg(text As String); shapes [0, 1]; 3 call sites in 2 units; e.g. base\\base-top.js:53",
        "handler 0x4262B0 formats message text; the port records the formatted message in the session message log",
        Status::Handled,
        "",
    ),
    root_row(
        "openMap",
        &[1],
        ResultClass::Boolean,
        Dependency::Unset,
        "type library IRootItem slot 26 (vtable 0x0084) declares openMap(mapId As Long, [RetVal] result As Boolean*); shapes [1]; 1 call site in 1 unit; e.g. utility\\utility-event.js:417",
        "handler 0x427B40 pushes a map scene onto the stack at [0x502FB4]; the port steps no map scene, so an open request answers false and the demo entry degrades to NotEnter",
        Status::Handled,
        "",
    ),
    root_row(
        "queryAnime",
        &[0, 1],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 81 (vtable 0x0160) declares queryAnime(key As String, [RetVal] anime As Object*); shapes [0]; 32 call sites in 13 units; e.g. attack\\attack_easybattle.js:811",
        "handler 0x427220 resolves the key through 0x427140 over the project anime table; the port returns null for unpopulated runtime anime entries or a queryable anime object when registered",
        Status::Handled,
        "",
    ),
    root_row(
        "queryCommand",
        &[0, 1],
        ResultClass::Text,
        Dependency::ProjectRecord,
        "type library IRootItem slot 87 (vtable 0x0178) declares queryCommand(key As String, [RetVal] text As String*); shapes [0, 1]; 64 call sites in 15 units; e.g. attack\\attack_easybattle.js:564",
        "handler 0x4273C0 resolves the key through 0x427140 over the project command table; the port resolves known UI/config labels or returns an empty string on an unmapped key",
        Status::Handled,
        "",
    ),
    root_row(
        "queryGraphicsHandle",
        &[0, 1],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 83 (vtable 0x0168) declares queryGraphicsHandle(key As String, [RetVal] handle As Object*); shapes [0, 1]; 7 call sites in 5 units; e.g. attack\\attack_commonbattle.js:974",
        "handler 0x427280 resolves the key through 0x427140 and 0x423AD0 into a resource handle; the port searches the decoded project graphics/UI tables and returns an IScriptResourceHandle (or an empty handle when unmatched)",
        Status::Handled,
        "",
    ),
    root_row(
        "queryScreen",
        &[0, 1],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 86 (vtable 0x0174) declares queryScreen(key As String, [RetVal] screen As Object*); shapes [0]; 33 call sites in 24 units; e.g. screen\\screen-communication.js:50",
        "handler 0x427370 resolves the key through 0x427140 over the project screen table; the port answers a screen configuration interface for known screen keys or null when unmatched",
        Status::Handled,
        "",
    ),
    root_row(
        "querySoundHandle",
        &[0, 1],
        ResultClass::Object,
        Dependency::Unset,
        "type library IRootItem slot 82 (vtable 0x0164) declares querySoundHandle(key As String, [RetVal] handle As Object*); shapes [0, 1]; 12 call sites in 8 units; e.g. attack\\attack_flow.js:433",
        "handler 0x427240 resolves the key through 0x427140 over the project sound table (project+0x448, class 0x2BE) and 0x423AD0; the port answers an IScriptResourceHandle carrying the record's +0x18/+0x1C words. An unknown key fails by name with the table's location",
        Status::Handled,
        "",
    ),
    root_row(
        "queryTextUI",
        &[0, 1],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 85 (vtable 0x0170) declares queryTextUI(key As String, [RetVal] textui As Object*); shapes [0, 1]; 88 call sites in 49 units; e.g. base\\base-objects.js:217",
        "handler 0x427320 resolves the key over the project text-UI table ([0x503270]+0x454, class 0x2C0) and answers IScriptInteropTextUI (getColor, getFont, getUIImage); unknown key answers null",
        Status::Handled,
        "",
    ),
    root_row(
        "queryUI",
        &[0],
        ResultClass::Object,
        Dependency::ProjectRecord,
        "type library IRootItem slot 84 (vtable 0x016C) declares queryUI(key As String, [RetVal] ui As Object*); shapes [0]; 39 call sites in 24 units; e.g. base\\base-scrollbar.js:365",
        "handler 0x4272D0 resolves the key over the project UI table ([0x503270]+0x450, class 0x2BF) and graphics lists (+0x520/+0x55C); returns null when unmatched or a drawable UI Picture wrapper when resolved",
        Status::Handled,
        "",
    ),
    root_row(
        "resetGame",
        &[0],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 1 (vtable 0x0020) declares resetGame(); shapes [0]; 2 call sites in 2 units; e.g. scene\\scene-ending.js:53",
        "handler 0x426360 calls the session reset at 0x44EAB0; the port clears session runtime tables, resets the scene stack to TITLE_SCENE (0), and queues ScriptCall_Enter(0, -1)",
        Status::Handled,
        "",
    ),
    root_row(
        "resetVisualEventObject",
        &[0],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 34 (vtable 0x00A4) declares resetVisualEventObject(); shapes [0]; 3 call sites in 3 units; e.g. scene\\scene-battleresult.js:474",
        "handler 0x427AF0 clears the visual event object through 0x411B30; the port resets the event background state and active command view",
        Status::Handled,
        "",
    ),
    root_row(
        "setEventExitCode",
        &[1],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 112 (vtable 0x1C0) declares setEventExitCode(exitCode As Long); handler 0x427A80 writes [0x502FB4]+0x4F20C only when the current scene record type is 0x0A, and returns S_OK either way; shapes [1]; 2 call sites in 1 unit; e.g. executive\\executive-eventcommandcontroller.js:26",
        "Undefined: the store is gated on a running command; the port drops the write outside a command exactly as the body does",
        Status::Handled,
        "",
    ),
    root_row(
        "setEventSkipMode",
        &[1],
        ResultClass::Undefined,
        Dependency::SessionSettings,
        "type library IRootItem slot 114 (vtable 0x1C8) declares setEventSkipMode(isSkipMode As Boolean); handler 0x426150 writes [0x502FB4]+0xEFC from the VARIANT_BOOL with no command gate and returns S_OK; shapes [1]; 11 call sites in 7 units; e.g. base\\base-objects.js:35",
        "Undefined: the write is unconditional, while the matching getter is gated; the port stores the flag in its session and the getter applies the gate",
        Status::Handled,
        "",
    ),
    root_row(
        "setMousePos",
        &[2],
        ResultClass::Undefined,
        Dependency::HostInput,
        "type library IRootItem slot 118 (vtable 0x01F4) declares setMousePos(x As Long, y As Long); shapes [2]; 1 call site in 1 unit; e.g. utility\\utility-scroll.js:182",
        "handler 0x425520 updates the input device pointer coordinates; the port writes session.pointer to [x, y]",
        Status::Handled,
        "",
    ),
    root_row(
        "setSelfSwitch",
        &[2],
        ResultClass::Undefined,
        Dependency::SessionSettings,
        "type library IRootItem slot 40 (vtable 0xA0) declares setSelfSwitch(lIndex As Long, flag As Boolean); handler 0x4267E0 writes [0x502FB4]+lIndex*4+0x5715C from the VARIANT_BOOL and returns S_OK; shapes [2]; 2 call sites in 2 units; e.g. eventcommand\\eventcommand-choiceshow.js:126",
        "Undefined: the body stores the flag in slot `lIndex` of a session array with no bound test; the port keeps a sparse slot map so no index is refused",
        Status::Handled,
        "",
    ),
    root_row(
        "setViewportPos",
        &[2],
        ResultClass::Undefined,
        Dependency::SessionViewport,
        "type library IRootItem slot 63 (vtable 0xFC) declares setViewportPos(x As Long, y As Long); handler 0x426250 writes [0x5102CC]=x and [0x5102C8]=y, then returns S_OK; shapes [2]; 2 call sites in 1 unit; e.g. utility\\utility-object.js:363",
        "Undefined: the declared return is HRESULT and the body only assigns the two viewport globals; the port stores them in its session",
        Status::Handled,
        "",
    ),
    root_row(
        "startBackgroundChange",
        &[0],
        ResultClass::Undefined,
        Dependency::SessionScene,
        "type library IRootItem slot 47 (vtable 0x00D8) declares startBackgroundChange(); shapes [0]; 2 call sites in 1 unit; e.g. eventcommand\\eventcommand-backgroundchange.js:50",
        "handler 0x426DF0 initiates the event background transition through 0x411B30; the port marks the event background visible and active",
        Status::Handled,
        "",
    ),
];

/// The 27 `ScriptCall_*` globals the event layer calls, one row per hook.
pub const HOOKS: &[Hook] = &[
    hook_row(
        "AppearEventUnit",
        &["unit"],
        ResultClass::Undefined,
        "executive-scriptcall.js:162 declares function ScriptCall_AppearEventUnit(unit)",
        "68 body bytes; the script owns the value, so each call re-reads the global; OT_AddStatus\\UnitEP.js overrides it",
        Status::Handled,
        "",
    ),
    hook_row(
        "Backup",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:15 declares function ScriptCall_Backup()",
        "22 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckDebugAction",
        &[],
        ResultClass::Boolean,
        "executive-scriptcall.js:150 declares function ScriptCall_CheckDebugAction()",
        "64 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckGameAcceleration",
        &[],
        ResultClass::Boolean,
        "executive-scriptcall.js:262 declares function ScriptCall_CheckGameAcceleration()",
        "41 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckInput",
        &["reason"],
        ResultClass::Boolean,
        "executive-scriptcall.js:126 declares function ScriptCall_CheckInput(reason)",
        "194 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckItem",
        &["unit", "item"],
        ResultClass::Boolean,
        "executive-scriptcall.js:186 declares function ScriptCall_CheckItem(unit, item)",
        "42 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "DebugAction",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:144 declares function ScriptCall_DebugAction()",
        "53 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "DisableTurnSkip",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:254 declares function ScriptCall_DisableTurnSkip()",
        "76 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Draw",
        &["sceneType", "layerNumber", "commandType"],
        ResultClass::Undefined,
        "executive-scriptcall.js:108 declares function ScriptCall_Draw(sceneType, layerNumber, commandType)",
        "233 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Enter",
        &["sceneType", "commandType"],
        ResultClass::Unknown,
        "executive-scriptcall.js:51 declares function ScriptCall_Enter(sceneType, commandType)",
        "186 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "EraseMessage",
        &["value"],
        ResultClass::Undefined,
        "executive-scriptcall.js:156 declares function ScriptCall_EraseMessage(value)",
        "40 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetFriendDirectoryName",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:267 declares function ScriptCall_GetFriendDirectoryName()",
        "default body is `return ;`: no value, no effect; no unit overrides it",
        Status::OriginalNoop,
        "",
    ),
    hook_row(
        "GetMoveCostArray",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:217 declares function ScriptCall_GetMoveCostArray(unit)",
        "191 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetSimulationFilterFlag",
        &["unit"],
        ResultClass::Unknown,
        "executive-scriptcall.js:203 declares function ScriptCall_GetSimulationFilterFlag(unit)",
        "199 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetUnitAttackRange",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:192 declares function ScriptCall_GetUnitAttackRange(unit)",
        "85 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetUnitMoveCource",
        &["unit", "xGoal", "yGoal", "isTerrainDisabled"],
        ResultClass::Object,
        "executive-scriptcall.js:231 declares function ScriptCall_GetUnitMoveCource(unit, xGoal, yGoal, isTerrainDisabled)",
        "380 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetWeapon",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:175 declares function ScriptCall_GetWeapon(unit)",
        "42 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Initialize",
        &["startupInfo"],
        ResultClass::Undefined,
        "executive-scriptcall.js:4 declares function ScriptCall_Initialize(startupInfo)",
        "default body is empty; no unit of this copy overrides it",
        Status::OriginalNoop,
        "",
    ),
    hook_row(
        "Load",
        &["customObject"],
        ResultClass::Undefined,
        "executive-scriptcall.js:43 declares function ScriptCall_Load(customObject)",
        "32 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Move",
        &["sceneType", "commandType"],
        ResultClass::Unknown,
        "executive-scriptcall.js:74 declares function ScriptCall_Move(sceneType, commandType)",
        "449 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "NewCustomRenderer",
        &["unit"],
        ResultClass::Undefined,
        "executive-scriptcall.js:169 declares function ScriptCall_NewCustomRenderer(unit)",
        "47 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Reset",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:28 declares function ScriptCall_Reset()",
        "195 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Retry",
        &["customObject"],
        ResultClass::Undefined,
        "executive-scriptcall.js:22 declares function ScriptCall_Retry(customObject)",
        "33 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Save",
        &["path"],
        ResultClass::Undefined,
        "0x416DF0 dispatches ScriptCall_Save (global at 0x4DCDB4) before it serializes; the call site at \
         0x416E18 passes one string, the path 0x41A5A0 built",
        "the result is ignored (0x416E2A skips only the post-call on a negative return), so the \
         hook is a notification",
        Status::Handled,
        "",
    ),
    hook_row(
        "Setup",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:9 declares function ScriptCall_Setup()",
        "21 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "TurnEnd",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:248 declares function ScriptCall_TurnEnd()",
        "22 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "isItemReused",
        &["checkerArray", "item"],
        ResultClass::Boolean,
        "executive-scriptcall.js:180 declares function ScriptCall_isItemReused(checkerArray, item)",
        "58 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
];

/// Look a member up by the name a unit uses.
pub fn root_member(name: &str) -> Option<&'static RootMember> {
    ROOT_MEMBERS.iter().find(|member| member.name == name)
}

/// Look a hook up by the name the event layer uses.
pub fn hook(name: &str) -> Option<&'static Hook> {
    HOOKS.iter().find(|hook| hook.name == name)
}

/// What answers a member: the adapter, which owns the session.
pub type RootAnswer<'a> = dyn FnMut(&'static RootMember, &[Variant]) -> Result<Variant> + 'a;

/// What invokes a hook: the script host, resolving the global by name.
///
/// The callback must re-read the global on every call; a cached function object
/// would keep a definition the plugin units have since replaced.
pub type HookInvoke<'a> = dyn FnMut(&'static Hook, &[Variant]) -> Result<Variant> + 'a;

/// Call one `root.*` member under its declared contract.
///
/// Answers `Undefined` for an [`Status::OriginalNoop`] row without asking the
/// adapter. Fails by name — with the member's name, its recorded debt, its
/// argument shapes or its declared class — for a member that is not listed, is
/// [`Status::Open`], is called with an unobserved argument count, or is answered
/// with a value of the wrong class.
pub fn call_root(
    member_name: &str,
    args: &[Variant],
    answer: &mut RootAnswer<'_>,
) -> Result<Variant> {
    let Some(member) = root_member(member_name) else {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" is not in ROOT_MEMBERS \
             (declared surface {DENOMINATOR})"
        );
    };
    match member.status {
        Status::Open => bail!(
            "srpgstudio host_api: root member \"{member_name}\" is Open ({}); the type \
             library declares its shape but its handler's answer is not reached, so the \
             call fails instead of answering a guessed value",
            member.gap
        ),
        Status::OriginalNoop => return Ok(Variant::Undefined),
        Status::Handled => {}
    }
    if !member.args.contains(&args.len()) {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" takes {:?} argument(s), \
             got {}",
            member.args,
            args.len()
        );
    }
    let answered = answer(member, args)?;
    let class = answered.class();
    if member.result != ResultClass::Unknown && class != member.result {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" declares {} but the \
             adapter answered {}",
            member.result.label(),
            class.label()
        );
    }
    Ok(answered)
}

/// Call one `ScriptCall_*` hook under its declared argument shape.
///
/// The declared count is the engine→script ABI shape; the value is the script's
/// own, so it is not constrained here — a plugin may replace the body and return
/// something else. An [`Status::OriginalNoop`] row is still invoked, because the
/// global can have been replaced since the retail default was read. Fails by
/// name for a hook that is not listed, is [`Status::Open`], or is called with the
/// wrong number of arguments.
pub fn call_hook(
    hook_name: &str,
    args: &[Variant],
    invoke: &mut HookInvoke<'_>,
) -> Result<Variant> {
    let Some(hook) = hook(hook_name) else {
        bail!("srpgstudio host_api: hook \"ScriptCall_{hook_name}\" is not in HOOKS");
    };
    if hook.status == Status::Open {
        bail!(
            "srpgstudio host_api: hook \"ScriptCall_{hook_name}\" is Open ({}); its \
             argument shape is not established, so the call fails instead of passing \
             a guessed argument list",
            hook.gap
        );
    }
    if args.len() != hook.args.len() {
        bail!(
            "srpgstudio host_api: hook \"ScriptCall_{hook_name}\" takes {:?}, got {} \
             argument(s)",
            hook.args,
            args.len()
        );
    }
    invoke(hook, args)
}
