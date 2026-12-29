// SPDX-License-Identifier: MIT
//! The engine entry: the `0x37` entry-body handoff and the scene manager
//! (design §02.10.8, 02.10g).
//!
//! ## What is declared, not observed
//!
//! `0x37`'s engine effect is not in the readable image (design §02.10.7): the
//! command table and the name registry behind it are unreadable, so nothing
//! here is an observed engine behaviour. Four of the 26 `0x37` sites end an
//! **engine-entry body** — `title`@0xf47, `opening`@0x118f,
//! `staffroll`@0x2555, `map_main`@0x514a — and those four hand off to this
//! adapter-owned scene manager under a declared mapping.
//! The other 22 sites stage expression strings
//! inside `eyecatch_*` blocks and keep their named refusal in the VM.
//!
//! The handoff key is the **staged name operand**, which is what the runtime
//! command reads: Fetch handler 0x44AA64 increments the pc by one and returns
//! opcode `0x37`; command 28 (0x40E489) takes the staged `arg1` (a descriptor
//! 2/3 name id), resolves the name string through 0x403EA0, and either
//! activates a loaded scene through 0x418C10 or hands the name and the
//! post-site pc to the `CBSXCoreBasic` named dispatcher at vtable+0xEC
//! (0x40F8F0; the readable table registers `title`, `staffroll` and
//! `custom map`, and the `title` entry runs 0x417680). The measured four sites
//! stage name ids 2/3/9/68 = `title`/`op`/`staffroll`/`custom map`.
//!
//! The scene key is therefore the staged name. The label word
//! (`CScript+0x1B0`) never reaches command 28: it is the last executed `0x38`
//! marker, the callee's while a callee runs and the caller's again after the
//! `0x0A` return that restores it from the call frame, and a `0x37` keys its
//! scene from the operand either way. The containing label (the label index
//! entry at the site) is used
//! only to refuse a mis-staged name inside one of the four measured entry
//! bodies; the other 22 `0x37` sites stage expression strings and keep their
//! named stop (strict) or recorded no-op (Game policy). A staged name outside
//! the four measured scene names fails by name inside an entry body.
//!
//! | Entry body | Site shape | Scene-manager action |
//! |---|---|---|
//! | `title` | last instruction of the body | the body is measured first ([`BsxProgram::label_body`](crate::script::BsxProgram::label_body)): a `0x33`/`0x1d` site inside it stops the handoff by name, otherwise the machine is suspended at the site → [`Scene::Title`] and the measured continuation (the `opening` body) is recorded |
//! | `opening` | `0x37` names the `op` movie, followed by `0x03 goto prologue(17)` | the movie is not played by the rewrite; the machine resumes at its measured continuation and the diagnostic names `data/movie/op.mpg` |
//! | `staffroll` | last instruction of the body | named `Open` (the staff-roll scene is not in the minimal rewrite); the machine stays suspended |
//! | `map_main` | followed by an 18-byte operator and a branch | named `Open`; the machine stays suspended |
//!
//! ## Scene state machine
//!
//! `Boot` → (a `title` handoff) `Title` → (confirming 開始) `Game` → (a VM
//! stop) `Blocked { message }`. `Blocked` keeps the session alive and records
//! the stop for the adapter to draw through the shared text surface; it never
//! kills the session and never returns nothing. 退出 moves `Title` to `Quit`
//! (the adapter reports `Halted`), and the Game/Blocked scene returns to
//! `Title` through [`SceneManager::return_to_title`], which re-enters the
//! script's own `title` body and applies its handoff. The scene manager is an
//! engine entry controller, not a script-side unit: it adds no `LoadExScript`
//! registry entry and changes neither `boot_chain` nor `units()`.

use crate::save::{SNAPSHOT_SCHEMA, SavedScene, SessionSnapshot};
use crate::script::LabelBody;
use crate::title_scene::TitleMenu;
use crate::vm::Machine;
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{HostServices, InputFrame};

/// The four engine-entry bodies `0x37` may hand off, by current label name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Title,
    Opening,
    Staffroll,
    MapMain,
}

impl EntryKind {
    /// The entry kind a current label name belongs to, if any. This gates
    /// which `0x37` sites are entry bodies; the scene key is the staged name.
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "title" => Some(Self::Title),
            "opening" => Some(Self::Opening),
            "staffroll" => Some(Self::Staffroll),
            "map_main" => Some(Self::MapMain),
            _ => None,
        }
    }

    /// The scene kind a staged `0x37` name operand belongs to.
    ///
    /// This is the measured four-name table: the entry-body sites stage name
    /// ids 2/3/9/68 of the retail descriptor 2/3 table, whose strings are
    /// exactly `title`, `op`, `staffroll` and `custom map` (the `title`,
    /// `staffroll` and `custom map` entries are also in the readable named
    /// dispatcher 0x40F8F0). `op` is the opening movie (`data/movie/op.mpg`);
    /// the rewrite does not play it. Any other staged name -- including the
    /// expression strings of the 22 non-entry sites -- is not a scene.
    pub fn from_scene_name(name: &str) -> Option<Self> {
        match name {
            "title" => Some(Self::Title),
            "op" => Some(Self::Opening),
            "staffroll" => Some(Self::Staffroll),
            "custom map" => Some(Self::MapMain),
            _ => None,
        }
    }

    /// The scene name this kind is keyed by, for diagnostics and tests.
    pub fn scene_name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Opening => "op",
            Self::Staffroll => "staffroll",
            Self::MapMain => "custom map",
        }
    }
}

/// One recorded entry-body handoff.
///
/// `pc` is the `0x37` site the machine suspended at; `name_id`/`name` are the
/// staged operand copied verbatim, and they are the scene key. `continuation`
/// is the post-site pc the engine hands to the scene (`site + 1`): the Fetch
/// handler 0x44AA64 increments `[script+8]` before returning `0x37`, and
/// command 28 passes that value (`[esp+0x20]`) to the named dispatcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryHandoff {
    pub label: String,
    pub kind: EntryKind,
    pub name_id: u32,
    pub name: String,
    pub pc: usize,
    pub continuation: u32,
}

/// How many machine steps the Game→Title route may take to reach the retail
/// `title` body's `0x37` handoff. The measured body is six instructions.
const TITLE_REENTRY_STEPS: usize = 64;

/// The scene manager's state (design §02.10.8.2).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Scene {
    #[default]
    Boot,
    Title,
    Game,
    /// A VM stop in the Game scene: the message is drawn through the shared
    /// text surface and kept for diagnostics; the session stays alive.
    Blocked { message: String },
    /// 退出 confirmed on the title menu: the adapter reports `Halted`.
    Quit,
}

/// The adapter-owned scene manager.
#[derive(Debug, Default)]
pub struct SceneManager {
    scene: Scene,
    /// The rewritten title menu (design §02.10.8.2): the `Title` scene's UI.
    menu: TitleMenu,
    /// The title body as the decode tables measure it, recorded at the title
    /// handoff. Its absence means no title handoff ran.
    title_body: Option<LabelBody>,
    handoffs: Vec<EntryHandoff>,
    diagnostics: Vec<String>,
}

impl SceneManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_archives(&mut self, graphics: String, config: String) {
        self.menu.set_archives(graphics, config);
    }

    /// Applies one entry-body handoff to the machine and the scene state.
    ///
    /// `title` measures the title body it hands off from before it moves the
    /// scene to [`Scene::Title`]: a body carrying a player surface of its own
    /// (the `0x33` select family or a `0x1d` line) stops the handoff by name,
    /// because the adapter's rewritten menu would draw over the script's
    /// surface and the copy's title face would be masked. The retail body
    /// carries neither, which is what makes the rewritten menu the delivery's
    /// documented fallback.
    ///
    /// `opening` names the `op` movie: the rewrite does not play it, so the
    /// machine resumes at the measured continuation after the site.
    /// `staffroll`/`map_main` record the named `Open` and leave the machine
    /// suspended: those scenes are not in the minimal rewrite, and resuming
    /// would run an unrelated label body.
    pub fn on_handoff(&mut self, machine: &mut Machine, handoff: EntryHandoff) -> Result<()> {
        match handoff.kind {
            EntryKind::Title => {
                let program = machine.program().context(
                    "Bishop title handoff without a decoded BSXScript program; the title body \
                     cannot be measured",
                )?;
                let body = program.label_body(&handoff.label)?;
                self.title_body = Some(body);
                ensure!(
                    body.options == 0 && body.messages == 0,
                    "Bishop title body label {} 0x{:x}..0x{:x} carries {} 0x33 select-option \
                     site(s) and {} 0x1d display-message site(s): the script provides a title \
                     surface of its own, and the adapter's rewritten menu would mask it, so the \
                     handoff stops by name instead of drawing the fallback over the script's",
                    body.label,
                    body.entry,
                    body.end,
                    body.options,
                    body.messages,
                );
                self.scene = Scene::Title;
                self.diagnostics.push(format!(
                    "entry handoff `title`@0x{pc:x} stages scene name {name_id} `{name}`: the \
                     title body is label {label} 0x{entry:x}..0x{end:x} with {instructions} \
                     instruction(s), {options} 0x33 option site(s) and {messages} 0x1d line(s), \
                     so no title menu is script-provided and the delivery runs the adapter's \
                     rewritten title menu as the documented fallback; the script stays suspended \
                     at the site and resumes at its measured continuation 0x{continuation:x} when \
                     開始 is confirmed",
                    pc = handoff.pc,
                    name_id = handoff.name_id,
                    name = handoff.name,
                    label = body.label,
                    entry = body.entry,
                    end = body.end,
                    instructions = body.instructions,
                    options = body.options,
                    messages = body.messages,
                    continuation = handoff.continuation,
                ));
            }
            EntryKind::Opening => {
                self.diagnostics.push(format!(
                    "entry handoff `opening`@0x{:x} stages scene name {name_id} `{name}`: the \
                     opening movie `data/movie/op.mpg` is not played by the rewrite; the machine \
                     resumes at its measured continuation 0x{:x} after the site",
                    handoff.pc,
                    handoff.continuation,
                    name_id = handoff.name_id,
                    name = handoff.name,
                ));
                machine.advance_past_handoff()?;
            }
            EntryKind::Staffroll | EntryKind::MapMain => {
                let label = handoff.label.clone();
                self.diagnostics.push(format!(
                    "entry handoff `{label}`@0x{:x} stages scene name {} `{}`: the {label} scene \
                     stays Open in the minimal rewrite; the machine stays suspended at the site",
                    handoff.pc, handoff.name_id, handoff.name
                ));
            }
        }
        self.handoffs.push(handoff);
        Ok(())
    }

    /// Confirms the title command on the title menu: resumes the script at the title
    /// handoff's measured continuation (the `opening` body) and turns on the
    /// Game-scene execution policy (design §02.10.9).
    ///
    /// This is the measured path, not the earlier `enter("prologue")` seam:
    /// Fetch handler 0x44AA64 advances the pc past the one-byte `0x37`, and
    /// command 28 hands that post-site pc (`0xf48` = the `opening` marker in
    /// the retail program) to the title scene. The `opening` body then stages
    /// `black`, reaches its own `0x37 op` movie switch (a named skip in the
    /// rewrite) and `0x03 goto prologue(17)`, so the title command continues into the game
    /// flow through the measured commands.
    pub fn start_game(&mut self, machine: &mut Machine) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Title),
            "Bishop scene manager cannot start the game from {:?}; the start item belongs to the \
             Title scene",
            self.scene
        );
        ensure!(
            machine.suspended(),
            "Bishop scene manager cannot start the game: the machine is not suspended at the \
             title handoff, so no measured continuation is recorded"
        );
        machine.advance_past_handoff()?;
        machine.begin_game_execution()?;
        self.scene = Scene::Game;
        Ok(())
    }

    /// Confirms 开场 on the title menu: enters the script's own `opening`
    /// label and turns on the Game-scene execution policy.
    ///
    /// The `opening` body carries its own `0x37 op` movie switch, which stays
    /// the entry handoff's named skip (`data/movie/op.mpg` is not played); the
    /// measured continuation after that site is what runs. The label lookup
    /// fails by name when a copy does not name `opening`.
    pub fn start_opening(&mut self, machine: &mut Machine) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Title),
            "Bishop scene manager cannot start the opening from {:?}; the item belongs to the \
             Title scene",
            self.scene
        );
        let label = machine
            .enter("opening")
            .context("Bishop opening item enters the script's `opening` label")?;
        machine.begin_game_execution()?;
        self.scene = Scene::Game;
        self.diagnostics.push(format!(
            "开场: entered the script's `opening` label (id {label}); its `0x37 op` movie switch \
             stays the named skip (`data/movie/op.mpg` is not played) and the measured \
             continuation runs under the Game-scene execution policy"
        ));
        Ok(())
    }

    /// Confirms 退出 on the title menu: the adapter reports `Halted`.
    pub fn quit(&mut self) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Title),
            "Bishop scene manager cannot quit from {:?}; the item belongs to the Title scene",
            self.scene
        );
        self.scene = Scene::Quit;
        self.diagnostics
            .push("退出: the title menu halted the session".to_owned());
        Ok(())
    }

    /// Returns from the Game (or Blocked) scene to the Title menu.
    ///
    /// The route is the measured engine re-entry, not a state reset: the
    /// adapter clears the game's shared layers, enters the script's own
    /// `title` label and runs it to its `0x37 title` handoff, then applies
    /// [`SceneManager::on_handoff`] — so the title body's own resets
    /// (`#museum_cg_rate`/`#museum_st_rate` ← 0, `#day` ← −1) run again and
    /// the next 开始 has a recorded continuation to resume. The menu's own
    /// layers were removed when the scene left Title; the next Title tick
    /// re-prepares them.
    pub fn return_to_title(
        &mut self,
        machine: &mut Machine,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Game | Scene::Blocked { .. }),
            "Bishop scene manager returns to Title from the Game or Blocked scene, not {:?}",
            self.scene
        );
        machine.clear_game_visuals(host)?;
        machine
            .enter("title")
            .context("Bishop return-to-title enters the script's `title` label")?;
        let mut steps = 0usize;
        let handoff = loop {
            machine.step(host, InputFrame::default(), 100_000)?;
            if let Some(handoff) = machine.take_entry_handoff() {
                break handoff;
            }
            steps += 1;
            ensure!(
                steps <= TITLE_REENTRY_STEPS,
                "Bishop return-to-title ran {TITLE_REENTRY_STEPS} steps without reaching the \
                 `title` entry handoff"
            );
        };
        self.on_handoff(machine, handoff)?;
        ensure!(
            matches!(self.scene, Scene::Title),
            "Bishop return-to-title ended in {:?}, not Title",
            self.scene
        );
        self.diagnostics.push(
            "returned to Title: the game layers were cleared and the script re-entered its own \
             `title` body to the measured handoff"
                .to_owned(),
        );
        Ok(())
    }

    /// Converts a VM stop in the Game scene into a visible `Blocked` state.
    pub fn note_game_stop(&mut self, message: String) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Game),
            "Bishop scene manager notes a game stop only in the Game scene, not {:?}",
            self.scene
        );
        self.diagnostics.push(message.clone());
        self.scene = Scene::Blocked { message };
        Ok(())
    }

    /// Starts the declared game text from the `Blocked` Game state.
    ///
    /// **Declared rewrite, not an observed engine behaviour**:
    /// the retail flow out of `prologue` reaches
    /// `main`, whose first instruction is the 12-byte unary `0x1B` (effect not in
    /// the shipped data) and whose `morning`/`map`/`night` selection is the
    /// undecoded 18-byte operator family, so the machine stops by name instead of
    /// showing text. Confirming at that stop opens the program's first
    /// display-message instruction through
    /// [`Machine::begin_declared_game_text`] — a measured anchor (sample: pc
    /// 0x37b35, `bishop:bsxx.dat#msg:0`) rather than a guessed flow. The scene
    /// returns to `Game`, where the machine executes `0x1D` lines and waits for
    /// input.
    pub fn begin_game_text(&mut self, machine: &mut Machine) -> Result<u32> {
        ensure!(
            matches!(self.scene, Scene::Blocked { .. } | Scene::Game),
            "Bishop scene manager starts the declared game text only in the Game or Blocked scene, \
             not {:?}",
            self.scene
        );
        let site = machine.begin_declared_game_text()?;
        self.diagnostics.push(format!(
            "declared game text starts at the program's first 0x1d site 0x{site:x}; the retail \
             flow selection out of `main` is undecoded"
        ));
        self.scene = Scene::Game;
        Ok(site)
    }

    /// Applies one rewritten save (design §02.10.10): the machine session is
    /// validated and restored by [`Machine::restore_session_state`], then the
    /// scene becomes `Game`.
    ///
    /// The save face is **not a restoration** of the retail save: schema v1 is
    /// produced only in the Game scene, and the snapshot's own scene tag must
    /// say so. A title/blocked save and a Game snapshot without the
    /// Game-scene execution policy fail by name before any live state changes.
    pub fn load_session(
        &mut self,
        machine: &mut Machine,
        snapshot: &SessionSnapshot,
    ) -> Result<()> {
        ensure!(
            snapshot.schema == SNAPSHOT_SCHEMA,
            "Bishop rewritten save schema {} != {SNAPSHOT_SCHEMA}",
            snapshot.schema
        );
        ensure!(
            snapshot.scene == SavedScene::Game,
            "Bishop rewritten save scene is {:?}; schema {SNAPSHOT_SCHEMA} carries Game saves \
             only",
            snapshot.scene
        );
        ensure!(
            snapshot.machine.game_execution,
            "Bishop rewritten save carries a Game scene without the Game-scene execution policy; \
             the snapshot is inconsistent"
        );
        // The title selection is validated here, before the machine restore:
        // `TitleMenu::set_cursor` would otherwise be the first fallible step
        // after the session was already replaced (fail-closed: a refused save
        // changes nothing).
        ensure!(
            snapshot.title_cursor < crate::title_scene::MENU.len(),
            "Bishop rewritten save title selection {} is outside the {}-item title menu",
            snapshot.title_cursor,
            crate::title_scene::MENU.len()
        );
        machine.restore_session_state(&snapshot.machine)?;
        self.menu.set_cursor(snapshot.title_cursor)?;
        self.scene = Scene::Game;
        self.diagnostics.push(format!(
            "loaded rewritten save: pc 0x{:x}, label {:?}, {} script variables",
            snapshot.machine.pc,
            snapshot.machine.label_name.as_deref(),
            snapshot.machine.variables.len()
        ));
        Ok(())
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The title body the handoff measured, once a title handoff ran.
    ///
    /// This is the evidence the title menu rests on: the retail `title` body
    /// (label 4, 0xefa–0xf48) carries one marker, three variable resets, the
    /// `title` name stage and the `0x37`, and no `0x33`/`0x1d` site, so the
    /// title menu cannot be script-provided and the rewritten menu is the
    /// delivery's fallback.
    pub fn title_body(&self) -> Option<LabelBody> {
        self.title_body
    }

    /// The rewritten title menu's state.
    pub fn menu(&self) -> &TitleMenu {
        &self.menu
    }

    pub fn menu_mut(&mut self) -> &mut TitleMenu {
        &mut self.menu
    }

    /// The recorded entry-body handoffs, in execution order.
    pub fn handoffs(&self) -> &[EntryHandoff] {
        &self.handoffs
    }

    /// The scene-level diagnostics, in order.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
}
