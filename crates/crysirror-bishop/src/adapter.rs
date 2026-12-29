// SPDX-License-Identifier: MIT
//! The Bishop factory and its host registration (engine id `bishop`).
//!
//! The adapter is the composition root the 02.4 [`Machine`] was missing: it
//! validates the launch configuration, hands [`crysirror_core::vm::VmAdapter`]
//! calls to the machine, and registers the factory under `bishop` so
//! `crysirror-launch` can create a session from a project's client spec.
//!
//! ## What a session is
//!
//! Nothing is read at construction: [`Machine::new`] only builds the shared Lua
//! VM, binds the three host names (`LoadExScript`, `OutputData`, `InputData`)
//! and validates the configuration. The first admitted [`step`](BishopVm::step)
//! is the boot: `data/embed.bsa` is mounted through the shared
//! [`crysirror_resource::FormatRegistry`], `boot.lua` runs on the shared
//! [`crysirror_lua::Lua`] in [`DIALECT`], and `data/bsxx.dat` opens as the
//! `bishop-bsx-3.3` scenario container.
//!
//! ## What a session is not
//!
//! The retail boot does not reach gameplay, and this module says so instead of
//! pretending otherwise:
//!
//! - `boot.lua` requests six `LoadExScript` units whose bodies are in no shipped
//!   `data/` file, so the boot script stops there with the unit's name.
//! - Every BSXScript record the machine decodes fails with its program counter
//!   and, for the two native-call forms, its target: the instruction effects are
//!   not recovered.
//! - `OutputData`/`InputData` have no recovered native stream contract,
//! so the original save cannot be produced from a
//!   session. The **rewritten save — not a restoration** (design §02.10.10)
//!   is the adapter's own schema-1 session snapshot on the client Save mount;
//!   the title 读取 item and the two script bindings use that store, and the
//!   Game scene has an in-game `F5`/`F9` entry (0–26 slot store).
//!
//! `snapshot`/`restore` refuse by name because the shared Lua VM exposes no
//! state serialisation: a snapshot that cannot restore
//! the script state would be a save file that silently loses the game.
//!
//! ## The rewritten entry and title scene (02.10g/h)
//!
//! The four `0x37` engine-entry bodies hand off to [`crate::entry::SceneManager`]
//! (design §02.10.8): the `title` handoff shows the rewritten title menu
//! (`crate::title_scene` — rewritten title scene, not a restoration), 开始
//! enters the Game scene at `prologue`, and a VM stop in `Game` becomes a
//! visible `Blocked` diagnostic that keeps the session alive. The other three
//! handoffs are a named skip (`opening`) or a named `Open`
//! (`staffroll`/`map_main`).
//!
//! ## The rewritten game-scene execution (02.10.9)
//!
//! The Game scene runs under the runtime execution table
//! ([`Machine::begin_game_execution`], design §02.10.9.6): the operators the
//! flow meets (the `0x1B`/`0x1C` steps, the six comparison forms, the
//! arithmetic/logic family, `0x1A`/`0x3D`, `temp[0]` jumps) run their
//! recovered interpreter semantics, and unread compact commands stay recorded
//! no-ops; every executed definition records one note per site.
//! **This is `rewritten game-scene execution —
//! not a restoration`**: the compact command effects and the retail scene
//! selection are still unrecovered, and operators outside the table still stop
//! the session with their names, which the `Blocked` state draws.
//!
//! ## The playable Game scene (M2 05.1/05.2)
//!
//! The Game scene draws the copy's own background art: a `0x1e` `bg*` object
//! reads its `Graphics.bsa` `bg/<name>.bsg` entry (or the `bsxx.cfg` `sfx bg`
//! substitute) and publishes shared `Visual::Sprite` layers under the text
//! (`vm::BACKGROUND_VISUAL_BASE`), and a line shown before the first `0x1e`
//! `bg*` object draws the copy's first `bg/*.bsg` backdrop instead of a black
//! canvas (`vm::Machine::ensure_background`). The delivered path's named gaps
//! are classified in [`PLAYABLE_GAPS`]: eleven are closed by the rewritten
//! title/game layer (LEFT/RIGHT/CTRL title keys, in-game F5/F9 save/load and
//! title 读取, backlog/auto/skip, settings overlay, Game→Title return,
//! `0x33`/`0x34` select menu, backlog/scroll-bar paging) and two are named
//! `Absent` with their evidence (`transition`, `modal-overlay`).

use crate::entry::{Scene, SceneManager};
use crate::save::{self, SavedScene, SessionSnapshot};
use crate::title_scene::{
    ChannelLiveness, DIAGNOSTIC_VISUAL_ID, MuseumReading, TitleEvent,
};
use crate::vm::{
    CANVAS, FRAME_MS, Machine, PROFILE, SaveHelper, SaveRequest, TEXT_FACE,
};
use anyhow::{Context, Result, anyhow, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame, SIMPLE_TEXT_LAYOUT, buttons},
    state::{ClientId, Color, Command, Rect, TextRun, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use std::sync::Arc;

/// Factory name and engine id, frozen by the domain proposal.
pub const ENGINE_ID: &str = "bishop";

/// The terminal state of one named Bishop playable-loop gap (M2 closure).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapState {
    /// Closed by an engine surface; `evidence` names where it lives.
    Closed,
    /// The delivered path carries no such surface; `evidence` names why.
    Absent,
    /// Unclassified: the delivery gate refuses a table carrying this state.
    Open,
}

impl GapState {
    /// The diagnostics spelling of this state.
    pub fn label(self) -> &'static str {
        match self {
            GapState::Closed => "closed",
            GapState::Absent => "absent",
            GapState::Open => "open",
        }
    }
}

/// One named delivery gap of the Bishop playable loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayableGap {
    pub id: &'static str,
    pub state: GapState,
    pub evidence: &'static str,
}

/// The 13 named Bishop playable-loop gaps of the M2 closure: every entry is
/// `Closed` (carried by an engine surface through the rewritten title/game
/// layer) or `Absent` (the delivered path has no such surface, with the
/// evidence named); no entry stays `Open`.
///
/// `Closed` covers the title cursor/cancel keys (LEFT/RIGHT/CTRL), the
/// rewritten in-game save/load keys and title 读取, the backlog, auto and skip
/// modes, the settings overlay, the Game→Title return, the `0x33`/`0x34`
/// select menu and the backlog/scroll-bar paging. `Absent` names the two
/// surfaces the delivered data carries no decoded carrier for: transitions
/// (the `0x28`/`0x26` mask commands stay recorded no-ops) and the save
/// confirmation modal overlay (the rewritten save is the immediate schema-1
/// store).
pub const PLAYABLE_GAPS: &[PlayableGap] = &[
    PlayableGap {
        id: "control-left",
        state: GapState::Closed,
        evidence: "title_scene.rs TitleMenu::tick: LEFT (like UP) moves the cursor to the previous item, cyclic",
    },
    PlayableGap {
        id: "control-right",
        state: GapState::Closed,
        evidence: "title_scene.rs TitleMenu::tick: RIGHT (like DOWN) moves the cursor to the next item, cyclic",
    },
    PlayableGap {
        id: "control-cancel",
        state: GapState::Closed,
        evidence: "title_scene.rs TitleMenu::tick: CTRL cancels like ESCAPE (cursor reset, diagnostic and listed slot cleared)",
    },
    PlayableGap {
        id: "save",
        state: GapState::Closed,
        evidence: "adapter.rs BishopVm::save_session/load_session with IN_GAME_SAVE_KEY F5 / IN_GAME_LOAD_KEY F9 slot 0; the title 读取 item lists and loads the rewritten slot",
    },
    PlayableGap {
        id: "backlog",
        state: GapState::Closed,
        evidence: "vm.rs Machine::tick_ui: TAB/wheel opens the message backlog (BACKLOG_VISUAL_ID); ESC/ENTER/TAB close",
    },
    PlayableGap {
        id: "auto",
        state: GapState::Closed,
        evidence: "vm.rs Machine::tick_ui: KEY_A toggles auto advance (AUTO_ADVANCE_MS)",
    },
    PlayableGap {
        id: "skip",
        state: GapState::Closed,
        evidence: "vm.rs Machine::tick_ui: CTRL toggles skip; a waiting line advances on the next tick",
    },
    PlayableGap {
        id: "config",
        state: GapState::Closed,
        evidence: "title_scene.rs ConfigOverlay: 设置 opens the adapter settings overlay and persists bishop/config/settings.json",
    },
    PlayableGap {
        id: "return_title",
        state: GapState::Closed,
        evidence: "adapter.rs BishopVm::tick_game: MOUSE_RIGHT returns to Title through SceneManager::return_to_title",
    },
    PlayableGap {
        id: "choice",
        state: GapState::Closed,
        evidence: "vm.rs Machine::exec_select_option/exec_select_end: 0x33/0x34 rows draw through SELECT_VISUAL_ID and the pick writes #select_type",
    },
    PlayableGap {
        id: "page",
        state: GapState::Closed,
        evidence: "vm.rs Machine::tick_ui backlog paging PAGE_UP/PAGE_DOWN/WHEEL with BACKLOG_PAGE_LINES; units/scroll_bar.rs wheel/page stepping",
    },
    PlayableGap {
        id: "transition",
        state: GapState::Absent,
        evidence: "the reachable Game flow stages no decoded transition: the 0x28 mask commands (mask_move/mask_morning) and 0x26 stay recorded no-ops (command table recovered only at opcode→vtable level) and the flow reaches the 0x37 custom map handoff without a transition surface",
    },
    PlayableGap {
        id: "modal-overlay",
        state: GapState::Absent,
        evidence: "the rewritten save is the immediate schema-1 store (F5/F9, no native save dialog): no save confirmation overlay face exists; the title ConfigOverlay/MuseumView own modal input on the menu plane",
    },
];

/// The gaps a table still leaves `Open`: empty for [`PLAYABLE_GAPS`]. The
/// delivery gate reads this list; a non-empty result rejects the table.
pub fn unresolved_gaps(gaps: &[PlayableGap]) -> Vec<&'static str> {
    gaps.iter()
        .filter(|gap| gap.state == GapState::Open)
        .map(|gap| gap.id)
        .collect()
}

/// Schema of the rewritten session save (design §02.10.10) and of the
/// `VmAdapter` snapshot identifier.
///
/// The two are distinct artefacts: `snapshot`/`restore` still refuse because
/// the shared Lua VM exposes no state serialisation,
/// while the save face writes [`crate::save::SessionSnapshot`] through the
/// client Save mount. Both identify their payloads with
/// this schema so a future format cannot collide with schema 1.
pub use crate::save::SNAPSHOT_SCHEMA;

/// The launch configuration.
///
/// It is the machine's own [`crate::vm::Config`] and not a second copy: the
/// launch plan, the factory and the machine all read the same `archives` and
/// `canvas` fields, and there is one validator for them.
pub use crate::vm::Config;

/// One Bishop client.
pub struct BishopVm {
    /// The client this session's shared services are scoped to.
    client: ClientId,
    machine: Machine,
    /// The adapter-owned scene manager (design §02.10.8): entry-body handoffs,
    /// the title scene and the Game/Blocked states.
    scenes: SceneManager,
    /// The last failure, kept for [`diagnostics`](VmAdapter::diagnostics): the
    /// host boundary flattens the cause chain into one message.
    error: Option<String>,
}

impl BishopVm {
    /// A session that has not booted yet.
    ///
    /// The machine validates the configuration (canonical archive paths, the
    /// boot volume listed, canvas in range) before a session exists, so a
    /// misconfigured client fails here rather than on its first frame.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        let mut scenes = SceneManager::new();
        scenes.set_archives(
            config.graphics_archive().to_owned(),
            config.config_archive().to_owned(),
        );
        Ok(Self {
            client,
            machine: Machine::new(client, config).context("Bishop session")?,
            scenes,
            error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The scene manager's state, for evidence and diagnostics.
    pub fn scenes(&self) -> &SceneManager {
        &self.scenes
    }

    /// The last failure text, if the session failed.
    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Records a failure once and hands it to the host boundary.
    fn fail(&mut self, error: anyhow::Error) -> Error {
        let message = format!("{error:#}");
        self.error = Some(message.clone());
        Error::Io(message)
    }

    /// Saves the live Game session as one rewritten save slot (design
    /// §02.10.10).
    ///
    /// **rewritten save — not a restoration.** The write goes through
    /// `boot.lua`'s own `StoreCommonData` helper (the script's readable call
    /// surface), whose `OutputData` binding records the request; the adapter
    /// builds the schema-1 session snapshot and commits it with the shared
    /// atomic storage write. Only the Game scene is savable, and not while a
    /// select menu waits (schema 1 carries no option rows or focus);
    /// Boot/Title/Blocked carry no game progress and fail by name.
    pub fn save_session(&mut self, host: &mut dyn HostServices, slot: u32) -> anyhow::Result<()> {
        ensure!(
            matches!(self.scenes.scene(), Scene::Game),
            "Bishop rewritten save is taken in the Game scene only, not {:?}; the title scene \
             carries no game progress",
            self.scenes.scene()
        );
        ensure!(
            !self.machine.choice_wait(),
            "Bishop rewritten save is refused while a script select menu waits: schema 1 carries \
             no option rows or focus, so the restore would resume past the menu without a \
             selection"
        );
        let request = self
            .machine
            .call_save_helper(host, SaveHelper::StoreCommon, slot)?;
        ensure!(
            request == SaveRequest::Output { slot },
            "Bishop StoreCommonData recorded {request:?}, not the OutputData request for slot \
             {slot}"
        );
        let snapshot = SessionSnapshot::from_machine(
            &self.machine,
            SavedScene::Game,
            self.scenes.menu().cursor(),
            host.now_ms(),
        )?;
        save::write_session(host, self.client, slot, &snapshot)
    }

    /// Loads one rewritten save slot into the live session (design §02.10.10).
    ///
    /// The read validates the whole envelope before the machine or the scene
    /// changes; a corrupt or absent slot fails by name and leaves the session
    /// untouched. The script's own `RestoreCommonData` helper is the call
    /// surface, the same one the save path uses.
    pub fn load_session(&mut self, host: &mut dyn HostServices, slot: u32) -> anyhow::Result<()> {
        let request = self
            .machine
            .call_save_helper(host, SaveHelper::RestoreCommon, slot)?;
        ensure!(
            request == SaveRequest::Input { slot },
            "Bishop RestoreCommonData recorded {request:?}, not the InputData request for slot \
             {slot}"
        );
        let snapshot = save::read_session(host, self.client, slot)?.with_context(|| {
            format!(
                "Bishop rewritten save slot no{slot:03} holds no save; nothing to load"
            )
        })?;
        // 07.4: the previous scene's text layers are reset before the session is
        // replaced. A refused slot leaves the live line/menu republished by the
        // reset, so the visual scene stays coherent; a successful load
        // republishes the snapshot's own line below.
        self.machine.clear_scene_layers(host)?;
        self.scenes.load_session(&mut self.machine, &snapshot)?;
        self.machine.redraw_message(host)?;
        // 07.1: a loaded session replaces the live scene, so the channels the
        // previous state started stop before the Game scene resumes.
        self.machine.stop_all_audio(host)?;
        Ok(())
    }

    /// Applies the save requests the script bindings recorded during one
    /// machine step. A request recorded before the session booted surfaces on
    /// the first post-boot tick and is refused there by name (no session
    /// state exists to save), never dropped silently.
    fn apply_save_requests(&mut self, host: &mut dyn HostServices) -> anyhow::Result<()> {
        while let Some(request) = self.machine.take_save_request() {
            match request {
                SaveRequest::Output { slot } => self.save_session(host, slot)?,
                SaveRequest::Input { slot } => self.load_session(host, slot)?,
            }
        }
        Ok(())
    }

    /// One `Game` tick with the in-game save/load entry (07.2).
    ///
    /// The quick keys are consumed before the script sees the frame: `F5`
    /// writes the live session to slot 0 through the same script helper and
    /// rewritten store the title 读取 path uses, `F9` loads it. A failed write
    /// or a corrupt slot is recorded on [`last_error`](Self::last_error) and
    /// the session keeps running; the load path validates the whole envelope
    /// before the machine changes, so a bad slot never clobbers live state.
    fn tick_game(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if input.buttons_pressed & IN_GAME_MENU_KEY != 0 {
            if let Err(error) = self.return_to_title(host) {
                self.error = Some(format!("in-game menu: {error:#}"));
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        if input.buttons_pressed & (IN_GAME_SAVE_KEY | buttons::SHIFT) != 0 {
            if let Err(error) = self.save_session(host, IN_GAME_SAVE_SLOT) {
                self.error = Some(format!("in-game save: {error:#}"));
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        if input.buttons_pressed & IN_GAME_LOAD_KEY != 0
            || (!self.machine.backlog_open() && input.buttons_pressed & buttons::PAGE_DOWN != 0)
        {
            if let Err(error) = self.load_session(host, IN_GAME_SAVE_SLOT) {
                self.error = Some(format!("in-game load: {error:#}"));
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        self.tick_machine(host, input, instruction_budget, true)
    }

    /// The Game→Title return route (07.4): the scene manager re-enters the
    /// script's own `title` body, the Game text layers are cleared, the
    /// `Blocked` diagnostic line is removed and the scene's audio stops. The
    /// next Title tick re-prepares the menu, so 开始/读取 work again.
    fn return_to_title(&mut self, host: &mut dyn HostServices) -> anyhow::Result<()> {
        self.scenes.return_to_title(&mut self.machine, host)?;
        host.submit(
            self.client,
            &[Command::RemoveVisual {
                id: DIAGNOSTIC_VISUAL_ID,
            }],
        )
        .map_err(|error| anyhow!("Bishop return-to-title diagnostic removal: {error}"))?;
        self.machine.stop_all_audio(host)?;
        Ok(())
    }

    /// One machine tick: entry-body handoffs reach the scene manager; a VM
    /// stop in the `Game` scene becomes a visible `Blocked` state instead of
    /// killing the session (design §02.10.8.2). `Boot` keeps the fail-by-name
    /// chain unchanged.
    fn tick_machine(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
        game: bool,
    ) -> crysirror_core::Result<VmYield> {
        match self.machine.step(host, input, instruction_budget) {
            Ok(yielded) => {
                if let Err(error) = self.apply_save_requests(host) {
                    return Err(self.fail(error));
                }
                if let Some(handoff) = self.machine.take_entry_handoff() {
                    let previous = self.scenes.scene().clone();
                    if let Err(error) = self.scenes.on_handoff(&mut self.machine, handoff) {
                        return Err(self.fail(error));
                    }
                    // 07.4: a `title` handoff out of the Game/Blocked scene is
                    // a scene return; the game text layers do not survive it.
                    if matches!(self.scenes.scene(), Scene::Title)
                        && matches!(previous, Scene::Game | Scene::Blocked { .. })
                    {
                        if let Err(error) = self.machine.clear_game_visuals(host) {
                            return Err(self.fail(error));
                        }
                    }
                    // 07.1: the scene changed to Title; the script's audio
                    // channels belong to the scene that started them.
                    if matches!(self.scenes.scene(), Scene::Title) {
                        if let Err(error) = self.machine.stop_all_audio(host) {
                            return Err(self.fail(error));
                        }
                    }
                }
                Ok(yielded)
            }
            Err(error) => {
                if !game {
                    return Err(self.fail(error));
                }
                let message = format!("{error:#}");
                if let Err(note) = self.scenes.note_game_stop(message) {
                    return Err(self.fail(note));
                }
                self.draw_blocked(host)?;
                Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS))
            }
        }
    }

    /// One `Title` tick: the rewritten menu eats the input (the machine stays
    /// suspended). Every item is served (07.4): 开始/读取 hand the scene to
    /// `Game`, 开场 enters the script's `opening` label, 退出 reports
    /// `Halted`, and 设置/博物馆 run their adapter-owned overlays inside the
    /// menu.
    fn tick_title(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
    ) -> crysirror_core::Result<VmYield> {
        self.scenes.menu_mut().set_channel_liveness(ChannelLiveness {
            bgm: self.machine.audio_channel_live(crate::audio::BGM_CHANNEL),
            se: self.machine.audio_channel_live(crate::audio::SE_CHANNEL),
            voice: self.machine.audio_channel_live(crate::audio::VOICE_CHANNEL),
        });
        let reading = self.museum_reading();
        self.scenes.menu_mut().set_museum_reading(reading);
        let event = match self.scenes.menu_mut().tick(self.client, input, host) {
            Ok(event) => event,
            Err(error) => return Err(self.fail(error)),
        };
        match event {
            TitleEvent::Start => {
                if let Err(error) = self.scenes.start_game(&mut self.machine) {
                    return Err(self.fail(error));
                }
                if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                    return Err(self.fail(error));
                }
                // 07.1: leaving Title stops the title SE channels the menu
                // started; the Game scene starts its own audio.
                if let Err(error) = self.machine.stop_all_audio(host) {
                    return Err(self.fail(error));
                }
            }
            TitleEvent::Opening => {
                if let Err(error) = self.scenes.start_opening(&mut self.machine) {
                    return Err(self.fail(error));
                }
                if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                    return Err(self.fail(error));
                }
                if let Err(error) = self.machine.stop_all_audio(host) {
                    return Err(self.fail(error));
                }
            }
            TitleEvent::Quit => {
                if let Err(error) = self.scenes.quit() {
                    return Err(self.fail(error));
                }
                if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                    return Err(self.fail(error));
                }
                if let Err(error) = self.machine.stop_all_audio(host) {
                    return Err(self.fail(error));
                }
                return Ok(VmYield::Halted);
            }
            TitleEvent::Load => {
                // The menu listed the slot on the previous confirm; the adapter
                // loads it through the script helper and the rewritten store. A
                // corrupt/absent slot stays a visible Title diagnostic and the
                // session lives (design §02.10.10.3).
                let slot = self.scenes.menu_mut().take_pending_load();
                let result = match slot {
                    Some(slot) => self.load_session(host, slot),
                    None => Err(anyhow!(
                        "Bishop title 读取 reported a load without a listed slot"
                    )),
                };
                match result {
                    Ok(()) => {
                        if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                            return Err(self.fail(error));
                        }
                    }
                    Err(error) => self
                        .scenes
                        .menu_mut()
                        .set_diagnostic(format!("读取: {error:#}")),
                }
            }
            TitleEvent::Idle => {}
        }
        Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS))
    }

    /// The measured museum counters the museum view displays.
    fn museum_reading(&self) -> MuseumReading {
        let value = |name: &str| match self.machine.script_variable_named(name) {
            Some(crate::vm::ScriptValue::Integer(value)) => Some(value),
            _ => None,
        };
        MuseumReading {
            cg_rate: value("#museum_cg_rate"),
            st_rate: value("#museum_st_rate"),
            museum_state: value("@museum_state"),
        }
    }

    /// One `Blocked` tick: confirming starts the declared game text,
    /// anything else is a frame wait and the
    /// session stays alive.
    fn tick_blocked(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if input.buttons_pressed & buttons::ENTER == 0 || self.machine.text_started() {
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        if let Err(error) = self.scenes.begin_game_text(&mut self.machine) {
            return Err(self.fail(error));
        }
        // The same tick displays the first line: the machine executes the
        // program's first `0x1d` with an empty frame so the confirm that opened
        // the text does not immediately dismiss the line it produced.
        self.tick_machine(host, InputFrame::default(), instruction_budget, true)
    }

    /// Draws the `Blocked` message through the shared text surface.
    fn draw_blocked(&mut self, host: &mut dyn HostServices) -> crysirror_core::Result<()> {
        let Scene::Blocked { message } = self.scenes.scene() else {
            return Ok(());
        };
        let text = message.clone();
        let command = Command::PutVisual {
            id: DIAGNOSTIC_VISUAL_ID,
            node: VisualNode {
                z: 0x3000,
                visual: Visual::Text(TextRun {
                    text,
                    font: TEXT_FACE.to_owned(),
                    size_px: 24,
                    bounds: Rect {
                        x: 64,
                        y: 640,
                        width: 896,
                        height: 60,
                    },
                    color: Color([0xFF, 0x80, 0x60, 0xFF]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                }),
            },
        };
        if let Err(error) = host.submit(self.client, &[command]) {
            return Err(self.fail(anyhow!("Bishop Blocked diagnostic draw: {error}")));
        }
        Ok(())
    }
}

/// In-game quick save key (07.2): writes slot 0 in the Game scene.
pub const IN_GAME_SAVE_KEY: u64 = buttons::F5;
/// In-game quick load key (07.2): loads slot 0 in the Game scene.
pub const IN_GAME_LOAD_KEY: u64 = buttons::F9;
/// In-game menu key (07.4): returns to the Title menu from the Game scene.
///
/// The right mouse button is the adapter's declared menu-return action; the
/// native key/mouse table is unreadable.
pub const IN_GAME_MENU_KEY: u64 = buttons::MOUSE_RIGHT;
/// The slot the in-game quick keys use.
pub const IN_GAME_SAVE_SLOT: u32 = 0;

impl VmAdapter for BishopVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        SNAPSHOT_SCHEMA
    }

    /// The boot script seeds helpers and requests six `LoadExScript` units
    /// before its first stop; the 1024-instruction default would stretch that
    /// over minutes at one step per frame. The host clamps this to 100_000.
    fn instruction_budget(&self) -> u32 {
        100_000
    }

    /// One owner tick: the scene decides who consumes it (design §02.10.8.2).
    ///
    /// In the `Title` scene the rewritten menu eats the input and the machine
    /// stays suspended; in `Game` the machine gets every input; while
    /// `Blocked`, the tick is a frame wait and the session stays alive.
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match self.scenes.scene() {
            Scene::Title => self.tick_title(host, input),
            Scene::Blocked { .. } => self.tick_blocked(host, input, instruction_budget),
            Scene::Game => self.tick_game(host, input, instruction_budget),
            Scene::Boot => self.tick_machine(host, input, instruction_budget, false),
            Scene::Quit => Ok(VmYield::Halted),
        }
    }

    /// Refused by name: the shared Lua VM has no state serialisation, so a
    /// snapshot could not restore the script state it claims to carry.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop snapshot: the shared Lua VM exposes no state serialisation, so a \
             snapshot could not restore the script state",
        ))
    }

    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop restore: the shared Lua VM exposes no state serialisation",
        ))
    }

    /// The **original** native container is still unrecovered: its body layout
    /// is not established, so nothing is exported
    /// rather than writing a guessed container into the user's Save mount. The
    /// rewritten session save (design §02.10.10) is the adapter's own format
    /// and is not offered as the original file.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop original save export: the native container's field layout is not recovered; the rewritten session save is a different format",
        ))
    }

    fn import_original_save(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop original save import: the native container's field layout is not recovered; the rewritten session save is a different format",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let machine = &self.machine;
        let scenes = &self.scenes;
        let value = serde_json::json!({
            "engine": ENGINE_ID,
            "profile": machine.program().map_or(PROFILE, |program| program.profile()),
            "canvas": CANVAS,
            "dialect": format!("{:?}", machine.dialect()),
            "boot_volume": machine.config().boot_volume(),
            "script_pack": machine.config().script_pack(),
            "archives": machine.config().archives.len(),
            "boot_chain": machine.boot_chain(),
            "pc": machine.pc(),
            "halted": machine.halted(),
            "script_end": machine
                .script_end()
                .map(|end| serde_json::json!({ "label": end.label, "pc": end.pc })),
            "suspended": machine.suspended(),
            "scene": match scenes.scene() {
                crate::entry::Scene::Boot => "boot",
                crate::entry::Scene::Title => "title",
                crate::entry::Scene::Game => "game",
                crate::entry::Scene::Blocked { .. } => "blocked",
                crate::entry::Scene::Quit => "quit",
            },
            "scene_handoffs": scenes.handoffs().len(),
            "scene_diagnostics": scenes.diagnostics(),
            // The delivery's title face, named with the body it was measured
            // from: the retail `title` body carries no player surface, so the
            // mode is the rewritten fallback.
            "title_menu": scenes.title_body().map(|body| serde_json::json!({
                "mode": "rewritten-fallback",
                "label": body.label,
                "entry": body.entry,
                "end": body.end,
                "instructions": body.instructions,
                "options": body.options,
                "messages": body.messages,
            })),
            "text_started": machine.text_started(),
            "game_execution": machine.game_execution(),
            "game_execution_notes": machine.execution_notes(),
            // 07.1 audio: the mounted volumes, the visible miss log and the
            // channel state the adapter resets on scene changes.
            "audio": {
                "archives": machine.audio().archives().iter().map(|archive| serde_json::json!({
                    "source": archive.source,
                    "role": archive.role.label(),
                    "entries": archive.entries,
                })).collect::<Vec<_>>(),
                "diagnostics": machine.audio().diagnostics(),
                "misses": machine.audio().misses(),
                "live": {
                    "bgm": machine.audio_channel_live(crate::audio::BGM_CHANNEL),
                    "se": machine.audio_channel_live(crate::audio::SE_CHANNEL),
                    "voice": machine.audio_channel_live(crate::audio::VOICE_CHANNEL),
                },
            },
            "message": machine.message().map(|line| serde_json::json!({
                "index": line.index,
                "key": line.translation_key(),
                "variant": line.variant,
                "speaker": line.character,
                "speaker_name": line.character_name,
                "pc": line.pc,
                "waiting": machine.message_wait(),
            })),
            // 07.4 text/UI and input state: the backlog, the auto/skip modes
            // and the open title overlay.
            "text_ui": {
                "history": machine.history().len(),
                "backlog_open": machine.backlog_open(),
                "auto": machine.auto_advance(),
                "skip": machine.skip_mode(),
            },
            "title_overlay": scenes.menu().overlay_name(),
            "title_settings": scenes.menu().config_settings().map(|settings| serde_json::json!({
                "bgm_gain": settings.bgm_gain,
                "se_gain": settings.se_gain,
                "voice_gain": settings.voice_gain,
                "text_speed": settings.text_speed,
            })),
            "title_menu_cursor": scenes.menu().cursor(),
            "title_menu_diagnostic": scenes.menu().diagnostic(),
            "title_menu_assets": scenes.menu().asset_diagnostics(),
            "playable_gaps": {
                "total": PLAYABLE_GAPS.len(),
                "closed": PLAYABLE_GAPS
                    .iter()
                    .filter(|gap| gap.state == GapState::Closed)
                    .count(),
                "absent": PLAYABLE_GAPS
                    .iter()
                    .filter(|gap| gap.state == GapState::Absent)
                    .count(),
                "open": unresolved_gaps(PLAYABLE_GAPS),
                "entries": PLAYABLE_GAPS
                    .iter()
                    .map(|gap| serde_json::json!({
                        "id": gap.id,
                        "state": gap.state.label(),
                        "evidence": gap.evidence,
                    }))
                    .collect::<Vec<_>>(),
            },
            "error": self.error,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Creates one [`BishopVm`] per client from a project's client spec.
pub struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Bishop executes its native BSXScript flow; a data-VM program has nothing to run"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("Bishop config")?;
        Ok(Box::new(BishopVm::new(client, config)?))
    }
}

/// Registers the Bishop factory. Called once per process by the launch host.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}

#[cfg(test)]
mod playable_loop_tests {
    use super::*;
    use crate::title_scene::{BACKGROUND_ASSET, GRAPHICS_ARCHIVE, MENU, TitleMenu};
    use crate::vm::{
        AUTO_ADVANCE_MS, AUTO_STATUS_VISUAL_ID, BACKGROUND_VISUAL_BASE, BACKGROUND_Z,
        BACKLOG_PAGE_LINES, BACKLOG_VISUAL_ID, BOOT_ARCHIVE, BOOT_SCRIPT, CANVAS, MESSAGE_VISUAL_ID,
        TEXT_FACE, Machine, SCRIPT_PACK,
    };
    use crysirror_core::image_processing::ImageResource;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_core::service::{
        ClientStorage, FileSystem, HostServices, InputFrame, UploadedImage, buttons,
    };
    use crysirror_core::state::{Command, Limits, SceneState, Visual};
    use crysirror_core::vm::VmAdapter;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    const CLIENT: ClientId = ClientId(71);
    const NOW: u64 = 9_000;

    const BOOT: &str = r#"
math.randomseed( 0 );
KEY_A = 0x41;
CommonData = CommonData or {};
PrivateData = PrivateData or {};
function StoreCommonData( _out )
	OutputData( _out, CommonData );
end
function RestoreCommonData( _in )
	InputData( _in, CommonData );
end
"#;

    // ---- synthetic assets --------------------------------------------------

    fn put(value: u32, out: &mut [u8], at: usize) {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn build_bsa(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let count = entries.len();
        let index_size = count * 12;
        let mut data = Vec::new();
        let mut offsets = Vec::with_capacity(count);
        for (_, body) in entries {
            offsets.push(16 + data.len() as u32);
            data.extend_from_slice(body);
        }
        let index_offset = (16 + data.len()) as u32;
        let names_base = index_offset as usize + index_size;
        let mut names = Vec::new();
        let mut records = Vec::with_capacity(index_size);
        for ((name, body), offset) in entries.iter().zip(&offsets) {
            records.extend_from_slice(&(names.len() as i32).to_le_bytes());
            records.extend_from_slice(&offset.to_le_bytes());
            records.extend_from_slice(&(body.len() as u32).to_le_bytes());
            names.extend_from_slice(name.as_bytes());
            names.push(0);
        }
        let mut volume = Vec::with_capacity(names_base + names.len());
        volume.extend_from_slice(b"BSAr");
        volume.extend_from_slice(b"c\0");
        volume.extend_from_slice(&[0, 0]);
        volume.extend_from_slice(&3i16.to_le_bytes());
        volume.extend_from_slice(&(count as i16).to_le_bytes());
        volume.extend_from_slice(&index_offset.to_le_bytes());
        volume.extend_from_slice(&data);
        volume.extend_from_slice(&records);
        volume.extend_from_slice(&names);
        volume
    }

    /// An uncompressed 32-bit `BSS-Graphics` frame filled with one pixel.
    fn bsg_flat(width: u16, height: u16, rgba: [u8; 4]) -> Vec<u8> {
        let unpacked = width as usize * height as usize * 4;
        let mut file = vec![0u8; 0x40];
        file[..13].copy_from_slice(b"BSS-Graphics\0");
        file[0x12..0x16].copy_from_slice(&(unpacked as i32).to_le_bytes());
        file[0x16..0x18].copy_from_slice(&width.to_le_bytes());
        file[0x18..0x1A].copy_from_slice(&height.to_le_bytes());
        file[0x30] = 0;
        file[0x31] = 0;
        file[0x32..0x36].copy_from_slice(&(0x40i32).to_le_bytes());
        file[0x36..0x3A].copy_from_slice(&(unpacked as i32).to_le_bytes());
        let mut data = vec![0u8; unpacked];
        for pixel in data.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
        }
        file.extend_from_slice(&data);
        file
    }

    fn append_name_table(
        out: &mut Vec<u8>,
        index_descriptor: usize,
        blob_descriptor: usize,
        entries: &[&str],
    ) {
        let index_at = out.len() as u32;
        let mut blob = Vec::new();
        let mut offsets = Vec::with_capacity(entries.len());
        for entry in entries {
            offsets.push((blob.len() / 2) as u32);
            for unit in entry.encode_utf16() {
                blob.extend_from_slice(&unit.to_le_bytes());
            }
            blob.extend_from_slice(&[0, 0]);
        }
        for offset in &offsets {
            out.extend_from_slice(&offset.to_le_bytes());
        }
        put(index_at, out, 0x38 + index_descriptor * 8);
        put((offsets.len() * 4) as u32, out, 0x38 + index_descriptor * 8 + 4);
        put(out.len() as u32, out, 0x38 + blob_descriptor * 8);
        put(blob.len() as u32, out, 0x38 + blob_descriptor * 8 + 4);
        out.extend_from_slice(&blob);
    }

    /// One synthetic `BSXScript 3.3` container with the label, object-name,
    /// variable, speaker and message tables the machine indexes.
    fn build_program(
        code: &[u8],
        labels: &[(&str, u32)],
        names: &[&str],
        variables: &[&str],
        speakers: &[&str],
        messages: &[&str],
    ) -> Vec<u8> {
        let code_offset = 0x100usize;
        let index_offset = code_offset + code.len();
        let names_offset = index_offset + labels.len() * 8;
        let mut out = vec![0u8; names_offset];
        out[..10].copy_from_slice(b"BSXScript ");
        out[10..13].copy_from_slice(b"3.3");
        put(0x400, &mut out, 0x10);
        put(3, &mut out, 0x14);
        put(0x56, &mut out, 0x18);
        put(1, &mut out, 0x1C);
        put(0xA8, &mut out, 0x20);
        put(0, &mut out, 0x24);
        put(0, &mut out, 0x28);
        put(code_offset as u32, &mut out, 0x2C);
        put(code.len() as u32, &mut out, 0x30);
        put(0, &mut out, 0x34);
        put(index_offset as u32, &mut out, 0x38);
        put((labels.len() * 8) as u32, &mut out, 0x3C);
        put(names_offset as u32, &mut out, 0x40);
        let mut names_blob = Vec::new();
        let mut name_offsets = Vec::with_capacity(labels.len());
        for (name, _) in labels {
            name_offsets.push((names_blob.len() / 2) as u32);
            for unit in name.encode_utf16() {
                names_blob.extend_from_slice(&unit.to_le_bytes());
            }
            names_blob.extend_from_slice(&[0, 0]);
        }
        put(names_blob.len() as u32, &mut out, 0x44);
        out[code_offset..code_offset + code.len()].copy_from_slice(code);
        for (id, (_, code_off)) in labels.iter().enumerate() {
            put(*code_off, &mut out, index_offset + 8 * id);
            put(name_offsets[id], &mut out, index_offset + 8 * id + 4);
        }
        out.extend_from_slice(&names_blob);
        append_name_table(&mut out, 2, 3, names);
        append_name_table(&mut out, 6, 7, variables);
        append_name_table(&mut out, 10, 11, speakers);
        append_name_table(&mut out, 12, 13, messages);
        out
    }

    fn marker(id: u32) -> Vec<u8> {
        let mut bytes = vec![0x38];
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes
    }

    fn operand(op: u8, value: u32) -> Vec<u8> {
        let mut bytes = vec![op];
        bytes.extend_from_slice(&value.to_le_bytes());
        bytes
    }

    fn mov18(dest_kind: u8, dest_id: u32, source_kind: u8, source_value: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 18];
        bytes[0] = 0x12;
        bytes[6] = dest_kind;
        bytes[7] = 1;
        bytes[8..12].copy_from_slice(&dest_id.to_le_bytes());
        bytes[12] = source_kind;
        bytes[13] = 1;
        bytes[14..18].copy_from_slice(&source_value.to_le_bytes());
        bytes
    }

    fn message_line(message: u32) -> Vec<u8> {
        let mut bytes = vec![0x1D, 0];
        bytes.extend_from_slice(&message.to_le_bytes());
        bytes
    }

    // ---- recording host ----------------------------------------------------

    struct TestHost {
        assets: Vec<(String, Vec<u8>)>,
        now: u64,
        commands: Vec<Command>,
        scene: SceneState,
        published: Vec<[u32; 2]>,
        saves: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    }

    impl TestHost {
        fn new(assets: &[(&str, Vec<u8>)]) -> Self {
            Self {
                assets: assets
                    .iter()
                    .map(|(name, bytes)| ((*name).to_owned(), bytes.clone()))
                    .collect(),
                now: NOW,
                commands: Vec::new(),
                scene: SceneState::default(),
                published: Vec::new(),
                saves: Arc::new(Mutex::new(BTreeMap::new())),
            }
        }
    }

    struct SaveStore(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

    impl ClientStorage for SaveStore {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            assert_eq!(path.mount(), Mount::Save);
            self.0
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(crysirror_core::Error::NotFound)
        }

        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
            assert_eq!(path.mount(), Mount::Save);
            self.0
                .lock()
                .unwrap()
                .insert(path.relative().to_owned(), data.to_vec());
            Ok(())
        }

        fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
            assert_eq!(path.mount(), Mount::Save);
            self.0
                .lock()
                .unwrap()
                .remove(path.relative())
                .map(|_| ())
                .ok_or(crysirror_core::Error::NotFound)
        }

        fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
            assert_eq!(mount, Mount::Save);
            let prefix = if dir.is_empty() {
                String::new()
            } else {
                format!("{dir}/")
            };
            Ok(self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter_map(|path| path.strip_prefix(&prefix))
                .filter(|rest| !rest.contains('/'))
                .map(str::to_owned)
                .collect())
        }
    }

    impl FileSystem for TestHost {
        fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            assert_eq!(client, CLIENT);
            assert_eq!(path.mount(), Mount::Asset);
            self.assets
                .iter()
                .find(|(name, _)| name == path.relative())
                .map(|(_, bytes)| bytes.clone())
                .ok_or(crysirror_core::Error::NotFound)
        }

        fn write_atomic(
            &mut self,
            _: ClientId,
            _: &VfsPath,
            _: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
    }

    impl HostServices for TestHost {
        fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
            assert_eq!(client, CLIENT);
            self.scene.apply_batch(client, commands, Limits::default())?;
            self.commands.extend_from_slice(commands);
            Ok(())
        }

        fn now_ms(&self) -> u64 {
            self.now
        }

        fn publish_image_resource(
            &mut self,
            client: ClientId,
            id: u32,
            image: Arc<dyn ImageResource>,
        ) -> crysirror_core::Result<UploadedImage> {
            assert_eq!(client, CLIENT);
            let size = image.size();
            let path = VfsPath::new(
                Mount::Asset,
                &format!("__image_resource/{}-{id}", self.published.len()),
            )?;
            self.published.push(size);
            Ok(UploadedImage {
                path,
                size,
                opaque: image.opaque(),
            })
        }

        fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
            assert_eq!(client, CLIENT);
            Ok(Arc::new(SaveStore(self.saves.clone())))
        }
    }

    fn config() -> Config {
        Config {
            archives: vec![BOOT_ARCHIVE.to_owned()],
            canvas: CANVAS,
        }
    }

    fn graphics_bsa(extra: &[(&str, &[u8])]) -> Vec<u8> {
        let background = bsg_flat(4, 3, [0x20, 0x30, 0x40, 0xFF]);
        let menu: &[u8] = b"menu";
        let mut entries: Vec<(String, Vec<u8>)> = vec![(BACKGROUND_ASSET.to_owned(), background)];
        for item in MENU {
            entries.push((item.asset.to_owned(), menu.to_vec()));
        }
        for (name, bytes) in extra {
            entries.push(((*name).to_owned(), bytes.to_vec()));
        }
        let refs: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        build_bsa(&refs)
    }

    /// A title handoff followed by a Game scene whose `prologue` stages
    /// `0x1e(object, 1)` and displays message 0.
    fn play_scene_pack(object: &str, message: &str) -> Vec<u8> {
        let mut code = Vec::new();
        code.extend(marker(0));
        code.extend(operand(0x03, 1));
        let title = code.len();
        code.extend(marker(1));
        code.extend(mov18(4, 1, 1, 0));
        code.push(0x37);
        let prologue = code.len();
        code.extend(marker(2));
        code.extend(mov18(4, 1, 1, 1));
        code.extend(mov18(4, 2, 0, 1));
        code.push(0x1E);
        code.extend(message_line(0));
        let done = code.len();
        code.extend(marker(3));
        let labels = [
            ("boot", 0u32),
            ("title", title as u32),
            ("prologue", prologue as u32),
            ("done", done as u32),
        ];
        build_program(
            &code,
            &labels,
            &["title", object],
            &["#day", "#time"],
            &["？？？"],
            &[message],
        )
    }

    fn text_ui_pack(lines: usize) -> Vec<u8> {
        let mut code = marker(0);
        for index in 0..lines as u32 {
            code.extend(message_line(index));
        }
        let done = code.len();
        code.extend(marker(1));
        let messages: Vec<String> = (0..lines).map(|index| format!("行{index}")).collect();
        let message_refs: Vec<&str> = messages.iter().map(String::as_str).collect();
        build_program(
            &code,
            &[("boot", 0), ("done", done as u32)],
            &[],
            &[],
            &[],
            &message_refs,
        )
    }

    fn press(mask: u64) -> InputFrame {
        InputFrame {
            buttons_pressed: mask,
            ..Default::default()
        }
    }

    fn boot_to_title(vm: &mut BishopVm, host: &mut TestHost) {
        vm.step(host, InputFrame::default(), 100_000)
            .expect("the boot script runs");
        vm.step(host, InputFrame::default(), 100_000)
            .expect("the boot body reaches the title handoff");
        assert_eq!(vm.scenes().scene(), &Scene::Title);
        vm.step(host, InputFrame::default(), 100)
            .expect("the title menu prepares");
    }

    fn enter_play(vm: &mut BishopVm, host: &mut TestHost) {
        boot_to_title(vm, host);
        vm.step(host, press(buttons::ENTER), 100)
            .expect("开始 enters the game");
        assert_eq!(vm.scenes().scene(), &Scene::Game);
    }

    /// The acceptance predicate of one play frame: a background sprite layer
    /// anchored at the canvas size below the message text z.
    fn play_frame_has_background(commands: &[Command]) -> bool {
        commands.iter().any(|command| match command {
            Command::PutVisual { id, node } if *id == BACKGROUND_VISUAL_BASE => {
                matches!(&node.visual, Visual::Sprite(sprite)
                    if sprite.bounds.width == CANVAS[0] && sprite.bounds.height == CANVAS[1])
                    && node.z < 0x2000
            }
            _ => false,
        })
    }

    // ---- 05.1: the play scene draws a declared background ------------------

    #[test]
    fn m2_bishop_play_scene_renders_background() {
        let background = bsg_flat(8, 6, [0x20, 0x30, 0x40, 0xFF]);
        let assets = vec![
            (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
            (SCRIPT_PACK, play_scene_pack("bg04001ab", "最初の行です。")),
            (
                GRAPHICS_ARCHIVE,
                graphics_bsa(&[("bg/bg04001ab.bsg", background.as_slice())]),
            ),
        ];
        let mut host = TestHost::new(&assets);
        let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
        enter_play(&mut vm, &mut host);

        let before = host.commands.len();
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("the play scene displays its first frame");
        assert!(vm.machine().message_wait(), "the line waits for the player");
        assert_eq!(vm.machine().background(), Some("bg04001ab"));
        assert_eq!(vm.machine().background_layers(), 1);

        let sprites: Vec<(u32, i32, Rect, String)> = host.commands[before..]
            .iter()
            .filter_map(|command| match command {
                Command::PutVisual { id, node } => match &node.visual {
                    Visual::Sprite(sprite) => Some((
                        *id,
                        node.z,
                        sprite.bounds,
                        sprite.asset.relative().to_owned(),
                    )),
                    Visual::Text(_) => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(sprites.len(), 1, "one background sprite layer: {sprites:?}");
        assert_eq!(sprites[0].0, BACKGROUND_VISUAL_BASE);
        assert_eq!(sprites[0].1, BACKGROUND_Z);
        assert_eq!(sprites[0].2.width, CANVAS[0]);
        assert_eq!(sprites[0].2.height, CANVAS[1]);
        assert!(
            sprites[0].3.starts_with("__image_resource/"),
            "the sprite names the published image resource: {}",
            sprites[0].3
        );
        assert_eq!(
            host.published.last(),
            Some(&[8, 6]),
            "the decoded BSG size is published"
        );

        let order: Vec<i32> = host
            .scene
            .draw_order()
            .into_iter()
            .map(|(_, node)| node.z)
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(
            host.scene
                .visuals()
                .values()
                .any(|node| matches!(&node.visual, Visual::Sprite(_)) && node.z == BACKGROUND_Z),
            "the shared scene model carries the background sprite"
        );
        assert!(
            host.scene
                .visuals()
                .values()
                .any(|node| matches!(&node.visual, Visual::Text(_)) && node.z == 0x2000),
            "the message text stays above the background"
        );
        assert!(play_frame_has_background(&host.commands[before..]));
    }

    #[test]
    fn m2_bishop_play_scene_rejects_black_frame() {
        // A text-only frame is the black-screen defect: the play frame
        // predicate rejects it (no background sprite layer).
        let black = vec![Command::PutVisual {
            id: MESSAGE_VISUAL_ID,
            node: VisualNode {
                z: 0x2000,
                visual: Visual::Text(TextRun {
                    text: "最初の行です。".to_owned(),
                    font: TEXT_FACE.to_owned(),
                    size_px: 28,
                    bounds: Rect {
                        x: 64,
                        y: 560,
                        width: 896,
                        height: 140,
                    },
                    color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                }),
            },
        }];
        assert!(
            !play_frame_has_background(&black),
            "a text-only frame is a black frame and is rejected"
        );

        // Staging a background whose entry the copy lacks still draws a real
        // image (the copy's first bg/*.bsg entry) and records the miss by name.
        let fallback = bsg_flat(4, 3, [0x40, 0x50, 0x60, 0xFF]);
        let assets = vec![
            (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
            (SCRIPT_PACK, play_scene_pack("bg04001ac", "最初の行です。")),
            (
                GRAPHICS_ARCHIVE,
                graphics_bsa(&[("bg/bg01001ab.bsg", fallback.as_slice())]),
            ),
        ];
        let mut host = TestHost::new(&assets);
        let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
        enter_play(&mut vm, &mut host);
        let before = host.commands.len();
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("the play scene displays its first frame");
        assert!(
            play_frame_has_background(&host.commands[before..]),
            "the play frame draws the copy's own fallback image"
        );
        assert_eq!(vm.machine().background(), Some("bg01001ab"));
        assert!(
            vm.machine()
                .execution_notes()
                .iter()
                .any(|note| note.contains("bg04001ac") && note.contains("game scene")),
            "the missing background entry is a named note: {:?}",
            vm.machine().execution_notes()
        );

        // The bsxx.cfg `sfx bg` substitute resolves the `a`/`b` pair when the
        // exact entry is absent (`bg04001ac` → `bg04001bc`).
        let paired = bsg_flat(6, 4, [0x10, 0x80, 0xA0, 0xFF]);
        let assets = vec![
            (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
            (SCRIPT_PACK, play_scene_pack("bg04001ac", "最初の行です。")),
            (
                GRAPHICS_ARCHIVE,
                graphics_bsa(&[("bg/bg04001bc.bsg", paired.as_slice())]),
            ),
        ];
        let mut host = TestHost::new(&assets);
        let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
        enter_play(&mut vm, &mut host);
        let before = host.commands.len();
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("the play scene displays its first frame");
        assert!(play_frame_has_background(&host.commands[before..]));
        assert_eq!(vm.machine().background(), Some("bg04001ac"));
        assert_eq!(
            host.published.iter().rev().find(|size| **size == [6, 4]),
            Some(&[6, 4]),
            "the sfx bg substitute entry is published"
        );
        assert!(
            !vm.machine()
                .execution_notes()
                .iter()
                .any(|note| note.contains("is not in the")),
            "the substitute resolves without a miss: {:?}",
            vm.machine().execution_notes()
        );
    }

    // ---- 05.2: the 13 named gaps, closed or named absent -------------------

    #[test]
    fn m2_bishop_gaps_closed_or_named_absent() {
        let expected = [
            "control-left",
            "control-right",
            "control-cancel",
            "save",
            "backlog",
            "auto",
            "skip",
            "config",
            "return_title",
            "choice",
            "page",
            "transition",
            "modal-overlay",
        ];
        assert_eq!(PLAYABLE_GAPS.len(), expected.len());
        let mut ids: Vec<&str> = PLAYABLE_GAPS.iter().map(|gap| gap.id).collect();
        ids.sort_unstable();
        let mut expected_sorted = expected.to_vec();
        expected_sorted.sort_unstable();
        assert_eq!(ids, expected_sorted);
        assert!(unresolved_gaps(PLAYABLE_GAPS).is_empty(), "no gap is left open");
        for gap in PLAYABLE_GAPS {
            assert!(
                matches!(gap.state, GapState::Closed | GapState::Absent),
                "{} is terminally classified",
                gap.id
            );
            assert!(!gap.evidence.is_empty(), "{} carries evidence", gap.id);
        }
        let absent: Vec<&str> = PLAYABLE_GAPS
            .iter()
            .filter(|gap| gap.state == GapState::Absent)
            .map(|gap| gap.id)
            .collect();
        assert_eq!(absent, vec!["transition", "modal-overlay"]);

        // Title cursor/cancel keys: LEFT/RIGHT move like UP/DOWN; CTRL cancels.
        let mut host = TestHost::new(&[(GRAPHICS_ARCHIVE, graphics_bsa(&[]))]);
        let mut menu = TitleMenu::new();
        menu.tick(CLIENT, InputFrame::default(), &mut host)
            .expect("the menu prepares");
        assert_eq!(menu.cursor(), 0);
        menu.tick(CLIENT, press(buttons::LEFT), &mut host)
            .expect("LEFT moves the cursor");
        assert_eq!(menu.cursor(), MENU.len() - 1, "LEFT wraps to the previous item");
        menu.tick(CLIENT, press(buttons::RIGHT), &mut host)
            .expect("RIGHT moves the cursor");
        assert_eq!(menu.cursor(), 0, "RIGHT wraps to the next item");
        menu.tick(CLIENT, press(buttons::DOWN), &mut host)
            .expect("DOWN moves the cursor");
        menu.tick(CLIENT, press(buttons::RIGHT), &mut host)
            .expect("RIGHT moves the cursor");
        assert_eq!(menu.cursor(), 2);
        menu.tick(CLIENT, press(buttons::CTRL), &mut host)
            .expect("CTRL cancels");
        assert_eq!(menu.cursor(), 0, "CTRL cancels like ESCAPE");

        // 设置 opens a modal overlay: while open the menu frame is eaten and
        // ESC closes it.
        for _ in 0..2 {
            menu.tick(CLIENT, press(buttons::DOWN), &mut host)
                .expect("DOWN moves to 设置");
        }
        assert_eq!(menu.cursor(), 2);
        menu.tick(CLIENT, press(buttons::ENTER), &mut host)
            .expect("设置 opens its overlay");
        assert_eq!(menu.overlay_name(), "config");
        menu.tick(CLIENT, press(buttons::DOWN), &mut host)
            .expect("the overlay eats DOWN");
        assert_eq!(menu.overlay_name(), "config", "the overlay keeps the frame");
        assert_eq!(menu.cursor(), 2, "the menu cursor does not move under the overlay");
        menu.tick(CLIENT, press(buttons::ESCAPE), &mut host)
            .expect("ESC closes 设置");
        assert_eq!(menu.overlay_name(), "none");

        // Backlog, paging, auto and skip through the machine UI surface.
        let lines = BACKLOG_PAGE_LINES + 2;
        let mut host = TestHost::new(&[
            (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
            (SCRIPT_PACK, text_ui_pack(lines)),
        ]);
        let mut machine = Machine::new(CLIENT, config()).expect("the config validates");
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the boot script runs");
        machine
            .begin_game_execution()
            .expect("the Game-scene policy starts");
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the first line displays");
        assert!(machine.message_wait());

        machine
            .step(&mut host, press(buttons::KEY_A), 100)
            .expect("KEY_A toggles auto");
        assert!(machine.auto_advance());
        assert!(host.commands.iter().rev().any(|command| matches!(
            command,
            Command::PutVisual { id, .. } if *id == AUTO_STATUS_VISUAL_ID
        )));
        host.now += AUTO_ADVANCE_MS + 1;
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("auto advances the waiting line");
        assert_eq!(machine.history().len(), 2);

        machine
            .step(&mut host, press(buttons::ENTER), 100_000)
            .expect("confirm advances one line");
        assert!(!machine.auto_advance(), "a manual confirm leaves auto");
        assert_eq!(machine.history().len(), 3);
        assert!(machine.message_wait());

        machine
            .step(&mut host, press(buttons::TAB), 100)
            .expect("TAB opens the backlog");
        assert!(machine.backlog_open());
        machine
            .step(&mut host, press(buttons::WHEEL_DOWN), 100)
            .expect("the wheel pages the backlog");
        assert!(machine.backlog_open(), "paging keeps the page open");
        machine
            .step(&mut host, press(buttons::ESCAPE), 100)
            .expect("ESC closes the backlog");
        assert!(!machine.backlog_open());

        machine
            .step(&mut host, press(buttons::CTRL), 100_000)
            .expect("CTRL toggles skip");
        assert!(machine.skip_mode());
        assert_eq!(machine.history().len(), 4, "skip advances on the same tick");

        while machine.history().len() < lines {
            machine
                .step(&mut host, press(buttons::ENTER), 100_000)
                .expect("confirm advances");
        }
        machine
            .step(&mut host, press(buttons::TAB), 100)
            .expect("TAB opens the full backlog");
        let page: String = host
            .commands
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::PutVisual { id, node } if *id == BACKLOG_VISUAL_ID => match &node.visual {
                    Visual::Text(run) => Some(run.text.clone()),
                    Visual::Sprite(_) => None,
                },
                _ => None,
            })
            .expect("the backlog page is drawn");
        assert!(
            page.contains(&format!("第 3-{lines} 行")),
            "the newest page shows BACKLOG_PAGE_LINES lines: {page}"
        );
        machine
            .step(&mut host, press(buttons::PAGE_UP), 100)
            .expect("PAGE_UP scrolls one page back");
        let page: String = host
            .commands
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::PutVisual { id, node } if *id == BACKLOG_VISUAL_ID => match &node.visual {
                    Visual::Text(run) => Some(run.text.clone()),
                    Visual::Sprite(_) => None,
                },
                _ => None,
            })
            .expect("the paged backlog is drawn");
        assert!(page.contains("第 1-2 行"), "the previous page shows: {page}");
        machine
            .step(&mut host, press(buttons::ESCAPE), 100)
            .expect("ESC closes the backlog");
        assert!(!machine.backlog_open());

        // In-game save/load keys and the Game→Title return through BishopVm.
        let background = bsg_flat(8, 6, [0x20, 0x30, 0x40, 0xFF]);
        let assets = vec![
            (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
            (SCRIPT_PACK, play_scene_pack("bg04001ab", "最初の行です。")),
            (
                GRAPHICS_ARCHIVE,
                graphics_bsa(&[("bg/bg04001ab.bsg", background.as_slice())]),
            ),
        ];
        let mut host = TestHost::new(&assets);
        let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
        enter_play(&mut vm, &mut host);
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("the play scene displays its first frame");
        assert!(vm.machine().message_wait());
        let pc = vm.machine().pc();
        vm.step(&mut host, press(IN_GAME_SAVE_KEY), 100)
            .expect("F5 saves slot 0");
        assert_eq!(vm.machine().pc(), pc, "the save frame does not advance the script");
        assert!(
            host.saves.lock().unwrap().contains_key("bishop/rewrite/no000"),
            "F5 wrote the rewritten slot"
        );
        vm.step(&mut host, press(IN_GAME_LOAD_KEY), 100)
            .expect("F9 loads slot 0");
        assert_eq!(vm.scenes().scene(), &Scene::Game);
        vm.step(&mut host, press(IN_GAME_MENU_KEY), 100)
            .expect("MOUSE_RIGHT returns to the title");
        assert_eq!(vm.scenes().scene(), &Scene::Title);

        let diagnostics: serde_json::Value =
            serde_json::from_slice(&vm.diagnostics()).expect("diagnostics are JSON");
        let gaps = &diagnostics["playable_gaps"];
        assert_eq!(gaps["total"].as_u64(), Some(expected.len() as u64));
        assert_eq!(gaps["closed"].as_u64(), Some(11));
        assert_eq!(gaps["absent"].as_u64(), Some(2));
        assert!(
            gaps["open"].as_array().is_some_and(|open| open.is_empty()),
            "diagnostics report no open gap: {gaps}"
        );
    }

    #[test]
    fn m2_bishop_rejects_open_menu_gap() {
        assert!(unresolved_gaps(PLAYABLE_GAPS).is_empty());
        // A table that leaves a menu-plane gap open is rejected by the same
        // gate: the save gap reverted to Open and an injected `menu` entry.
        let mut table = PLAYABLE_GAPS.to_vec();
        for gap in &mut table {
            if gap.id == "save" {
                gap.state = GapState::Open;
            }
        }
        assert_eq!(unresolved_gaps(&table), vec!["save"]);
        table.push(PlayableGap {
            id: "menu",
            state: GapState::Open,
            evidence: "",
        });
        let open = unresolved_gaps(&table);
        assert!(open.contains(&"menu"), "{open:?}");
        assert!(open.contains(&"save"), "{open:?}");
    }

    #[test]
    fn bishop_flat_root_bsx31_renders_4digit_bg_suppresses_narration_marker_and_saves_without_lua() {
        fn message_with_speaker(message: u32, speaker: u32) -> Vec<u8> {
            let mut bytes = vec![0x1D, 1];
            bytes.extend_from_slice(&message.to_le_bytes());
            bytes.extend_from_slice(&speaker.to_le_bytes());
            bytes
        }

        let mut code = Vec::new();
        code.extend(marker(0));
        code.extend(operand(0x03, 1));
        let title = code.len();
        code.extend(marker(1));
        code.extend(mov18(4, 1, 1, 0));
        code.push(0x37);
        let prologue = code.len();
        code.extend(marker(2));
        code.extend(mov18(4, 1, 1, 1));
        code.extend(mov18(4, 2, 0, 1));
        code.push(0x1E);
        code.extend(message_with_speaker(0, 0));
        code.extend(message_with_speaker(1, 1));
        let done = code.len();
        code.extend(marker(3));

        let mut pack = build_program(
            &code,
            &[
                ("boot", 0u32),
                ("title", title as u32),
                ("prologue", prologue as u32),
                ("done", done as u32),
            ],
            &["title", "bg0100b"],
            &["#day", "#time"],
            &["アリス", "\\B"],
            &["最初のセリフ。", "ナレーション行。"],
        );
        pack[10..13].copy_from_slice(b"3.1");
        put(2, &mut pack, 0x20);

        let background = bsg_flat(8, 6, [0x20, 0x30, 0x40, 0xFF]);
        let assets = vec![
            ("bsxx.dat", pack),
            (
                "Graphics.bsa",
                graphics_bsa(&[("bg/bg0100b.bsg", background.as_slice())]),
            ),
        ];
        let mut host = TestHost::new(&assets);
        let config = Config {
            archives: vec!["Graphics.bsa".to_owned(), "define.bsa".to_owned()],
            canvas: CANVAS,
        };
        let mut vm = BishopVm::new(CLIENT, config).expect("flat-root config validates");
        enter_play(&mut vm, &mut host);

        let diag: serde_json::Value =
            serde_json::from_slice(&vm.diagnostics()).expect("diagnostics JSON");
        assert_eq!(diag["profile"], "bishop-bsx-3.1");
        assert!(diag["boot_volume"].is_null(), "{diag}");
        assert_eq!(diag["script_pack"], "bsxx.dat");

        // Line 0: 4-digit bg0100b renders from flat-root Graphics.bsa and speaker "アリス" displays.
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("first line displays");
        assert!(host.published.contains(&[8, 6]), "4-digit bg0100b decoded");
        assert_eq!(
            vm.machine()
                .message()
                .and_then(|line| line.character_name.as_deref()),
            Some("アリス")
        );

        // Save and load succeed without boot.lua.
        vm.step(&mut host, press(IN_GAME_SAVE_KEY), 100)
            .expect("F5 saves without boot.lua");
        assert!(host.saves.lock().unwrap().contains_key("bishop/rewrite/no000"));
        vm.step(&mut host, press(IN_GAME_LOAD_KEY), 100)
            .expect("F9 loads without boot.lua");

        // Line 1: speaker "\B" is suppressed and removes the previous speaker visual.
        let before = host.commands.len();
        vm.step(&mut host, press(buttons::ENTER), 100_000)
            .expect("advance to narration line");
        assert_eq!(
            vm.machine()
                .message()
                .and_then(|line| line.character_name.as_deref()),
            None
        );
        let removed_speaker = host.commands[before..].iter().any(|cmd| {
            matches!(
                cmd,
                Command::RemoveVisual { id } if *id == crate::vm::SPEAKER_VISUAL_ID
            )
        });
        assert!(removed_speaker, "narration marker removes prior speaker layer");
        let drew_marker = host.commands[before..].iter().any(|cmd| {
            matches!(
                cmd,
                Command::PutVisual { node, .. }
                    if matches!(&node.visual, Visual::Text(run) if run.text.contains("\\B"))
            )
        });
        assert!(!drew_marker, "\\B narration marker must never be drawn");
    }
}
