// SPDX-License-Identifier: MPL-2.0
//! The SRPG Studio port: registration, the copy's config and the VM itself.
//!
//! The engine has no bytecode. `game.exe` hands the 255 JavaScript units of one
//! plaintext `data.dts` store to its script host and drives them through the
//! `root.*` members of the `MyScriptLib`/`IRootItem` surface and the 27
//! `ScriptCall_*` hooks ([`crate::script_js`], [`crate::host_api`]).
//! [`register`] links engine id `srpgstudio` into the player's registry,
//! [`Config`] names the copy, and [`SrpgVm`] boots the record store and the
//! script layer.
//!
//! Boot runs in bounded phases so the owner never loses a frame to an unbounded
//! read: one phase opens `data.dts` and walks its store run, the next evaluates
//! every `.js` unit on the workspace's pinned Boa, the next decrypts the data
//! section that follows the store run, and the last addresses its first event
//! page. A phase that outlives the tick's allowance yields
//! [`VmYield::BudgetExhausted`].
//!
//! The native event/data driver turns the decrypted section into event pages and
//! runs them: a page is data class 501, a command record is data class 502 and
//! names its own class through the type tag its `load` reads, and
//! [`crate::event::Machine`] runs one enter or move call per frame. The page list
//! is accepted by its own structure ([`crate::event::locate_page_list`]) because
//! the fixed sequence of data-class lists before it is not decoded yet. The page starts as the opening event once
//! the battle-setup entry returns, and its frame runs in the event layer — the
//! native third draw (`0x404E4A`) — which draws the `MessageShow` line through
//! the frame's draw state. While a record runs, the session publishes it as the
//! top scene record and as the object `root.getEventCommandObject()` answers. A
//! page whose list ended, or that reached a command `game.exe` implements alone,
//! returns the stack to the base record.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame, buttons},
    state::{ClientId, Color},
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::Deserialize;

use crate::{
    archive::sdts::{Store, read_data_section, read_header, read_store_run},
    audio::{self, AudioState, MediaCall},
    crypto::{derive_data_schedule, record_material},
    draw,
    event::{
        CommandObject, DataSection, Effect, Machine, PageList, SoundEffect, VERSION_GATED_TAG,
        locate_page_list, message_text,
    },
    host_api::{self, RootMember, Status, Variant},
    project::{ProjectConfig, ProjectGraphics, ProjectUi},
    scene::{self, Scene},
    script_js::{
        BacklogEntry, ChainEventEntry, Js, JsString, JsValue, LoadReport, RootDispatch,
        SRPG_STUDIO_JS, ScriptContext,
    },
    sound,
};

/// Engine id of this port, as the launch plan and the registry spell it.
pub const ENGINE_ID: &str = "srpgstudio";

/// Gap: the range and seed of `root.getRandomNumber`'s stream.
pub const GAP_RANDOM: &str = "random number";

/// The port's frame cadence: one boundary per 60 Hz frame.
const FRAME_MS: u64 = 16;
/// How long one tick may spend on boot phases before it hands the frame back.
const SLICE: Duration = Duration::from_millis(4);
/// Start of the session's random stream. Fixed so a run is reproducible; the
/// retail seed is not observable ([`GAP_RANDOM`]).
const STREAM_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// What the launch plan says about one installed copy.
///
/// Detection writes all three fields; a hand-written project may omit
/// `language` because the text tables are not read yet.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Absolute path of the installed copy: the directory holding `data.dts`
    /// and `runtime.rts`. The port opens the containers through it read-only and
    /// never writes under it.
    pub game_dir: PathBuf,
    /// Language name from the copy's own list (`japanese`, `english`, …). The
    /// `localization.dat`/`language.dat` tables are not read yet, so the value is
    /// validated and then unused.
    #[serde(default)]
    pub language: Option<String>,
    /// Game area `[width, height]` the port asks the host to present. It is the
    /// value `root.getGameAreaWidth`/`getGameAreaHeight` answer with.
    pub screen: [u32; 2],
}

impl Config {
    /// Reject a config the port cannot run, before any file is opened.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.game_dir.is_absolute(),
            "srpgstudio: game_dir must be the host's absolute path to the installed copy, \
             got {:?}",
            self.game_dir
        );
        ensure!(
            self.screen.iter().all(|side| (1..=8192).contains(side)),
            "srpgstudio: game area {}x{} is outside the presenter's range",
            self.screen[0],
            self.screen[1]
        );
        if let Some(language) = &self.language {
            ensure!(
                !language.is_empty()
                    && language.len() <= 32
                    && language
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "srpgstudio: language {language:?} is not a name of the engine's own \
                 language list"
            );
        }
        Ok(())
    }
}

/// Builds this port's VMs. Dormant: `create` reads no file and opens no window.
pub struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "srpgstudio: the engine runs the game's own JavaScript; a data-VM program \
             must be empty"
        );
        let config: Config =
            serde_json::from_value(spec.config.clone()).context("srpgstudio: config")?;
        config.validate()?;
        Ok(Box::new(SrpgVm::new(client, config)))
    }
}

/// Link the port into a player's adapter registry.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}

/// One boot phase, or the report of a finished boot.
enum Boot {
    /// Nothing of the copy is open.
    Closed,
    /// `data.dts` is open and its store run is walked; the script store is known.
    Opened { file: File, store: Store },
    /// Every `.js` unit of the store ran on the script host.
    Loaded(LoadReport),
}

/// The background state the engine draws as visible (native `0x64`).
const BACKGROUND_VISIBLE: i32 = 0x64;

/// The project record's layout metrics and flags.
///
/// One field per member whose handler loads `[0x503270]+offset`, so the offsets
/// are the addressing evidence and the field names are the reading. The record
/// itself is not decoded yet, so every field starts at the value a zeroed
/// record would hold; that gap is `project fields`.
#[derive(Debug, Default)]
struct Project {
    /// `+0x6B0` / `+0x6B4`: the large-face portrait size.
    large_face: [i32; 2],
    /// `+0x6B8`: whether the project uses large faces.
    large_face_use: bool,
    /// `+0x6C4`: whether the message window black-out is enabled.
    message_blackout: bool,
    /// `+0x6C8`: whether the message window is fixed in place.
    message_window_fixed: bool,
    /// `+0x6F8` / `+0x6FC`: the character-chip size.
    char_chip: [i32; 2],
    /// `+0x700` / `+0x704`: the icon size.
    icon: [i32; 2],
    /// `+0x708` / `+0x70C`: the map-chip size.
    map_chip: [i32; 2],
    /// `+0x5F4`: the opening-skip flag, read only through the console gate.
    opening_event_skip: bool,
}

/// Session state `root.*` members read.
///
/// Each field names the native storage its handler body loads or stores, so a
/// row's [`host_api::Dependency`] can be traced back to a byte range. The
/// values the port cannot read yet (the project record and the game.ini flags)
/// start at the value a zeroed engine field would hold.
#[derive(Debug)]
struct Session {
    /// Pointer position of the host's last admitted input frame (`[0x510550]`).
    pointer: [i32; 2],
    /// Held buttons of the host's last admitted input frame.
    buttons: u64,
    /// Press edges admitted since the last drawn frame. The Android player
    /// sends `onKeyDown`/`onKeyUp` back to back, so a zero-duration tap can
    /// land between two frames with no held bit; the edge joins the next
    /// frame's held and action words and is cleared there, so the tap is
    /// sampled exactly once — the one-frame rule the pasture delivery keys
    /// carry.
    pressed: u64,
    /// Held word of the input step that last ran a frame. The device's action
    /// table is rebuilt by the poll (`0x458060`) from the up->down transition
    /// the poll itself observes; between the port's frames no tick runs, so the
    /// transition is taken against this word at the next frame.
    prev_frame_buttons: u64,
    /// Wheel edges seen since the previous frame. The poll (`0x458bac`) reads
    /// the wheel as a delta, so an edge that arrives between frames has to
    /// survive to the next one.
    wheel_edges: u64,
    /// The action word of the running frame: the transitions against
    /// [`Self::prev_frame_buttons`], the frame's pressed word and the queued
    /// wheel edges. `isInputAction`/`isMouseAction` answer from it.
    frame_action: u64,
    /// Whether the last admitted frame moved the pointer (`0x458c54` sets the
    /// mouse action table's index 0 for a movement event).
    pointer_moved: bool,
    /// `[0x510550]+0x14` vtable `+0x2c` index 0: the movement state latches on
    /// the first movement event and is only cleared when the device is
    /// re-activated (`0x458440` zeroes the state table).
    mouse_moved: bool,
    /// The same state table's wheel entries (indices 5 and 4): set when a
    /// wheel event arrives and cleared only by device re-activation.
    wheel_up: bool,
    wheel_down: bool,
    /// The stream behind `getRandomNumber` (`[0x503118]`).
    stream: u64,
    /// The game area the host presents (`[0x503108]` / `[0x503110]`).
    screen: [u32; 2],
    /// The project record (`[0x503270]`).
    project: Project,
    /// The game area's viewport origin (`[0x5102CC]` / `[0x5102C8]`).
    viewport: [i32; 2],
    /// `[0x510500]+0x14`: the screen-mode state; zero means the mode is
    /// resolved from the full-screen flag, non-zero means mode 0.
    screen_state: u32,
    /// `[0x510500]+0x18`: whether the app runs full screen.
    full_screen: bool,
    /// `[0x502FB4]+0x4F1D8`: the high-performance flag.
    high_perf: bool,
    /// `game.ini` `TestPlay`: the test-play flag.
    test_play: bool,
    /// `[0x510500]+8`: the script-error restart switch. `0x44BBD9` writes it
    /// from `game.ini`'s `[game] ScriptErrorTerminate` — `1` when the key is
    /// missing or `0`, `0` when it is non-zero — and
    /// `LoadSaveManager.setTemporaryInterruptionData` (`0x446A5D..0x446A66`)
    /// serializes only when the cell is `0`.
    script_error_restart: bool,
    /// `[0x510500]+4 -> +8`: the absolute-hit flag; `None` is the null pointer
    /// the handler answers FALSE from.
    absolute_hit: Option<bool>,
    /// `[0x5102EC`: the debug console gate `log` and `isOpeningEventSkip` test.
    console: bool,
    /// `[0x502FB4]+0x57208`, seven slots: the system settings table.
    settings: [bool; 7],
    /// `[0x502FB4]+0x5715C`: the self-switch slots, sparse because the native
    /// writer bounds no index.
    self_switches: BTreeMap<u32, bool>,
    /// `[0x502FB4]+0xEFC`: the event skip flag.
    skip_mode: bool,
    /// The five `CommandLayoutType` lists `getCommandLayoutList` answers from;
    /// absent until the data section is scanned.
    layouts: Option<crate::event::LocatedLayouts>,
    /// The decoded project-config block `root.getConfigInfo()`/
    /// `root.getUserExtension()` answer from (`06.11b`), or the reason the
    /// block could not be decoded; `None` until the data section is read.
    project_config: Option<std::result::Result<ProjectConfig, String>>,
    /// The decoded project UI/text-UI tables `root.queryUI`/`root.queryTextUI`
    /// resolve from, or the reason the tables could not be decoded; `None`
    /// until the data section is read.
    project_ui: Option<std::result::Result<ProjectUi, String>>,
    /// The project graphics lists (`project+0x520`/`+0x55C`, class `0x12E`)
    /// `root.queryUI` searches, or the reason they could not be decoded;
    /// `None` until the data section is read.
    project_graphics: Option<std::result::Result<ProjectGraphics, String>>,
    /// The project map list `BaseData.getMapList` answers from (project `+0xA0`,
    /// class `0x190`), or the reason its walk stopped; `None` until the data
    /// section is read.
    map_list: Option<std::result::Result<crate::map_list::MapList, String>>,
    /// The base-data class list `IScriptUnit.getClass` resolves through
    /// (project `+0x1FC`, data class 1), or the reason it was not found;
    /// `None` until the data section is read.
    class_list: Option<std::result::Result<crate::class_list::ClassList, String>>,
    /// The project block's map-common-event list (project `+0xB0`, class
    /// `0x1F4`) `session.getMapCommonEventList` answers from, or the reason it
    /// was not decoded; `None` until the data section is read.
    project_events: Option<std::result::Result<crate::map_list::ProjectEvents, String>>,
    /// `[0x502FB4]+0x264`: the map record `SceneController.newGame` found
    /// through `0x45A730` and `0x418E00` installed, `None` before that install.
    /// The install writes the same record pointer to `[0x502FB4]+0x250+0x14`
    /// (the map object's `+0x14`) and copies the record's `+0x228`/`+0x230`
    /// list pointers into the map object's `+0x3C`/`+0x40`, which is
    /// `[0x502FB4]+0x28C`/`+0x290`; a null record makes every list member
    /// answer null. The port keeps the record's identity and its list counts
    /// (`MapRecord::sub_lists`/`tail_events`), and `session.getCurrentMapInfo`
    /// answers a map-info object that names every member rather than a guessed
    /// field.
    installed_map: Option<crate::map_list::MapRecord>,
    /// `[0x502FB4]+0x4F20C`: the event exit code.
    exit_code: i32,
    /// `[0x502FB4]+0x56F8C -> +0xA4`: the event background state.
    background: i32,
    /// `[0x502FB4]+0x57120`: the chain-event slot count, one more than the
    /// count the getter answers.
    chain_slots: i32,
    /// `[0x502FB4]+0x56FB8`: the scene stack, base first.
    scenes: Vec<Scene>,
    /// The command object `root.getEventCommandObject()` answers, set while the
    /// event machine runs a command record.
    command: Option<CommandObject>,
    /// The three cells `VICTORYMAP` (`0x579`) writes at `+0x56FA4`/`+0x56FA8`/
    /// `+0x56FAC` (`0x40F231..0x40F245`), kept for the next-map install.
    victory_map: Option<(u32, u32, u32)>,
    /// The end-game request `root.endGame` (`0x426F90`) records: the native
    /// handler posts a window-close message through `[0x4C5390]`, so the port
    /// answers the shared port's terminal yield ([`VmYield::Halted`]) at the
    /// frame boundary instead of owning a window. Sticky once set.
    end_game: bool,
    /// The last read of the running title's scrollbar state
    /// ([`crate::script_js::title_menu`]); `None` outside the title or when the
    /// stock scene object is not addressable yet.
    title_menu: Option<crate::script_js::TitleMenu>,
    /// Queued `changeScene` target requested by script during `Move`/`Draw`,
    /// drained after `Move` so `ScriptCall_Enter` never re-enters `Js`.
    pending_scene_change: Option<i32>,
    /// Queued `resetGame` requested by script, resetting session & returning to
    /// `TITLE_SCENE`.
    pending_reset_game: bool,
    /// Queued `endEventCommand` exit code to conclude active event command.
    pending_end_event_command: Option<i32>,
    /// Dialogue backlog entries recorded for `getBacklogCommand`/`Count`.
    backlog: Vec<BacklogEntry>,
    /// Chain-event entries indexed by `getChainEvent`.
    chain_events: Vec<ChainEventEntry>,
}

impl Session {
    fn new(screen: [u32; 2]) -> Self {
        Self {
            pointer: [0, 0],
            buttons: 0,
            pressed: 0,
            prev_frame_buttons: 0,
            wheel_edges: 0,
            frame_action: 0,
            pointer_moved: false,
            mouse_moved: false,
            wheel_up: false,
            wheel_down: false,
            stream: STREAM_SEED,
            screen,
            project: Project::default(),
            viewport: [0, 0],
            screen_state: 0,
            full_screen: false,
            high_perf: false,
            test_play: false,
            script_error_restart: false,
            absolute_hit: None,
            console: false,
            settings: [false; 7],
            self_switches: BTreeMap::new(),
            skip_mode: false,
            layouts: None,
            project_config: None,
            project_ui: None,
            project_graphics: None,
            map_list: None,
            class_list: None,
            project_events: None,
            installed_map: None,
            exit_code: 0,
            background: 0,
            chain_slots: 0,
            scenes: Vec::new(),
            command: None,
            victory_map: None,
            end_game: false,
            title_menu: None,
            pending_scene_change: None,
            pending_reset_game: false,
            pending_end_event_command: None,
            backlog: Vec::new(),
            chain_events: Vec::new(),
        }
    }

    /// Whether `scene_type` is an established `SceneType` value
    /// (`0..=6`, `EVENT_SCENE = 0x0A`, or `0x14..=0xC350`).
    fn is_valid_scene(scene_type: i32) -> bool {
        (0..=6).contains(&scene_type)
            || scene_type == scene::EVENT_SCENE
            || (crate::save::RANGE_FIRST_SCENE..=crate::save::RANGE_LAST_SCENE).contains(&scene_type)
    }

    /// Reset mutable session state and return the scene stack to `TITLE_SCENE`.
    fn reset_game_state(&mut self) {
        self.viewport = [0, 0];
        self.self_switches.clear();
        self.skip_mode = false;
        self.installed_map = None;
        self.exit_code = 0;
        self.background = 0;
        self.chain_slots = 0;
        self.command = None;
        self.victory_map = None;
        self.title_menu = None;
        self.backlog.clear();
        self.chain_events.clear();
        self.pending_scene_change = None;
        self.pending_end_event_command = None;
        self.pending_reset_game = true;
        crate::script_js::reset_game_session_scalars();
        scene::change_scene(&mut self.scenes, scene::TITLE_SCENE);
    }

    /// Record a message line into the session backlog if not an immediate repeat
    /// of the currently held frame's tail entry.
    fn push_backlog(&mut self, speaker: String, text: String, color: u32) {
        if self
            .backlog
            .last()
            .is_some_and(|entry| entry.text == text && entry.speaker == speaker)
        {
            return;
        }
        self.backlog.push(BacklogEntry {
            speaker,
            text,
            color,
        });
    }

    /// One value of the session stream ([`GAP_RANDOM`]).
    ///
    /// The native handler at `0x426F40` advances `[0x503118]` with the C
    /// library's linear congruential step, `state = state * 0x343FD + 0x269EC3`,
    /// and answers `(state >> 16) & 0x7FFF`, so the answer is an integer in
    /// `[0, 32767]` and not a fraction.
    fn random(&mut self) -> i32 {
        self.stream = self
            .stream
            .wrapping_mul(0x343F_D)
            .wrapping_add(0x269E_C3);
        ((self.stream >> 16) & 0x7FFF) as i32
    }

    /// The scene record the handlers read: the top of the stack.
    fn top(&self) -> Option<&Scene> {
        self.scenes.last()
    }

    /// The scene type of the top record, zero when the stack is empty.
    fn current_scene(&self) -> i32 {
        self.top().map_or(0, |scene| scene.scene_type)
    }

    /// The scene type of the base (first) record, zero when the stack is
    /// empty. `0x56FB8` is the first record of the 36-byte record array.
    fn base_scene(&self) -> i32 {
        self.scenes.first().map_or(0, |scene| scene.scene_type)
    }

    /// Whether an event command is running on the top record.
    fn in_event_scene(&self) -> bool {
        self.top().is_some_and(|scene| scene.scene_type == scene::EVENT_SCENE)
    }

    /// The project-config block the two interface objects read.
    ///
    /// Each `root.getConfigInfo()`/`root.getUserExtension()` call re-reads this
    /// value and builds a fresh object (no singleton), so a session that has
    /// not read its data section — or whose block did not decode — fails by
    /// name instead of answering an empty or zeroed object.
    fn project_config(&self) -> Result<&ProjectConfig> {
        match &self.project_config {
            None => bail!(
                "srpgstudio: the project config is not decoded yet (the data section is not \
                 read)"
            ),
            Some(Ok(config)) => Ok(config),
            Some(Err(reason)) => {
                bail!("srpgstudio: the project config block is not decoded: {reason}")
            }
        }
    }

    /// The project UI/text-UI tables the two query members resolve through.
    ///
    /// Each call re-reads the decoded tables; a session that has not read its
    /// data section, or whose tables did not decode, fails by name instead of
    /// answering an empty object.
    fn project_ui(&self) -> Result<&ProjectUi> {
        match &self.project_ui {
            None => bail!(
                "srpgstudio: the project UI tables are not decoded yet (the data section is \
                 not read)"
            ),
            Some(Ok(ui)) => Ok(ui),
            Some(Err(reason)) => {
                bail!("srpgstudio: the project UI tables are not decoded: {reason}")
            }
        }
    }

    /// The project graphics lists `root.queryUI` searches.
    fn project_graphics(&self) -> Result<&ProjectGraphics> {
        match &self.project_graphics {
            None => bail!(
                "srpgstudio: the project graphics lists are not decoded yet (the data section \
                 is not read)"
            ),
            Some(Ok(graphics)) => Ok(graphics),
            Some(Err(reason)) => {
                bail!("srpgstudio: the project graphics lists are not decoded: {reason}")
            }
        }
    }
}

/// The SRPG Studio session a player's runtime steps.
pub struct SrpgVm {
    client: ClientId,
    config: Config,
    boot: Boot,
    session: Rc<RefCell<Session>>,
    js: Option<Js>,
    /// The decrypted data section after the store run, once its key copy checks
    /// out against `system.dat`'s body.
    data: Option<DataSection>,
    /// The page list the container addressed, and the machine that runs it.
    page_list: Option<PageList>,
    events: Option<Machine>,
    /// Offset of the addressed page list inside the section.
    page_offset: Option<usize>,
    /// The frame boundary handed to the host.
    frame_due: Option<u64>,
    /// The host clock read at the previous frame boundary; `[0x503178]` grows
    /// by the difference (`0x44E02C`).
    last_tick: Option<u64>,
    /// Set once `changeScene(0)` ran and `ScriptCall_Enter(0, -1)` returned.
    scene_entered: bool,
    /// The frame's draw list and the last committed visual set.
    draw: Rc<RefCell<draw::DrawState>>,
    /// The media manager's state and queued playback calls.
    audio: Rc<RefCell<AudioState>>,
}

impl SrpgVm {
    /// A dormant session: no file is open and the script host does not exist yet.
    pub fn new(client: ClientId, config: Config) -> Self {
        let screen = config.screen;
        let session = Session::new(screen);
        Self {
            client,
            config,
            boot: Boot::Closed,
            session: Rc::new(RefCell::new(session)),
            js: None,
            data: None,
            page_list: None,
            events: None,
            page_offset: None,
            frame_due: None,
            last_tick: None,
            scene_entered: false,
            draw: Rc::new(RefCell::new(draw::DrawState::new(screen))),
            audio: Rc::new(RefCell::new(AudioState::new(client))),
        }
    }

    /// Open `data.dts` read-only and walk its store run.
    fn open(&mut self) -> Result<()> {
        let path = self.config.game_dir.join("data.dts");
        let mut file = File::open(&path)
            .with_context(|| format!("srpgstudio: cannot open {} read-only", path.display()))?;
        let header = read_header(&mut file)
            .with_context(|| format!("srpgstudio: {} is not an SDTS v1 container", path.display()))?;
        let run_start = *header
            .groups
            .last()
            .context("srpgstudio: the SDTS header declares no group table")?;
        let stores = read_store_run(&mut file, run_start, header.payload_end).with_context(|| {
            format!(
                "srpgstudio: the store run {run_start:#x}..{:#x} of {} does not align",
                header.payload_end,
                path.display()
            )
        })?;
        let store = stores
            .into_iter()
            .find(|store| {
                store
                    .records
                    .iter()
                    .any(|record| record.name.to_ascii_lowercase().ends_with(".js"))
            })
            .context("srpgstudio: the store run carries no `.js` unit")?;
        // `game.ini`'s `[game] ScriptErrorTerminate`: the app cell
        // `[0x510500]+8` the ini reader writes at `0x44BBD9` (1 for a missing
        // or zero key, 0 for a non-zero one). The load/save manager's
        // temporary checkpoint is armed only when the cell is 0.
        self.session.borrow_mut().script_error_restart =
            read_script_error_restart(&self.config.game_dir);
        self.boot = Boot::Opened { file, store };
        Ok(())
    }

    /// Build the script host, publish the declared `root` surface and evaluate
    /// every unit of the store in definition order.
    fn load(&mut self, host: &mut dyn HostServices, mut file: File, store: Store) -> Result<()> {
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        // The session singleton's by-value cells start at the constructor's
        // values for a fresh host (`script_js::reset_session_scalars`).
        crate::script_js::reset_session_scalars();
        js.set_dispatch(Box::new(RootSurface {
            session: Rc::clone(&self.session),
            client: self.client,
        }));
        for member in host_api::ROOT_MEMBERS {
            js.register_root(member.name)?;
        }
        let report = {
            let _audio = audio::lend(Rc::clone(&self.audio));
            let mut scope = js.host(host);
            scope.load_store(&store, &mut file)?
        };
        self.audio
            .borrow_mut()
            .drain(host)
            .context("srpgstudio: load_store audio")?;
        log::info!(
            "srpgstudio: {} of {} script units of {} evaluated in definition order, {} \
             unit error(s); {} declared root members published",
            report.evaluated,
            report.units,
            self.config.game_dir.display(),
            report.failed.len(),
            host_api::ROOT_MEMBERS.len()
        );
        for (unit, error) in &report.failed {
            log::warn!("srpgstudio: unit {unit} did not evaluate: {error}");
            log::debug!("P2A-UNITFAIL {unit}: {error}");
        }
        // The script host is loaded; the meta-session singleton is built by
        // its own unit because a nested `Context::eval` inside a native
        // callback trips Boa 0.20's define opcode (see `script_js::meta_session`).
        if let Err(error) = js.eval_code(crate::script_js::META_SESSION_JS) {
            log::debug!("P2A-META-FAILED {error}");
        }
        self.js = Some(js);
        self.boot = Boot::Loaded(report);
        Ok(())
    }

    /// Decrypt the data section after the store run and check its self-proof.
    ///
    /// The section is the game's own data (`crypto::derive_data_schedule`); its
    /// first 16 bytes are `system.dat[8..24]`, so a wrong key or boundary fails
    /// by name here instead of decoding a keystream.
    fn read_data(&mut self) -> Result<()> {
        let path = self.config.game_dir.join("data.dts");
        let mut file = File::open(&path)
            .with_context(|| format!("srpgstudio: cannot open {} read-only", path.display()))?;
        let header = read_header(&mut file)
            .with_context(|| format!("srpgstudio: {} is not an SDTS v1 container", path.display()))?;
        let system_path = self.config.game_dir.join("system.dat");
        let system = std::fs::read(&system_path).with_context(|| {
            format!(
                "srpgstudio: cannot read {} (the data section's key travels in it)",
                system_path.display()
            )
        })?;
        let material = record_material(&system)
            .with_context(|| format!("srpgstudio: {} is not an SDAT file", system_path.display()))?;
        let plaintext = read_data_section(&mut file, &header, Some(&derive_data_schedule()))
            .with_context(|| {
                format!(
                    "srpgstudio: the data section of {} cannot be decrypted",
                    path.display()
                )
            })?;
        let section = DataSection::open(plaintext, &material)?;
        // `06.11b`: the block behind `root.getConfigInfo()`/
        // `root.getUserExtension()`. A copy whose block does not decode still
        // boots; the two members fail with the decoder's named reason.
        let project = match crate::project::decode_project_config(&section, header.tag) {
            Ok(config) => {
                log::info!(
                    "srpgstudio: project config at {:#x}: window {:?}, resolution {}, {} \
                     user-option slot(s)",
                    config.structure_offset,
                    config.window_title.trim_end_matches('\0'),
                    config.resolution_index,
                    crate::project::USER_OPTION_SLOTS
                );
                Ok(config)
            }
            Err(error) => {
                log::warn!("srpgstudio: the project config block is not decoded: {error:#}");
                Err(format!("{error:#}"))
            }
        };
        self.session.borrow_mut().project_config = Some(project);
        // The project UI/text-UI tables `root.queryUI`/`root.queryTextUI`
        // resolve through (class 0x2BF / 0x2C0). A copy whose tables do not
        // decode still boots; the two members fail with the decoder's reason.
        let project_ui = match crate::project::decode_project_ui(&section) {
            Ok(ui) => {
                log::info!(
                    "srpgstudio: project UI table at {:#x} ({} record(s), {} key(s)) and \
                     text-UI table at {:#x} ({} record(s))",
                    ui.ui_offset,
                    ui.ui.len(),
                    ui.ui.iter().filter(|record| !record.key.is_empty()).count(),
                    ui.text_ui_offset,
                    ui.text_ui.len()
                );
                Ok(ui)
            }
            Err(error) => {
                log::warn!("srpgstudio: the project UI tables are not decoded: {error:#}");
                Err(format!("{error:#}"))
            }
        };
        self.session.borrow_mut().project_ui = Some(project_ui);
        // `root.querySoundHandle`'s table (project `+0x448`, class `0x2BE`).
        // A copy without the table still boots; the member fails with the
        // decoder's named reason.
        match sound::decode(&section) {
            Ok(table) => {
                log::info!(
                    "srpgstudio: project sound table at {:#x}: {} record(s), {} music / {} SE",
                    table.offset,
                    table.records().len(),
                    table
                        .records()
                        .iter()
                        .filter(|record| record.kind == sound::SoundKind::Music)
                        .count(),
                    table
                        .records()
                        .iter()
                        .filter(|record| record.kind == sound::SoundKind::Sound)
                        .count()
                );
                self.audio.borrow_mut().install_table(Ok(table));
            }
            Err(error) => {
                log::warn!("srpgstudio: the project sound table is not decoded: {error:#}");
                self.audio
                    .borrow_mut()
                    .install_table(Err(format!("{error:#}")));
            }
        }
        // The project graphics lists `root.queryUI` addresses (class 0x12E).
        // The native constructor builds fifteen empty lists per selector and
        // the section carries the selector-0 records only; a copy without the
        // run therefore answers null from `0x48E740`, not an error.
        let project_graphics = match crate::project::decode_project_graphics(&section) {
            Ok(graphics) => {
                match graphics.structure_offset {
                    Some(offset) => log::info!(
                        "srpgstudio: project graphics lists at {offset:#x} ({} record(s)); \
                         the selector-1 array is constructor-empty",
                        graphics.records()
                    ),
                    None => log::info!(
                        "srpgstudio: the data section stores no project graphics-list run; \
                         both selector arrays are empty as the native constructor (0x45E140) \
                         builds them"
                    ),
                }
                Ok(graphics)
            }
            Err(error) => {
                log::warn!("srpgstudio: the project graphics lists are not decoded: {error:#}");
                Err(format!("{error:#}"))
            }
        };
        self.session.borrow_mut().project_graphics = Some(project_graphics);
        // The project map list (`project+0xA0`, class 0x190) the start-map
        // install reads through `0x45A730`. The list starts at the section's own
        // hand-off cursor; the record walk stops at the class-0 placement
        // records, so the count is measured and the table is not yet.
        let map_list = match crate::map_list::decode(&section, header.tag) {
            Ok(list) => {
                match (&list.records.first(), &list.stop) {
                    (Some(first), _) => log::info!(
                        "srpgstudio: project map list at {:#x}: {} record(s), {} walked; first \
                         index {} {}x{} {:?}",
                        list.at,
                        list.count,
                        list.records.len(),
                        first.index,
                        first.width,
                        first.height,
                        first.name
                    ),
                    (None, Some(stop)) => log::warn!(
                        "srpgstudio: project map list at {:#x} declares {} record(s), none \
                         walked: {stop}",
                        list.at,
                        list.count
                    ),
                    (None, None) => log::warn!(
                        "srpgstudio: project map list at {:#x} declares 0 record(s)",
                        list.at
                    ),
                }
                Ok(list)
            }
            Err(error) => {
                log::warn!("srpgstudio: the project map list is not decoded: {error:#}");
                Err(format!("{error:#}"))
            }
        };
        // The base-data class list (`project+0x1FC`, data class 1) the unit
        // members resolve through `0x42C4C0`. It follows the base-data unit
        // list; the classes between the map list and that pair are not
        // decoded, so the pair is found by structure (see
        // [`crate::class_list`]). The scan starts where the map list ended:
        // every earlier byte belongs to a map record.
        let class_scan_from = match &map_list {
            Ok(list) => list.end(),
            Err(_) => section.cursor(),
        };
        self.session.borrow_mut().map_list = Some(map_list);
        // The project block's map-common-event list (`project+0xB0`, class
        // `0x1F4`) `session.getMapCommonEventList` answers: the project
        // sub-loader reads it after the map list, the two class-0x384 name
        // lists and the class-0x385 list (`0x494CE0`, `0x494D04..0x494D67`).
        // A copy whose walk stops still boots; the member fails with the
        // decoder's named reason.
        let project_events = match crate::map_list::decode_project_events(&section, header.tag) {
            Ok(events) => {
                match events.records.first() {
                    Some(first) => log::info!(
                        "srpgstudio: project map-common-event list at {:#x}: {} record(s); \
                         prefix lists {}/{}/{:?}, first element index {} type {} first {}",
                        events.at,
                        events.count,
                        events.prefix_384[0],
                        events.prefix_384[1],
                        events.prefix_385,
                        first.index,
                        first.info.map_or(u32::MAX, |block| block[0]),
                        first.info.map_or(false, |block| block[1] != 0)
                    ),
                    None => log::warn!(
                        "srpgstudio: project map-common-event list at {:#x} declares {} \
                         record(s)",
                        events.at,
                        events.count
                    ),
                }
                Ok(events)
            }
            Err(error) => {
                log::warn!(
                    "srpgstudio: the project map-common-event list is not decoded: {error:#}"
                );
                Err(format!("{error:#}"))
            }
        };
        self.session.borrow_mut().project_events = Some(project_events);
        let class_list = match crate::class_list::decode(&section, header.tag, class_scan_from) {
            Ok(list) => {
                match list.records.first() {
                    Some(first) => log::info!(
                        "srpgstudio: base-data class list at {:#x}: {} record(s) after the \
                         {}-record unit list at {:#x}, ends {:#x}; first index {} {:?}",
                        list.at,
                        list.count,
                        list.unit_count,
                        list.unit_list_at,
                        list.end,
                        first.index,
                        first.name.trim_end_matches('\0')
                    ),
                    None => log::warn!(
                        "srpgstudio: base-data class list at {:#x} declares {} record(s)",
                        list.at,
                        list.count
                    ),
                }
                Ok(list)
            }
            Err(error) => {
                log::warn!("srpgstudio: the base-data class list is not decoded: {error:#}");
                Err(format!("{error:#}"))
            }
        };
        self.session.borrow_mut().class_list = Some(class_list);
        // The base-data terrain structures `getTerrainFromPos` reads, scanned in
        // the loader's own stream order (`0x492220`/`0x45CCC0`): the sixteen
        // class-0x12C chip lists `0x495250` reads at `project+0x490` lie
        // **between the map list and the class-0 unit list**, and the two
        // class-0x64 tables `0x494160` reads at `+0x210`/`+0x214` lie **after
        // the class-1 list**. A section that carries neither installs the empty
        // state (this copy's chip lists are absent by header `+0x10` bit 0, so
        // the lookup answers the native chip-miss fallback `0x48EE3C`).
        let chip_to = match &self.session.borrow().class_list {
            Some(Ok(list)) => list.unit_list_at,
            _ => section.bytes().len(),
        };
        let tables_from = match &self.session.borrow().class_list {
            Some(Ok(list)) => list.end,
            _ => class_scan_from,
        };
        match crate::terrain::decode(
            &section,
            header.tag,
            (class_scan_from, chip_to),
            tables_from,
        ) {
            Ok(terrain) => {
                log::info!(
                    "srpgstudio: terrain structures: chip block {:?} ({} chip record(s)), \
                     by-name table {:?} ({}), by-id table {:?} ({}); an empty run is this \
                     copy's state",
                    terrain.chip_block,
                    terrain.chips.len(),
                    terrain.by_name_at,
                    terrain.by_name.len(),
                    terrain.by_id_at,
                    terrain.by_id.len()
                );
                crate::script_js::install_terrain(Some(terrain));
            }
            Err(error) => {
                log::warn!("srpgstudio: the terrain structures are not decoded: {error:#}");
                crate::script_js::install_terrain(None);
            }
        }
        // The map chip sheets `drawMapSet` slices: the runtime pool's set-A
        // slot 0 (`0x48E660` list 0 of `[0x503270]+0x490`), the only decoded
        // sheet source in this copy (`crate::map_chip`). The runtime chip size
        // is the engine's own 32x32 (the runtime tree's fixed size; the pool
        // page default `[0x4FD460]`/`[0x4FD464]` = 0x20), installed as the
        // session's `+0xF08`/`+0xF0C` value.
        self.draw
            .borrow_mut()
            .set_map_chip_size(crate::map_chip::DEFAULT_CHIP_SIZE);
        match std::fs::read(self.config.game_dir.join("runtime.rts")) {
            Ok(bytes) => {
                let bytes: Arc<[u8]> = Arc::from(bytes);
                match crate::map_chip::decode(&bytes) {
                    Ok(sheets) => {
                        log::info!(
                            "srpgstudio: map chip sheets: {} record(s) from the runtime pool's \
                             set-A slot 0",
                            sheets.len()
                        );
                        self.draw.borrow_mut().install_chip_sheets(Some(sheets));
                    }
                    Err(error) => {
                        log::warn!(
                            "srpgstudio: the map chip sheets are not decoded: {error:#}"
                        );
                        self.draw.borrow_mut().install_chip_sheets(None);
                    }
                }
                self.audio.borrow_mut().install_pool(Arc::clone(&bytes));
            }
            Err(error) => {
                log::warn!(
                    "srpgstudio: runtime.rts is not readable, so the map chip sheets and the \
                     sound pool are not decoded: {error}"
                );
                self.draw.borrow_mut().install_chip_sheets(None);
            }
        }
        // The unit char-chip sheets `drawUnitSet` draws (`0x404190` →
        // `0x405FA0`): the project's original char-chip block, bulk group 0 of
        // this container's group table (`crate::unit_chip`). The map cell size
        // above is the unit chip's placement grid; the chip itself is the
        // 3x5-grid cell the class record's `+0x10`/`+0x14` pair selects.
        match crate::unit_chip::decode(
            &mut file,
            &header,
            &crate::crypto::derive_record_schedule(&material),
        ) {
            Ok(sheets) => {
                log::info!(
                    "srpgstudio: unit char-chip sheets: {} record(s) from data.dts bulk group 0",
                    sheets.len()
                );
                self.draw.borrow_mut().install_unit_chip_sheets(Some(sheets));
            }
            Err(error) => {
                log::warn!(
                    "srpgstudio: the unit char-chip sheets are not decoded: {error:#}"
                );
                self.draw.borrow_mut().install_unit_chip_sheets(None);
            }
        }
        match sound::ProjectAudioLibrary::decode_from_file(
            path.clone(),
            &mut file,
            &header,
            crate::crypto::derive_record_schedule(&material),
        ) {
            Ok(library) => {
                log::info!(
                    "srpgstudio: project audio library indexed from data.dts: {} BGM (group 30), \
                     {} SE (group 31)",
                    library.records(sound::SoundKind::Music).len(),
                    library.records(sound::SoundKind::Sound).len()
                );
                self.audio
                    .borrow_mut()
                    .install_project_library(Ok(library));
            }
            Err(error) => {
                log::warn!("srpgstudio: project audio library not indexed: {error:#}");
                self.audio
                    .borrow_mut()
                    .install_project_library(Err(format!("{error:#}")));
            }
        }
        log::info!(
            "srpgstudio: {} data section bytes decrypted from {:#x}, leading word {}, per-class \
             loaders at {:#x}",
            section.bytes().len(),
            header.payload_end,
            section.lead(),
            section.cursor()
        );
        self.data = Some(section);
        Ok(())
    }

    /// Address one event page through the container the engine uses.
    ///
    /// The page list is the data class 501 list an event record holds. A list is
    /// accepted only when its pages, the tagged command lists inside them and the
    /// event-record tail all parse; the first one is the session's event work.
    fn locate_events(&mut self) -> Result<()> {
        let section = self
            .data
            .as_ref()
            .context("srpgstudio: the data section is not decrypted yet")?;
        let located = locate_page_list(section.bytes(), section.cursor(), VERSION_GATED_TAG)
            .with_context(|| {
                format!(
                    "srpgstudio: {} carries no event page list the command container can address",
                    self.config.game_dir.join("data.dts").display()
                )
            })?;
        let page = located
            .list
            .pages
            .first()
            .cloned()
            .context("srpgstudio: the addressed page list holds no page")?;
        log::info!(
            "srpgstudio: event page list at {:#x} ({} page(s)), page 0 at {:#x} carries {} \
             command(s), event name {:?}",
            located.offset,
            located.list.pages.len(),
            page.offset,
            page.commands.len(),
            located.list.event_name
        );
        match crate::event::locate_command_layouts(section.bytes(), section.cursor()) {
            Ok(layouts) => {
                log::info!(
                    "srpgstudio: command layout run at {:#x}, title list carries {} record(s)",
                    layouts.offset,
                    layouts.lists[0].records.len()
                );
                self.session.borrow_mut().layouts = Some(layouts);
            }
            Err(error) => log::warn!("srpgstudio: command layout scan: {error:#}"),
        }
        let machine = Machine::new_page(page)?;
        self.page_offset = Some(located.offset);
        self.page_list = Some(located.list);
        self.events = Some(machine);
        Ok(())
    }

    /// Run the next boot phase.
    fn boot_phase(&mut self, host: &mut dyn HostServices) -> Result<()> {
        match std::mem::replace(&mut self.boot, Boot::Closed) {
            Boot::Closed => self.open(),
            Boot::Opened { file, store } => self.load(host, file, store),
            Boot::Loaded(report) => {
                self.boot = Boot::Loaded(report);
                if self.data.is_none() {
                    return self.read_data();
                }
                if self.events.is_none() {
                    return self.locate_events();
                }
                Ok(())
            }
        }
    }

    fn ready(&self) -> bool {
        matches!(self.boot, Boot::Loaded(_)) && self.data.is_some() && self.events.is_some()
    }

    /// Boot within the tick's allowance: phases run while the budget and the
    /// slice have room, otherwise the host gets the frame back.
    fn boot(&mut self, host: &mut dyn HostServices, budget: u32) -> Result<Option<VmYield>> {
        let started = Instant::now();
        let mut admitted = 0u32;
        while !self.ready() {
            if admitted >= budget || (admitted > 0 && started.elapsed() >= SLICE) {
                return Ok(Some(VmYield::BudgetExhausted));
            }
            self.boot_phase(host)?;
            admitted += 1;
        }
        Ok(None)
    }

    /// The frame boundary after boot: `ScriptCall_Setup` once, one
    /// `changeScene` at start-up, then the native move/draw order at every
    /// boundary.
    ///
    /// The native start-up runs `ScriptCall_Setup` (`0x44B486`) before the
    /// window is shown; the stock `SetupControl.setup` (`executive\
    /// executive-scriptcall.js:9`) sizes the graphics formats and initialises
    /// the singleton controls (the map layer's `UnitRangePanel` asks the
    /// current session for a map simulator). The scene stack then resets to one
    /// title record and `ScriptCall_Enter(0, -1)` runs once (`0x403660`'s
    /// reset, then its `0x46EF50` dispatch). Each 16 ms boundary then calls
    /// `ScriptCall_Move(sceneType, commandType)` and the two scene layers
    /// `ScriptCall_Draw(sceneType, 0, -1)` and
    /// `ScriptCall_Draw(sceneType, 1, commandType)` (`0x404CD7`/`0x404E24`),
    /// followed by the event layer (`0x404E4A`, [`SrpgVm::event_layer`]); the
    /// draw list commits at most one visual diff per boundary. A frame
    /// whose operations equal the previous frame is static, so the host gets
    /// `WaitForInput`; a frame that changes anything keeps the 16 ms cadence.
    /// Install a record `LoadSaveManager.loadFile`/`loadInterruptionFile`
    /// queued: map, scene stack and the two script hooks the native reader runs
    /// (`0x4175B6` → `ScriptCall_Retry(custom)`, then `0x403660` →
    /// `changeScene` and `ScriptCall_Enter(scene, -1)`).
    fn apply_pending_restore(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(state) = crate::save::take_pending_restore() else {
            return Ok(());
        };
        let scene = i32::try_from(state.scene).with_context(|| {
            format!(
                "srpgstudio: the loaded save carries scene {} outside a signed scene type",
                state.scene
            )
        })?;
        crate::save::set_elapsed(state.elapsed_ms);
        let record = if scene == crate::save::REST_SCENE as i32 {
            None
        } else {
            match state.map.as_ref() {
                Some(map) => {
                    let record = {
                        let session = self.session.borrow();
                        match session.map_list.as_ref() {
                            Some(Ok(list)) => list.record_with_index(map.id).cloned(),
                            _ => None,
                        }
                    };
                    let record = record.with_context(|| {
                        format!(
                            "srpgstudio: the loaded save names map {} ({:?}), but the project map \
                             list carries no record with that +8 index; the restore cannot install \
                             it",
                            map.id, map.name
                        )
                    })?;
                    Some(record)
                }
                None => None,
            }
        };
        if scene != crate::save::REST_SCENE as i32 && record.is_none() {
            bail!(
                "srpgstudio: the loaded save enters scene {scene} without map facts; a map scene \
                 cannot restore its map"
            );
        }
        if let Some(record) = record {
            log::info!(
                "srpgstudio: load restores map {} (record {}, {}x{}, {:?}) at scene {scene}",
                state.map.as_ref().map_or(0, |map| map.id),
                record.index,
                record.width,
                record.height,
                record.name
            );
            self.session.borrow_mut().installed_map = Some(record);
        }
        // The restored record replaces the running event machine and the
        // opening-event registry; the native reader rebuilds its lists.
        self.events = None;
        self.page_list = None;
        self.page_offset = None;
        crate::script_js::reset_opening_event_state();
        let custom = {
            let js = self
                .js
                .as_mut()
                .context("srpgstudio: the loaded save has no script host to restore into")?;
            js.json_value(&state.custom)?
        };
        self.run_hook_values(host, "Retry", &[custom])?;
        {
            let mut session = self.session.borrow_mut();
            scene::change_scene(&mut session.scenes, scene);
        }
        self.run_hook(host, "Enter", &[scene, -1])?;
        Ok(())
    }

    fn present(&mut self, host: &mut dyn HostServices) -> Result<VmYield> {
        self.apply_pending_restore(host)?;
        if !self.scene_entered {
            self.scene_entered = true;
            self.run_hook(host, "Setup", &[])?;
            {
                let mut session = self.session.borrow_mut();
                scene::change_scene(&mut session.scenes, scene::TITLE_SCENE);
            }
            self.run_hook(host, "Enter", &[scene::TITLE_SCENE, -1])?;
        }
        let now = host.now_ms();
        // `0x44E02C` adds the frame's own delta to `[0x503178]`, the elapsed
        // play time the save writer reads (`0x4176A8`); the port adds the host
        // clock's delta at the same frame boundary.
        if let Some(previous) = self.last_tick {
            crate::save::add_elapsed(u32::try_from(now.saturating_sub(previous)).unwrap_or(u32::MAX));
        }
        self.last_tick = Some(now);
        match self.frame_due {
            None => {
                let due = now.saturating_add(FRAME_MS);
                self.frame_due = Some(due);
                Ok(VmYield::WaitUntil(due))
            }
            Some(due) if now < due => Ok(VmYield::WaitUntil(due)),
            Some(_) => {
                self.frame_due = None;
                if self.scene_frame(host)? {
                    let due = now.saturating_add(FRAME_MS);
                    self.frame_due = Some(due);
                    Ok(VmYield::WaitUntil(due))
                } else {
                    Ok(VmYield::WaitForInput)
                }
            }
        }
    }

    /// Run one frame: `Move`, the two scene draw layers, the event layer, then
    /// the commit.
    ///
    /// Returns whether the frame changed the committed visual set. The two
    /// layer numbers read the scene stack themselves (`0x404CD7`/`0x404E24`
    /// each read the record), so a scene change the move performed — the one
    /// `SceneController.newGame` performs — is what the draw layers of the same
    /// frame see. The event layer (`0x404E4A`) is the third draw of the native
    /// order: when the top record is the event scene, [`Self::event_layer`]
    /// runs the event machine's cycle call and draws the `MessageShow` line
    /// through this frame's draw state. The event scene's `ScriptCall_Move` is
    /// the machine's cycle call (the script `EventCommandManager` container is
    /// not built), so the hook is skipped for that record.
    fn scene_frame(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        let (scene_type, command_type) = {
            let session = self.session.borrow();
            scene::frame_target(&session.scenes)
                .context("srpgstudio: the frame runs with an empty scene stack")?
        };
        {
            let mut session = self.session.borrow_mut();
            session.buttons |= session.pressed;
            session.frame_action = (session.buttons & !session.prev_frame_buttons)
                | session.pressed
                | session.wheel_edges;
            session.prev_frame_buttons = session.buttons;
            session.pressed = 0;
            session.wheel_edges = 0;
        }
        self.draw.borrow_mut().begin_frame();
        if scene_type != scene::EVENT_SCENE {
            self.run_hook(host, "Move", &[scene_type, command_type])?;
        }
        // `SceneController.newGame`, `root.changeScene`, `root.resetGame`, and
        // `EventGenerator.execute` queue scene/command transitions inside
        // `ScriptCall_*` hooks; drain them here before the draw layers so
        // `ScriptCall_Enter` never re-enters `Js` and the draw layers see the
        // updated stack.
        self.drain_scene_requests(host)?;
        let (draw_scene, draw_command) = {
            let session = self.session.borrow();
            scene::frame_target(&session.scenes)
                .context("srpgstudio: the draw layers run with an empty scene stack")?
        };
        self.run_hook(host, "Draw", &[draw_scene, 0, -1])?;
        self.run_hook(host, "Draw", &[draw_scene, 1, draw_command])?;
        self.event_layer()?;
        let changed = self.draw.borrow_mut().commit(host, self.client)?;
        log::debug!(
            "srpgstudio: frame for scene {scene_type} (command {command_type}) committed {changed}"
        );
        Ok(changed)
    }

    /// The event layer (`0x404E4A`): the third draw of the native order.
    ///
    /// `0x404C60` reaches this layer inside its per-record loop only for a
    /// record whose type is `0x0A` and with `[session+0xEF8]` clear
    /// (`0x404E2F..0x404E3D`), and passes the command type `0`
    /// (`MessageShow`): `ScriptCall_Draw(0x0A, index + 1, 0)`
    /// (`0x404E3D..0x404E4A`). The script side of that call is
    /// `EventCommandManager.drawEventCommandManagerCycle(0)` →
    /// `MessageShowEventCommand.drawEventCommandCycle`, which draws its
    /// `_messageView` only once `enterEventCommandCycle` built it and not while
    /// `MessageViewControl.isHidden()`. The port's machine is that manager's
    /// container, and the class body's view (`FaceView`, `MessageLayout`) is
    /// `event command body`'s gap, so the layer runs the
    /// machine's cycle call (the command's per-frame move, which the native
    /// takes in `ScriptCall_Move`'s event branch) and draws the record's line
    /// through the frame's draw state ([`draw::DrawState::draw_message_text`]).
    /// The message's wait ends on the frame's select edge: the native
    /// `moveMessageView` reads `isSelectAction` in the analyzer's wait state,
    /// so that edge is the confirm this layer hands the machine.
    ///
    /// The running record is published where the native publishes it: the top
    /// scene record's command type and `root.getEventCommandObject()`'s
    /// wrapper. When the machine ends, the native end driver (`0x4124B0`)
    /// returns the stack to the base record; the port pops the event record.
    /// The same layer's second call for the message-stay command types
    /// (`0x404E83`) belongs to the views the port does not build and stays
    /// open.
    fn event_layer(&mut self) -> Result<()> {
        if self.events.is_none() {
            return Ok(());
        }
        let top = {
            let session = self.session.borrow();
            session.scenes.last().copied()
        };
        if !top.is_some_and(|scene| scene.scene_type == scene::EVENT_SCENE) {
            return Ok(());
        }
        let (frame, record, drawn, effects) = {
            // The frame's select edge is `InputControl.isSelectAction`: the
            // action word's BTN1 entry (`root.isInputAction(InputType.BTN1)`),
            // which the engine sets only on the up→down transition. It is what
            // ends a `MessageShow` that has been waiting
            // (`MessageView.moveMessageView` → `moveMessageAnalyzer`).
            let confirmed = {
                let session = self.session.borrow();
                session.frame_action & buttons::ENTER != 0
            };
            let machine = self.events.as_mut().expect("checked above");
            let frame = machine
                .step_with_confirm(confirmed)
                .context("srpgstudio: the event layer's cycle call")?;
            let record = machine.current().cloned();
            let drawn = machine
                .drawn()
                .and_then(|record| message_text(record).map(str::to_string));
            let effects = machine.take_effects();
            (frame, record, drawn, effects)
        };
        for effect in effects {
            self.apply_event_effect(effect)?;
        }
        log::debug!(
            "srpgstudio: event layer frame {frame:?} ({} frame(s), {} command(s))",
            self.events.as_ref().map_or(0, Machine::frames),
            self.events.as_ref().map_or(0, |machine| machine.commands().len()),
        );
        {
            let mut session = self.session.borrow_mut();
            match &record {
                Some(record) => {
                    session.command = Some(CommandObject::from_record(record));
                    if let Some(top) = session.scenes.last_mut() {
                        top.command_type = Some(record.type_id as i32);
                    }
                }
                None => {
                    session.command = None;
                    if session.scenes.len() > 1 {
                        session.scenes.pop();
                    } else if let Some(top) = session.scenes.last_mut() {
                        top.command_type = None;
                    }
                    log::info!("srpgstudio: the event layer's command list ended");
                }
            }
        }
        let Some(text) = drawn else {
            return Ok(());
        };
        if message_view_hidden(self.js.as_mut())? {
            log::debug!("srpgstudio: the event layer's message window is hidden");
            return Ok(());
        }
        let skin = {
            let mut session = self.session.borrow_mut();
            let ui = session.project_ui.as_ref().and_then(|res| res.as_ref().ok());
            let skin = draw::WindowSkinStyle::from_project_ui(ui, "text_window");
            let Color([r, g, b, _]) = skin.text_color;
            let color = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            session.push_backlog(String::new(), text.clone(), color);
            skin
        };
        self.draw
            .borrow_mut()
            .draw_message_window(&text, Some(&skin))
    }

    /// Apply one effect a command body produced.
    ///
    /// The event machine evaluates each command class's enter/move contract and
    /// hands the resulting effects here. The port carries the cells the native
    /// session and media manager own (background, self switches, victory-map
    /// cells, scene, BGM/SE); a message/title/choice effect is the draw layer's
    /// input and is logged where the layer does not own a view for it.
    fn apply_event_effect(&mut self, effect: Effect) -> Result<()> {
        match effect {
            Effect::EraseMessage => {
                log::debug!("srpgstudio: event effect: the message window erases");
            }
            Effect::ResetSelfSwitches => {
                self.session.borrow_mut().self_switches.clear();
                crate::script_js::reset_self_switches();
            }
            Effect::SelfSwitch { index, value } => {
                self.session.borrow_mut().self_switches.insert(index, value);
                crate::script_js::set_self_switch(index, value);
            }
            Effect::Background { change, .. } => {
                self.session.borrow_mut().background = change as i32;
            }
            Effect::Sound(sound) => self.queue_sound(sound)?,
            Effect::Scene { scene } => {
                let mut session = self.session.borrow_mut();
                scene::change_scene(&mut session.scenes, scene as i32);
            }
            Effect::VictoryMap {
                next_map_id,
                rest_save_type,
                map_victory_displayable,
            } => {
                self.session.borrow_mut().victory_map =
                    Some((next_map_id, rest_save_type, map_victory_displayable));
            }
            other => {
                log::debug!("srpgstudio: event effect {other:?}");
            }
        }
        Ok(())
    }

    /// Queue the media manager call of one native audio command.
    fn queue_sound(&mut self, sound: SoundEffect) -> Result<()> {
        let call = match sound {
            SoundEffect::MusicPlay {
                first,
                reference,
                play_type,
            } => MediaCall::MusicPlay {
                first,
                reference,
                play_type,
            },
            SoundEffect::MusicStop { stop_type, speed } => MediaCall::MusicStop { stop_type, speed },
            SoundEffect::SoundPlay {
                slot,
                first,
                reference,
            } => MediaCall::SoundPlay {
                first,
                reference,
                slot,
            },
            SoundEffect::SoundStop { slot, all } => MediaCall::SoundStop { slot, all },
            SoundEffect::VideoPlay { words } => {
                log::info!("srpgstudio: VideoPlay carries {words:?}; the port has no video screen");
                return Ok(());
            }
        };
        self.audio.borrow_mut().queue(call);
        Ok(())
    }

    /// `SceneController.newGame`'s start-map branch: `0x418A50`'s lookup in the
    /// project map list (`0x45A730`), the install (`0x418E00`), the stack reset
    /// with top 3 (`0x449B60`, count 1) and `0x46EF50(3, -1)`
    /// (`SceneType.BATTLESETUP`).
    ///
    /// The native order installs the map before it pushes the scene; a map id
    /// the walk does not carry has no record to install, so the call fails by
    /// name instead of presenting a scene this copy's engine never enters.
    /// [`Session::installed_map`] is the cells `+0x3C`/`+0x40` the ctor's
    /// `+0x228`/`+0x230` copies fill; the map object's own script interface is
    /// not decoded, so the scene's first member read names it
    /// (`src/script_js.rs` `map_info_get`).
    /// Drain scene/game transitions queued during `ScriptCall_Move` before
    /// `ScriptCall_Draw` runs: `SceneController.newGame`, `EventGenerator`,
    /// `root.endEventCommand`, `root.resetGame`, and `root.changeScene`.
    fn drain_scene_requests(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(bg) = crate::script_js::take_generator_background_request() {
            self.session.borrow_mut().background = bg;
        }
        if let Some(scene_type) = crate::script_js::take_generator_scene_request() {
            ensure!(
                Session::is_valid_scene(scene_type),
                "srpgstudio: EventGenerator.sceneChange received unknown scene type {scene_type}"
            );
            let mut session = self.session.borrow_mut();
            scene::change_scene(&mut session.scenes, scene_type);
            session.pending_scene_change = Some(scene_type);
        }
        let pending_exit = self.session.borrow_mut().pending_end_event_command.take();
        if let Some(exit_code) = pending_exit {
            let mut session = self.session.borrow_mut();
            session.exit_code = exit_code;
            session.command = None;
            if session.scenes.len() > 1 && session.in_event_scene() {
                session.scenes.pop();
            } else if let Some(top) = session.scenes.last_mut() {
                top.command_type = None;
            }
        }
        if self.session.borrow().pending_reset_game {
            {
                let mut session = self.session.borrow_mut();
                session.pending_reset_game = false;
                session.pending_scene_change = None;
            }
            if let Some(page) = self
                .page_list
                .as_ref()
                .and_then(|list| list.pages.first())
                .cloned()
            {
                self.page_offset = Some(page.offset);
                self.events = Some(Machine::new_page(page)?);
            }
            crate::script_js::reset_opening_event_state();
            crate::save::reset();
            self.run_hook(host, "Enter", &[scene::TITLE_SCENE, -1])?;
        }
        let pending_scene = self.session.borrow_mut().pending_scene_change.take();
        if let Some(scene_type) = pending_scene {
            if scene_type == scene::TITLE_SCENE {
                self.session.borrow_mut().command = None;
                if let Some(page) = self
                    .page_list
                    .as_ref()
                    .and_then(|list| list.pages.first())
                    .cloned()
                {
                    self.page_offset = Some(page.offset);
                    self.events = Some(Machine::new_page(page)?);
                }
            }
            self.run_hook(host, "Enter", &[scene_type, -1])?;
        }
        if !crate::script_js::take_new_game_request() {
            return Ok(());
        }
        let start_map = self.session.borrow().project_config()?.tail_words[2];
        let record = {
            let session = self.session.borrow();
            match session.map_list.as_ref() {
                Some(Ok(list)) => list.record_with_index(start_map).cloned(),
                _ => None,
            }
        };
        let record = match record {
            Some(record) => record,
            None => bail!(
                "srpgstudio: SceneController.newGame prepares start map {start_map}, but the \
                 project map list carries no record with that +8 index; the install cannot run"
            ),
        };
        log::info!(
            "srpgstudio: newGame installed start map {start_map} (record {}, {}x{}, {:?}); the \
             scene stack resets to SceneType.BATTLESETUP and 0x46EF50(3, -1) enters it",
            record.index,
            record.width,
            record.height,
            record.name
        );
        {
            let mut session = self.session.borrow_mut();
            session.installed_map = Some(record);
            scene::change_scene(&mut session.scenes, scene::BATTLE_SETUP_SCENE);
        }
        // `0x418A50` copies the six tail event lists into the map object
        // `0x418D80`, which seeds each element's executed mark with `FREE`
        // (`+0xC = 0`); the port's copy of that registry restarts with the
        // install.
        crate::script_js::reset_opening_event_state();
        self.run_hook(host, "Enter", &[scene::BATTLE_SETUP_SCENE, -1])?;
        self.start_opening_event()
    }

    /// Start the addressed event page as the opening event.
    ///
    /// The native start is the map event checker's move
    /// (`EventChecker.moveEventChecker` → `event.startEvent()` →
    /// `0x46EF50(0x0A, command)`), and the map event records it walks are not
    /// decoded (the map list keeps their elements; the event machine's command
    /// classes are `event command body`); the opening flow that
    /// would run them sits
    /// behind the battle-setup entry. The port therefore starts the page it
    /// addressed at boot once that entry returns, which is where the native
    /// flow starts it (the entry's moves, one frame later than the port — the
    /// port runs the start outside the `ScriptCall_*` hooks it cannot re-enter).
    ///
    /// The enter call is the machine's own answer
    /// ([`Machine::step`]); `ScriptCall_Enter`'s event branch is not run
    /// because the script `EventCommandManager` container would call
    /// `MessageShowEventCommand`'s body, which builds a `FaceView` and reads
    /// the undecoded message layout ([`Self::event_layer`]).
    fn start_opening_event(&mut self) -> Result<()> {
        let Some(machine) = self.events.as_mut() else {
            return Ok(());
        };
        if machine.finished() {
            return Ok(());
        }
        let frame = machine
            .step()
            .context("srpgstudio: the opening event's enter call")?;
        let effects = machine.take_effects();
        let Some(record) = machine.current().cloned() else {
            for effect in effects {
                self.apply_event_effect(effect)?;
            }
            return Ok(());
        };
        log::info!(
            "srpgstudio: the opening event starts on the addressed page ({} record {} at {:#x}); \
             the scene stack gains the event record ({:?})",
            record.class.class,
            record.index,
            record.offset,
            frame
        );
        let mut session = self.session.borrow_mut();
        session.scenes.push(Scene {
            scene_type: scene::EVENT_SCENE,
            command_type: Some(record.type_id as i32),
        });
        session.command = Some(CommandObject::from_record(&record));
        drop(session);
        for effect in effects {
            self.apply_event_effect(effect)?;
        }
        Ok(())
    }

    /// Call one `ScriptCall_*` hook under its declared argument shape.
    ///
    /// The hook contract comes from [`host_api::HOOKS`]: a hook that is `Open`
    /// or called with another argument count fails by name before the script
    /// runs. The draw state is lent for the call, so the object graph's native
    /// methods append to this frame's draw list.
    fn run_hook(&mut self, host: &mut dyn HostServices, name: &str, args: &[i32]) -> Result<()> {
        let values: Vec<JsValue> = args.iter().map(|value| JsValue::from(*value)).collect();
        self.run_hook_values(host, name, &values)
    }

    /// [`Self::run_hook`] for a hook whose argument is a script value (the
    /// loaded save's custom object).
    fn run_hook_values(
        &mut self,
        host: &mut dyn HostServices,
        name: &str,
        values: &[JsValue],
    ) -> Result<()> {
        let row = host_api::hook(name)
            .with_context(|| format!("srpgstudio: ScriptCall_{name} is not in HOOKS"))?;
        ensure!(
            row.status != Status::Open,
            "srpgstudio: ScriptCall_{name} is Open ({}); the port cannot call it",
            row.gap
        );
        ensure!(
            values.len() == row.args.len(),
            "srpgstudio: ScriptCall_{name} takes {:?}, got {}",
            row.args,
            values.len()
        );
        let Some(js) = self.js.as_mut() else {
            bail!("srpgstudio: ScriptCall_{name} cannot run before the script host is built");
        };
        let _draw = draw::lend(Rc::clone(&self.draw));
        let audio = audio::lend(Rc::clone(&self.audio));
        js.host(host)
            .call_hook(name, values)
            .with_context(|| format!("srpgstudio: ScriptCall_{name} failed"))?;
        drop(audio);
        self.audio
            .borrow_mut()
            .drain(host)
            .with_context(|| format!("srpgstudio: ScriptCall_{name} audio"))?;
        Ok(())
    }
}

/// A port error as the runtime's error: the message keeps the named cause.
fn port(error: anyhow::Error) -> Error {
    Error::Io(format!("{error:#}"))
}

/// `game.ini`'s `[game] ScriptErrorTerminate` as the app cell holds it.
///
/// The native reads the key with `GetPrivateProfileIntW` under the copy's own
/// `game.ini` (`0x44B9B7`..`0x44BBD9`) and stores `1` when the key is missing
/// or zero and `0` when it is non-zero, so a missing or unreadable file leaves
/// the restart path disabled exactly as the API's `-1` default does. Only this
/// key is read; the others under `[game]` stay with
/// `project fields`. Keys and values are ASCII, so a copy whose
/// comments are Shift_JIS still parses.
fn read_script_error_restart(game_dir: &Path) -> bool {
    let path = game_dir.join("game.ini");
    let Ok(bytes) = std::fs::read(&path) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut section = String::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        if section != "game" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("ScriptErrorTerminate") {
            continue;
        }
        let value = value.trim();
        let digits: String = value
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '+')
            .collect();
        let parsed = digits.parse::<i32>().unwrap_or(0);
        log::info!(
            "srpgstudio: {} [game] ScriptErrorTerminate = {parsed}; the temporary interruption \
             checkpoint is {}",
            path.display(),
            if parsed == 0 { "disabled" } else { "armed" }
        );
        return parsed != 0;
    }
    false
}

/// Whether the store's message window is hidden (`MessageViewControl`).
///
/// `MessageViewControl` is the store's own singleton
/// (`utility\utility-messageview.js`): `isHidden` answers its `_isHidden`
/// field, which `setHidden` writes (a menu pauses the window) and `reset`
/// clears. The port builds no `FaceView`, but the flag lives in the script
/// realm, so the event layer asks the realm instead of keeping a second copy.
/// A store without the unit (a synthetic fixture) has no flag and answers
/// false, the native initial value.
pub fn message_view_hidden(js: Option<&mut Js>) -> Result<bool> {
    let Some(js) = js else {
        return Ok(false);
    };
    let value = js
        .eval_code(
            "typeof MessageViewControl === 'undefined' ? false : MessageViewControl.isHidden()",
        )
        .context("srpgstudio: the event layer reads MessageViewControl.isHidden")?;
    Ok(value.as_boolean().unwrap_or(false))
}

impl VmAdapter for SrpgVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        1
    }

    /// True until the container is walked and every unit has run.
    fn preparation_pending(&self) -> bool {
        !self.ready()
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.session.borrow().end_game {
            return Ok(VmYield::Halted);
        }
        {
            let mut session = self.session.borrow_mut();
            let pointer = [input.pointer_x, input.pointer_y];
            session.pointer_moved = pointer != session.pointer;
            session.mouse_moved |= session.pointer_moved;
            session.pointer = pointer;
            session.buttons = input.buttons_down;
            session.pressed |= input.buttons_pressed;
            session.wheel_edges |=
                input.buttons_pressed & (buttons::WHEEL_DOWN | buttons::WHEEL_UP);
            session.wheel_down |= input.buttons_pressed & buttons::WHEEL_DOWN != 0;
            session.wheel_up |= input.buttons_pressed & buttons::WHEEL_UP != 0;
        }
        match self.boot(host, instruction_budget).map_err(port)? {
            Some(yielded) => Ok(yielded),
            None => {
                let yielded = self.present(host).map_err(port)?;
                self.observe_title_menu();
                // The native `root.endGame` posts the window-close message
                // during the frame; the frame still commits, then the game
                // loop ends. The shared port answers with its terminal yield.
                if self.session.borrow().end_game {
                    return Ok(VmYield::Halted);
                }
                Ok(yielded)
            }
        }
    }

    /// Publish the running title's scrollbar state ([`TitleMenu`]).
    ///
    /// The stock `TitleScene` owns the selection index; the draw path marks it
    /// only through `root.queryUI('menu_selectCursor')`, which this copy's
    /// section leaves null (no class-`0x12E` graphics run), so the index is not
    /// on screen. The snapshot is read only while the scene stack's top is the
    /// title and cleared once the scene changes, so no consumer reads a stale
    /// menu as current.

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("SRPG Studio session snapshot"))
    }

    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("SRPG Studio session snapshot"))
    }

    /// `save%02d.sav`/`interruption.sav` stay unread: the envelope is not
    /// established, so the port refuses instead of guessing one.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("SRPG Studio save%02d.sav"))
    }

    fn import_original_save(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("SRPG Studio save%02d.sav"))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let (phase, report) = match &self.boot {
            Boot::Closed => ("closed", None),
            Boot::Opened { .. } => ("opened", None),
            Boot::Loaded(report) => ("loaded", Some(report)),
        };
        let first = self
            .events
            .as_ref()
            .and_then(|machine| machine.commands().first());
        // The scene stack's top and the installed start map are the two facts
        // `SceneController.newGame` leaves behind (`0x418E00` installs the map,
        // then the stack resets to type 3). A driver that pushed the scene
        // without the install, or the reverse, is visible here without reading
        // a log line.
        let (scene, scene_command, installed_map) = {
            let session = self.session.borrow();
            let target = scene::frame_target(&session.scenes);
            (
                target.map(|(scene_type, _)| scene_type),
                target.map(|(_, command_type)| command_type),
                session.installed_map.as_ref().map(|record| {
                    serde_json::json!({
                        "index": record.index,
                        "width": record.width,
                        "height": record.height,
                        "name": record.name,
                        "end": record.end,
                    })
                }),
            )
        };
        let value = serde_json::json!({
            "engine": ENGINE_ID,
            "client": self.client.0,
            "phase": phase,
            "units": report.map_or(0, |report| report.units),
            "evaluated": report.map_or(0, |report| report.evaluated),
            "failed": report.map(|report| report.failed.clone()).unwrap_or_default(),
            "root_members": host_api::ROOT_MEMBERS.len(),
            "data_section_bytes": self.data.as_ref().map_or(0, |section| section.bytes().len()),
            "data_lead": self.data.as_ref().map(|section| section.lead()),
            "data_cursor": self.data.as_ref().map(|section| section.cursor()),
            "event_page": self.page_offset,
            "event_name": self.page_list.as_ref().map(|list| list.event_name.clone()),
            "event_class": first.map(|record| record.class.class),
            "event_text": first.map(|record| {
                record
                    .texts()
                    .first()
                    .map(|text| text.trim_end_matches('\0').to_string())
                    .unwrap_or_default()
            }),
            "event_commands": self.events.as_ref().map_or(0, |machine| machine.commands().len()),
            "event_frames": self.events.as_ref().map_or(0, Machine::frames),
            "event_done": self.events.as_ref().map_or(true, Machine::finished),
            "scene": scene.unwrap_or(0),
            "scene_command": scene_command,
            "installed_map": installed_map,
            // The load/save manager's session cells: `[0x503178]` (the elapsed
            // play time the save writer copies) and the temporary checkpoint
            // `setTemporaryInterruptionData` keeps at `[0x502FB4]+0x2C8`.
            "elapsed_ms": crate::save::elapsed_ms(),
            "save_checkpoint_bytes": crate::save::interruption_len(),
            // The base-data terrain structures behind `getTerrainFromPos`: the
            // class-0x12C chip block (absent in this copy by header `+0x10`
            // bit 0) and the two class-0x64 table lists `0x494160` reads.
            "terrain": crate::script_js::installed_terrain_snapshot().map(|terrain| {
                serde_json::json!({
                    "chip_block": terrain.chip_block,
                    "chips": terrain.chips.len(),
                    "by_name_at": terrain.by_name_at,
                    "by_name": terrain.by_name.len(),
                    "by_id_at": terrain.by_id_at,
                    "by_id": terrain.by_id.len(),
                })
            }),
            // The terrain the last in-bounds cell resolved to: the table, the
            // index, the array id and the record's name.
            "terrain_last": crate::script_js::last_terrain().map(|resolved| {
                serde_json::json!({
                    "chip": resolved.chip,
                    "chip_name": resolved.chip_name,
                    "selector": resolved.selector,
                    "table": resolved.table.trim_end_matches('\0'),
                    "table_width": resolved.table_width,
                    "index": resolved.index,
                    "id": resolved.id,
                    "second": resolved.second,
                    "record": resolved.record.id,
                    "record_name": resolved.record.name.trim_end_matches('\0'),
                })
            }),
            "scene_entered": self.scene_entered,
            // The end-game request `root.endGame` recorded: the session has
            // answered `VmYield::Halted` since it was set.
            "end_game": self.session.borrow().end_game,
            // The running title's scrollbar state (only while scene 0 is on
            // top): the visible command names and the selected index. The
            // copy carries no `menu_selectCursor` graphics record, so this is
            // the channel that shows which item a key moved to.
            "title_menu": self
                .session
                .borrow()
                .title_menu
                .as_ref()
                .map(crate::script_js::TitleMenu::to_json),
            "draw_commits": self.draw.borrow().commits(),
            "draw_visuals": self.draw.borrow().visuals().len(),
            "frame_due": self.frame_due,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Answers `root.*` calls of the game's scripts.
///
/// Every `Handled` row answers here from the state its `Dependency` names, and
/// the answer holds the class the type library declares.
/// `root.getEventCommandObject` and `root.getGraphicsManager` answer objects
/// rather than values, so they are built through
/// [`RootDispatch::call_root_object`]. The remaining `Open` rows reach no arm:
/// [`host_api::call_root`] refuses them by name before this method runs, because
/// their handler steps leave the port (a scene driver, an object graph, a handle
/// table, a cursor warp) and answering them would mean inventing the
/// value.
struct RootSurface {
    session: Rc<RefCell<Session>>,
    /// The client scope the load/save manager's file members read and write
    /// (`save%02d.sav` and `interruption.sav` on its Save mount).
    client: ClientId,
}

impl RootSurface {
    /// `root.getEventCommandObject()`: the wrapper of the running command.
    ///
    /// The handler at `0x427900` answers null unless the top scene record is the
    /// event scene (`0x0A`); inside one it reads the current command object's
    /// type at `+0xC` and answers the wrapper table entry at `0x470DB0`. The
    /// port answers the same null outside a running command, and builds the
    /// wrapper for a record whose interface it read; a type whose wrapper was
    /// not read fails by name instead of answering an empty object.
    fn event_command(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let session = self.session.borrow();
        if !session.in_event_scene() {
            return Ok(JsValue::null());
        }
        let Some(command) = session.command.as_ref() else {
            return Ok(JsValue::null());
        };
        crate::script_js::event_command_object(command, ctx)
    }
}

impl RootDispatch for RootSurface {
    fn call_root(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        args: &[JsValue],
    ) -> Result<JsValue> {
        let mut arguments = Vec::with_capacity(args.len());
        for value in args {
            arguments.push(variant_of(value)?);
        }
        let session = Rc::clone(&self.session);
        let mut answer = move |row: &'static RootMember, args: &[Variant]| -> Result<Variant> {
            session.borrow_mut().answer(row, args)
        };
        Ok(value_of(host_api::call_root(
            member,
            &arguments,
            &mut answer,
        )?)?)
    }

    /// Members whose arguments or result cross as JS objects rather than scalar VARIANTs.
    fn call_root_object(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Option<Result<JsValue>> {
        match member {
            "getEventCommandObject" => Some(self.event_command(ctx)),
            "getGraphicsManager" => Some(self.graphics_manager(ctx)),
            "getScreenEffect" => Some(self.screen_effect(ctx)),
            "getBaseData" => Some(self.base_data(ctx)),
            "getLoadSaveManager" => Some(self.load_save_manager(ctx)),
            "getExternalData" => Some(self.external_data(ctx)),
            "getMetaSession" => Some(self.meta_session(ctx)),
            "getMediaManager" => Some(self.media_manager(ctx)),
            "getSceneController" => Some(self.scene_controller(ctx)),
            "getConfigInfo" => Some(self.config_info(ctx)),
            "getUserExtension" => Some(self.user_extension(ctx)),
            "getCurrentSession" => Some(self.current_session(ctx)),
            "getMaterialManager" => Some(self.material_manager(ctx)),
            "getHpDecoration" | "getSymbolDecoration" | "getIconDecoration" => {
                Some(self.decoration(member, args, ctx))
            }
            "querySoundHandle" => Some(self.sound_handle(args, ctx)),
            "createEmptyHandle" => Some(self.empty_handle(ctx)),
            "createResourceHandle" => Some(self.resource_handle(args, ctx)),
            "queryUI" => Some(self.query_ui(args, ctx)),
            "queryTextUI" => Some(self.query_text_ui(args, ctx)),
            "drawMapAll" => Some(self.draw_map_all(args, ctx)),
            "drawFadeLight" => Some(self.draw_fade_light(args, ctx)),
            "drawWavePanel" => Some(self.draw_wave_panel(args, ctx)),
            "drawCharChipHpGauge" => Some(self.draw_char_chip_hp_gauge(args, ctx)),
            "drawCharChipStateIcon" => Some(self.draw_char_chip_state_icon(args, ctx)),
            "drawCharChipSymbol" => Some(self.draw_char_chip_symbol(args, ctx)),
            "duplicateItem" => Some(self.duplicate_item(args, ctx)),
            "getDefaultMessageLayout" => Some(self.default_message_layout(args, ctx)),
            "getEventGenerator" => Some(self.event_generator(args, ctx)),
            "getBacklogCommand" => Some(self.backlog_command(args, ctx)),
            "getChainEvent" => Some(self.chain_event(args, ctx)),
            "queryGraphicsHandle" => Some(self.graphics_handle(args, ctx)),
            "queryAnime" => Some(self.query_anime(args, ctx)),
            "queryScreen" => Some(self.query_screen(args, ctx)),
            "getAnimePreference" | "getRestPreference" | "getStoryPreference" => {
                Some(self.preference(member, args, ctx))
            }
            _ => None,
        }
    }
}

impl RootSurface {
    /// `root.getGraphicsManager()`: the manager object of [`crate::draw`].
    fn graphics_manager(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getGraphicsManager")
            .context("srpgstudio: getGraphicsManager is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getGraphicsManager is {:?}, not Handled",
            row.status
        );
        draw::graphics_manager(ctx)
    }

    /// `root.getScreenEffect()`: the screen-effect state object.
    ///
    /// `SceneManager.setEffectAllRange` (`scene\scene-title.js` enter) calls
    /// `setAlpha`/`setRange` on it; the full-screen fade has no `Visual`
    /// variant in the port, so the object stores the request.
    fn screen_effect(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getScreenEffect")
            .context("srpgstudio: getScreenEffect is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getScreenEffect is {:?}, not Handled",
            row.status
        );
        draw::screen_effect(ctx)
    }

    /// `root.getLoadSaveManager()`: the load/save manager object.
    ///
    /// The manager's file members read and write the client's Save mount with
    /// the native names (`save%02d.sav`, `interruption.sav`) and the port's
    /// record ([`crate::save`]); `setTemporaryInterruptionData`
    /// (`RetryControl.register`'s checkpoint) keeps its scene/restart gate. The
    /// gate publishes the base scene record's type (`[0x502FB4]+0x56FB8`), the
    /// `game.ini` restart switch (`[0x510500]+8`) and the installed map's facts
    /// (`[0x502FB4]+0x264`), so a saved slot names its map after a restart.
    fn load_save_manager(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getLoadSaveManager")
            .context("srpgstudio: getLoadSaveManager is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getLoadSaveManager is {:?}, not Handled",
            row.status
        );
        let gate = {
            let session = self.session.borrow();
            crate::script_js::SaveGate {
                base_scene: session.base_scene(),
                restart_on_error: session.script_error_restart,
                map: session.installed_map.as_ref().map(|record| crate::save::SaveMap {
                    id: record.index,
                    name: record.name.clone(),
                    width: record.width,
                    height: record.height,
                    chapter: record.chapter,
                    map_type: record.map_type,
                }),
            }
        };
        crate::script_js::load_save_manager(ctx, self.client, gate)
    }

    /// `root.getExternalData()`: the external-data object.
    ///
    /// New-install state: no clear point, no registered unit, no active save
    /// file, an empty env namespace. The on-disk user-data exchange and the
    /// env writers are the save leaf's work.
    fn external_data(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getExternalData")
            .context("srpgstudio: getExternalData is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getExternalData is {:?}, not Handled",
            row.status
        );
        crate::script_js::external_data(ctx)
    }

    /// `root.getMetaSession()`: the meta-session singleton.
    ///
    /// A state container many plugin units read and write (gold, variable and
    /// switch tables, difficulty, the `global` scratch map). The port keeps it
    /// in-memory with new-session defaults; user-data persistence is the save
    /// leaf's work.
    fn meta_session(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getMetaSession")
            .context("srpgstudio: getMetaSession is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getMetaSession is {:?}, not Handled",
            row.status
        );
        crate::script_js::meta_session(ctx)
    }

    /// `root.getMediaManager()`: the media manager object.
    ///
    /// The title asks `setSoundVolume` while the demo entry fades; the setters
    /// now update per-mille gains and re-gain the live channels. Playback entry
    /// points queue the adapter's shared `PlayAudio`/`StopAudio` commands at
    /// the hook boundary ([`crate::audio`]).
    fn media_manager(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getMediaManager")
            .context("srpgstudio: getMediaManager is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getMediaManager is {:?}, not Handled",
            row.status
        );
        crate::script_js::media_manager(ctx)
    }

    /// `root.getSceneController()`: the scene controller object.
    ///
    /// The title asks for its background image and calls
    /// `initializeMetaSession(difficulty)` when the `NewGame` flow starts
    /// (`scene-title.js:633`), then `newGame` when the flow ends
    /// (`scene-title.js:417`). The former is answered behind the base-scene
    /// gate and stores the selection in the meta session; the latter stops by
    /// name at the start-map preparation this copy's project `+0x37C` selects:
    /// the map list is project `+0xA0`, a class-`0x190` `loadDataList` whose
    /// record grammar is decoded (`0x47FA80`), but the project block is the
    /// `0x45CE5A` framing walk's record and that walk is not decoded, so the
    /// list is not addressed and the record table is not decoded. The project scene table is not
    /// decoded either, so the background answer is null — the stock
    /// `ScrollBackground` null branch draws nothing, and the title's own panel
    /// visuals still commit. The remaining session entry points fail by name.
    fn scene_controller(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getSceneController")
            .context("srpgstudio: getSceneController is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getSceneController is {:?}, not Handled",
            row.status
        );
        let session = self.session.borrow();
        let base_scene = session.base_scene();
        let tail = session
            .project_config
            .as_ref()
            .and_then(|config| config.as_ref().ok())
            .map_or([0; 5], |config| config.tail_words);
        // `0x45A730` compares each map record's `+8` against the id; the walk's
        // finished records are what the member can honestly look the id up in.
        let (map_count, map_walked, start_map_walked) = match session.map_list.as_ref() {
            Some(Ok(list)) => (
                list.count,
                list.records.len(),
                list.record_with_index(tail[2]).is_some(),
            ),
            _ => (0, 0, false),
        };
        drop(session);
        let start = crate::script_js::NewGameStart {
            start_map: tail[2],
            rest_entry: tail[4],
            start_map_walked,
            map_count,
            map_walked,
        };
        crate::script_js::scene_controller(base_scene, start, ctx)
    }

    /// `root.getConfigInfo()`: the `IScriptConfigInfo` object (`06.11b`).
    ///
    /// The handler at `0x426700` answers the interface built at `0x40A03D`;
    /// the port builds it from the session's decoded project block on every
    /// call. Without a decoded block the member fails with the decoder's
    /// named reason instead of answering empty texts or zeros.
    fn config_info(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getConfigInfo")
            .context("srpgstudio: getConfigInfo is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getConfigInfo is {:?}, not Handled",
            row.status
        );
        let session = self.session.borrow();
        let config = session.project_config()?;
        crate::script_js::config_info(config, ctx)
    }

    /// `root.getCurrentSession()`: the game session object (`0x426660`).
    ///
    /// The handler copies the session interface constructed at start-up
    /// (`0x409F3F`, wrapper vtable `0x4DEB70`) with `AddRef`. The port holds
    /// the map `SceneController.newGame` installed (if any) and hands it to the
    /// session object, whose `getCurrentMapInfo` answers it; with no map the
    /// member answers null, `root.openMap` answers false, so the demo entry
    /// degrades to `NotEnter` and the map layer draws nothing.
    fn current_session(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getCurrentSession")
            .context("srpgstudio: getCurrentSession is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getCurrentSession is {:?}, not Handled",
            row.status
        );
        let installed = self.session.borrow().installed_map.clone();
        let events = match &self.session.borrow().project_events {
            Some(Ok(events)) => Some(events.clone()),
            _ => None,
        };
        crate::script_js::game_session(installed.as_ref(), events.as_ref(), ctx)
    }

    /// `root.getMaterialManager()`: the material manager object (`0x426620`).
    ///
    /// The handler copies the interface at `[0x5032B4]`. The stock Setup
    /// wrappers pre-build material images through it; the material tables are
    /// not decoded, so `createImage` answers an opaque handle and the voice
    /// entry points fail by name.
    fn material_manager(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getMaterialManager")
            .context("srpgstudio: getMaterialManager is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getMaterialManager is {:?}, not Handled",
            row.status
        );
        crate::script_js::material_manager(ctx)
    }

    /// `root.getHpDecoration`/`getSymbolDecoration`/`getIconDecoration`: the
    /// map decoration objects.
    ///
    /// The handlers build a decoration through the project factory; the port
    /// models the object's configuration half and presents no map to rasterise
    /// it into. The declared argument shape is
    /// enforced here because the object path bypasses [`host_api::call_root`].
    fn decoration(
        &self,
        member: &str,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Result<JsValue> {
        let row = host_api::root_member(member)
            .with_context(|| format!("srpgstudio: {member} is not in ROOT_MEMBERS"))?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.{member} is {:?}, not Handled",
            row.status
        );
        ensure!(
            row.args.contains(&args.len()),
            "srpgstudio: root.{member} takes {:?} argument(s), got {}",
            row.args,
            args.len()
        );
        for (index, value) in args.iter().enumerate() {
            ensure!(
                value.as_number().is_some(),
                "srpgstudio: root.{member} takes a long at argument {}, got {value:?}",
                index + 1
            );
        }
        crate::script_js::decoration_object(member, ctx)
    }

    /// `root.getUserExtension()`: the `IScriptUserExtension` object (`06.11b`).
    ///
    /// The handler at `0x426720` answers the interface built at `0x40A091`;
    /// the port builds it from the same decoded block. Its
    /// `isUnitCommandMovable` member stays Open per member (the `+0x298` list
    /// is not decoded) and fails by name.
    fn user_extension(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getUserExtension")
            .context("srpgstudio: getUserExtension is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getUserExtension is {:?}, not Handled",
            row.status
        );
        let session = self.session.borrow();
        let config = session.project_config()?;
        crate::script_js::user_extension(&config.user_extension, ctx)
    }

    /// `root.querySoundHandle(key)`: the handle of a decoded sound record.
    ///
    /// The key is resolved against the project sound table (class `0x2BE`,
    /// project `+0x448`); an unknown key fails by name with the table's
    /// location instead of answering an opaque handle. The handle carries the
    /// record's `+0x18`/`+0x1C` words the media manager reads back.
    fn sound_handle(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("querySoundHandle")
            .context("srpgstudio: querySoundHandle is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.querySoundHandle is {:?}, not Handled",
            row.status
        );
        let key = args
            .first()
            .map(|value| {
                value
                    .to_string(ctx)
                    .map(|text| text.to_std_string_escaped())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let (first, reference) = audio::resolve_key(&key)?;
        crate::script_js::resource_handle(first, reference, Some(&key), ctx)
    }

    fn empty_handle(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("createEmptyHandle")
            .context("srpgstudio: createEmptyHandle is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.createEmptyHandle is {:?}, not Handled",
            row.status
        );
        crate::script_js::create_empty_handle(ctx)
    }

    fn resource_handle(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("createResourceHandle")
            .context("srpgstudio: createResourceHandle is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.createResourceHandle is {:?}, not Handled",
            row.status
        );
        let is_runtime = args.first().is_some_and(JsValue::to_boolean);
        let int_at = |i: usize, ctx: &mut ScriptContext| -> i32 {
            args.get(i)
                .and_then(|v| v.to_i32(ctx).ok())
                .unwrap_or(0)
        };
        let id = int_at(1, ctx);
        let color_index = int_at(2, ctx);
        let x_src = int_at(3, ctx);
        let y_src = int_at(4, ctx);
        crate::script_js::create_resource_handle(is_runtime, id, color_index, x_src, y_src, ctx)
    }

    /// `root.queryUI(key)`: the project UI record's picture, or null.
    ///
    /// The handler `0x4272D0` resolves the key through `0x427140` over the
    /// project UI table (`project+0x450`, class `0x2BF`) and hands the record's
    /// `+0x18`/`+0x1C`/`+0x20` to `0x423CB0`. An unknown key answers null (the
    /// handler stores 0). `0x48E740` answers null for every graphics selector
    /// other than 0 and 1, which is the branch `gamelogo_frame`'s record takes
    /// (`0x00020000`: selector 2); the port follows the same branch.
    ///
    /// A selector of 0 or 1 searches the class-`0x12E` lists at
    /// `project+0x520`/`+0x55C` by the record's group and index. The native
    /// project constructor (`0x45E140`) builds fifteen lists per selector; the
    /// section loader fills the selector-0 lists only, and the selector-1 array
    /// has no writer at all, so a selector-1 record such as
    /// `menu_selectCursor` resolves to no record and answers null, exactly as
    /// `0x48E740`'s search does. A resolved record builds the picture object
    /// the port can name; its measure and draw members fail by name until the
    /// runtime pool division is measured.
    fn query_ui(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("queryUI")
            .context("srpgstudio: queryUI is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.queryUI is {:?}, not Handled",
            row.status
        );
        let key = args
            .first()
            .map(|value| {
                value
                    .to_string(ctx)
                    .map(|text| text.to_std_string_escaped())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let session = self.session.borrow();
        let ui = session.project_ui()?;
        let Some(record) = ui.ui_record(&key) else {
            return Ok(JsValue::null());
        };
        match record.graphics_selector() {
            selector @ 0..=1 => {
                let graphics = session.project_graphics()?;
                let Some(picture) =
                    graphics.record(selector, record.group, record.graphics_index())
                else {
                    return Ok(JsValue::null());
                };
                draw::graphics_picture(ctx, picture)
            }
            _ => Ok(JsValue::null()),
        }
    }

    /// `root.queryTextUI(key)`: the project text-UI record's interface, or null.
    ///
    /// The handler `0x427320` resolves the key through `0x427140` over the
    /// project text-UI table (`project+0x454`, class `0x2C0`) and answers the
    /// interface at record `+0x2C` (type library `IScriptInteropTextUI`). The
    /// port decodes the record and builds a fresh object: `getColor` answers
    /// the loader-swapped record colour; `getFont` and `getUIImage` fail by
    /// name until their record fields and the graphics lists are established.
    fn query_text_ui(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("queryTextUI")
            .context("srpgstudio: queryTextUI is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.queryTextUI is {:?}, not Handled",
            row.status
        );
        let key = args
            .first()
            .map(|value| {
                value
                    .to_string(ctx)
                    .map(|text| text.to_std_string_escaped())
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        let session = self.session.borrow();
        let ui = session.project_ui()?;
        let Some(record) = ui.text_ui_record(&key) else {
            return Ok(JsValue::null());
        };
        let picture = session
            .project_graphics
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .and_then(|graphics| {
                graphics.record(record.image >> 16, record.option, record.image & 0xFFFF)
            });
        draw::text_ui_object(record, picture, ctx)
    }

    /// `root.getBaseData()`: the base-data object.
    ///
    /// `CommandMixer.mixCommand` reads `getCommandLayoutList(type)` from it;
    /// the lists come from the section's structured scan (`0x45CE5A` run not
    /// decoded, the lists are addressed by structure like the page list).
    fn base_data(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let row = host_api::root_member("getBaseData")
            .context("srpgstudio: getBaseData is not in ROOT_MEMBERS")?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.getBaseData is {:?}, not Handled",
            row.status
        );
        let session = self.session.borrow();
        let layouts = session.layouts.as_ref().context(
            "srpgstudio: the data section carries no command layout the scan accepts",
        )?;
        let map_list = session.map_list.as_ref();
        let class_list = session.class_list.as_ref();
        crate::script_js::base_data(&layouts.lists, map_list, class_list, ctx)
    }

    fn ensure_handled(name: &str) -> Result<()> {
        let row = host_api::root_member(name)
            .with_context(|| format!("srpgstudio: {name} is not in ROOT_MEMBERS"))?;
        ensure!(
            row.status == Status::Handled,
            "srpgstudio: root.{name} is {:?}, not Handled",
            row.status
        );
        Ok(())
    }

    fn js_string_arg(args: &[JsValue], index: usize, ctx: &mut ScriptContext) -> String {
        args.get(index)
            .filter(|v| !v.is_null() && !v.is_undefined())
            .and_then(|v| v.to_string(ctx).ok())
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default()
    }

    fn js_i32_arg(args: &[JsValue], index: usize, ctx: &mut ScriptContext) -> i32 {
        args.get(index)
            .and_then(|v| v.to_i32(ctx).ok())
            .unwrap_or(0)
    }

    fn js_i32_array(value: Option<&JsValue>, ctx: &mut ScriptContext) -> Vec<i32> {
        let Some(obj) = value.and_then(JsValue::as_object) else {
            return Vec::new();
        };
        let len = obj
            .get(JsString::from("length"), ctx)
            .ok()
            .and_then(|v| v.to_i32(ctx).ok())
            .unwrap_or(0)
            .max(0) as usize;
        let mut out = Vec::with_capacity(len.min(4096));
        for i in 0..len.min(4096) {
            if let Ok(elem) = obj.get(i as u32, ctx)
                && let Ok(n) = elem.to_i32(ctx)
            {
                out.push(n);
            }
        }
        out
    }

    fn call_obj_i32(
        obj: &boa_engine::JsObject,
        method: &str,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Option<i32> {
        let prop = obj.get(JsString::from(method), ctx).ok()?;
        let func = prop.as_callable()?;
        let res = func.call(&JsValue::from(obj.clone()), args, ctx).ok()?;
        res.to_i32(ctx).ok()
    }

    fn draw_map_all(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("drawMapAll")?;
        ensure!(
            args.len() == 1,
            "srpgstudio: root.drawMapAll takes 1 argument(s), got {}",
            args.len()
        );
        let installed = self.session.borrow().installed_map.clone();
        if let Some(record) = installed {
            let _ = draw::try_with_state(|state| {
                if state.chip_sheets_installed() && state.draw_map_chips(&record).is_ok() {
                    return Ok(());
                }
                state.draw_map_all_fallback(record.width, record.height)
            })?;
            return Ok(JsValue::undefined());
        }
        let map_obj = args.first().and_then(JsValue::as_object);
        let cols = map_obj
            .as_ref()
            .and_then(|obj| Self::call_obj_i32(obj, "getMapWidth", &[], ctx))
            .filter(|&w| w > 0)
            .unwrap_or(20) as u32;
        let rows = map_obj
            .as_ref()
            .and_then(|obj| Self::call_obj_i32(obj, "getMapHeight", &[], ctx))
            .filter(|&h| h > 0)
            .unwrap_or(15) as u32;
        let _ = draw::try_with_state(|state| state.draw_map_all_fallback(cols, rows))?;
        Ok(JsValue::undefined())
    }

    fn draw_fade_light(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("drawFadeLight")?;
        ensure!(
            args.len() == 3,
            "srpgstudio: root.drawFadeLight takes 3 argument(s), got {}",
            args.len()
        );
        let indices = Self::js_i32_array(args.first(), ctx);
        let color = draw::map_grid_color(&args[1..3], ctx)?;
        let map_cols = self
            .session
            .borrow()
            .installed_map
            .as_ref()
            .map(|m| m.width)
            .unwrap_or(20);
        let _ = draw::try_with_state(|state| state.draw_fade_light_cells(&indices, map_cols, color))?;
        Ok(JsValue::undefined())
    }

    fn draw_wave_panel(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("drawWavePanel")?;
        ensure!(
            args.len() == 3,
            "srpgstudio: root.drawWavePanel takes 3 argument(s), got {}",
            args.len()
        );
        let indices = Self::js_i32_array(args.first(), ctx);
        let scroll_count = Self::js_i32_arg(args, 2, ctx);
        let map_cols = self
            .session
            .borrow()
            .installed_map
            .as_ref()
            .map(|m| m.width)
            .unwrap_or(20);
        let _ = draw::try_with_state(|state| {
            state.draw_wave_panel_cells(&indices, map_cols, scroll_count)
        })?;
        Ok(JsValue::undefined())
    }

    fn draw_char_chip_hp_gauge(
        &self,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Result<JsValue> {
        Self::ensure_handled("drawCharChipHpGauge")?;
        ensure!(
            args.len() == 3,
            "srpgstudio: root.drawCharChipHpGauge takes 3 argument(s), got {}",
            args.len()
        );
        let x = Self::js_i32_arg(args, 0, ctx);
        let y = Self::js_i32_arg(args, 1, ctx);
        let unit = args.get(2).and_then(JsValue::as_object);
        let hp = unit
            .as_ref()
            .and_then(|u| Self::call_obj_i32(u, "getHp", &[], ctx))
            .unwrap_or(1);
        let mhp = unit
            .as_ref()
            .and_then(|u| Self::call_obj_i32(u, "getParamValue", &[JsValue::from(0)], ctx))
            .filter(|&v| v > 0)
            .unwrap_or_else(|| hp.max(1));
        let _ = draw::try_with_state(|state| state.draw_char_chip_hp_gauge(x, y, hp, mhp))?;
        Ok(JsValue::undefined())
    }

    fn draw_char_chip_state_icon(
        &self,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Result<JsValue> {
        Self::ensure_handled("drawCharChipStateIcon")?;
        ensure!(
            args.len() == 3,
            "srpgstudio: root.drawCharChipStateIcon takes 3 argument(s), got {}",
            args.len()
        );
        let x = Self::js_i32_arg(args, 0, ctx);
        let y = Self::js_i32_arg(args, 1, ctx);
        let count = args
            .get(2)
            .and_then(JsValue::as_object)
            .and_then(|u| {
                let prop = u.get(JsString::from("getTurnStateList"), ctx).ok()?;
                let list = prop
                    .as_callable()?
                    .call(&JsValue::from(u.clone()), &[], ctx)
                    .ok()?;
                let list_obj = list.as_object()?;
                Self::call_obj_i32(&list_obj, "getCount", &[], ctx)
            })
            .unwrap_or(0)
            .max(0) as usize;
        let _ = draw::try_with_state(|state| state.draw_char_chip_state_icon(x, y, count))?;
        Ok(JsValue::undefined())
    }

    fn draw_char_chip_symbol(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("drawCharChipSymbol")?;
        ensure!(
            args.len() == 3,
            "srpgstudio: root.drawCharChipSymbol takes 3 argument(s), got {}",
            args.len()
        );
        let x = Self::js_i32_arg(args, 0, ctx);
        let y = Self::js_i32_arg(args, 1, ctx);
        let unit_type = args
            .get(2)
            .and_then(JsValue::as_object)
            .and_then(|u| Self::call_obj_i32(&u, "getUnitType", &[], ctx))
            .unwrap_or(0);
        let _ = draw::try_with_state(|state| state.draw_char_chip_symbol(x, y, unit_type))?;
        Ok(JsValue::undefined())
    }

    fn duplicate_item(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("duplicateItem")?;
        ensure!(
            args.len() == 1,
            "srpgstudio: root.duplicateItem takes 1 argument(s), got {}",
            args.len()
        );
        crate::script_js::duplicate_item_object(&args[0], ctx)
    }

    fn default_message_layout(
        &self,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Result<JsValue> {
        Self::ensure_handled("getDefaultMessageLayout")?;
        ensure!(
            args.len() == 1,
            "srpgstudio: root.getDefaultMessageLayout takes 1 argument(s), got {}",
            args.len()
        );
        let layout_type = Self::js_i32_arg(args, 0, ctx);
        let session = self.session.borrow();
        let ui = session.project_ui.as_ref().and_then(|res| res.as_ref().ok());
        let graphics = session
            .project_graphics
            .as_ref()
            .and_then(|res| res.as_ref().ok());
        crate::script_js::default_message_layout(layout_type, ui, graphics, ctx)
    }

    fn event_generator(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("getEventGenerator")?;
        ensure!(
            args.is_empty(),
            "srpgstudio: root.getEventGenerator takes 0 argument(s), got {}",
            args.len()
        );
        crate::script_js::event_generator(ctx)
    }

    fn backlog_command(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("getBacklogCommand")?;
        ensure!(
            args.len() == 1,
            "srpgstudio: root.getBacklogCommand takes 1 argument(s), got {}",
            args.len()
        );
        let index = Self::js_i32_arg(args, 0, ctx);
        let session = self.session.borrow();
        let Some(entry) = usize::try_from(index)
            .ok()
            .and_then(|i| session.backlog.get(i))
        else {
            return Ok(JsValue::null());
        };
        let ui = session.project_ui.as_ref().and_then(|res| res.as_ref().ok());
        crate::script_js::backlog_command_object(entry, ui, ctx)
    }

    fn chain_event(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("getChainEvent")?;
        ensure!(
            args.len() == 1,
            "srpgstudio: root.getChainEvent takes 1 argument(s), got {}",
            args.len()
        );
        let index = Self::js_i32_arg(args, 0, ctx);
        let session = self.session.borrow();
        let Some(entry) = usize::try_from(index)
            .ok()
            .and_then(|i| session.chain_events.get(i))
        else {
            return Ok(JsValue::null());
        };
        crate::script_js::chain_event_object(entry, ctx)
    }

    fn graphics_handle(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("queryGraphicsHandle")?;
        ensure!(
            args.len() <= 1,
            "srpgstudio: root.queryGraphicsHandle takes 0 or 1 argument(s), got {}",
            args.len()
        );
        let key = Self::js_string_arg(args, 0, ctx);
        if key.is_empty() {
            return crate::script_js::create_empty_handle(ctx);
        }
        let session = self.session.borrow();
        let Some(Ok(ui)) = session.project_ui.as_ref() else {
            return crate::script_js::create_empty_handle(ctx);
        };
        let Some(record) = ui.ui_record(&key) else {
            return crate::script_js::create_empty_handle(ctx);
        };
        let selector = record.graphics_selector();
        if selector > 1 {
            return crate::script_js::create_empty_handle(ctx);
        }
        crate::script_js::create_resource_handle(
            selector == 1,
            record.graphics_index() as i32,
            record.group as i32,
            0,
            0,
            ctx,
        )
    }

    fn query_anime(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("queryAnime")?;
        ensure!(
            args.len() <= 1,
            "srpgstudio: root.queryAnime takes 0 or 1 argument(s), got {}",
            args.len()
        );
        let _key = Self::js_string_arg(args, 0, ctx);
        Ok(JsValue::null())
    }

    fn query_screen(&self, args: &[JsValue], ctx: &mut ScriptContext) -> Result<JsValue> {
        Self::ensure_handled("queryScreen")?;
        ensure!(
            args.len() <= 1,
            "srpgstudio: root.queryScreen takes 0 or 1 argument(s), got {}",
            args.len()
        );
        let key = Self::js_string_arg(args, 0, ctx);
        if key.is_empty() {
            return Ok(JsValue::null());
        }
        crate::script_js::screen_object(&key, ctx)
    }

    fn preference(
        &self,
        member: &str,
        args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Result<JsValue> {
        Self::ensure_handled(member)?;
        ensure!(
            args.is_empty(),
            "srpgstudio: root.{member} takes 0 argument(s), got {}",
            args.len()
        );
        crate::script_js::preference_object(member, ctx)
    }
}

/// The host button one engine `InputType` id names (`0..=11`).
fn input_key_mask(code: i32) -> u64 {
    match code {
        0 => buttons::LEFT,
        1 => buttons::UP,
        2 => buttons::RIGHT,
        3 => buttons::DOWN,
        4 => buttons::ENTER,
        5 => buttons::ESCAPE,
        6 => buttons::SHIFT,
        7 => buttons::CTRL,
        8 => buttons::PAGE_UP | buttons::KEY_Q,
        9 => buttons::PAGE_DOWN | buttons::KEY_E,
        10 => buttons::TAB,
        11 => buttons::BACKSPACE,
        _ => 0,
    }
}

/// One `long` argument of a call.
///
/// The engine's IDispatch converts a script number to a `long` by truncation, so
/// a fractional argument loses its fraction rather than being refused.
fn long_arg(args: &[Variant], index: usize, member: &str) -> Result<i32> {
    match args.get(index) {
        Some(Variant::Number(number)) => Ok(number.trunc() as i32),
        other => bail!(
            "srpgstudio: root.{member} takes a long at argument {}, got {other:?}",
            index + 1
        ),
    }
}

/// One `VARIANT_BOOL` argument of a call.
///
/// The handlers compare the argument with `-1`, the VARIANT_BOOL truth value, so
/// a script number is true only when it is exactly `-1`; that comparison is the
/// evidence for this conversion and is not a convenience default.
fn flag_arg(args: &[Variant], index: usize, member: &str) -> Result<bool> {
    match args.get(index) {
        Some(Variant::Boolean(flag)) => Ok(*flag),
        Some(Variant::Number(number)) => Ok(*number == -1.0),
        other => bail!(
            "srpgstudio: root.{member} takes a boolean at argument {}, got {other:?}",
            index + 1
        ),
    }
}

impl Session {
    /// Answer one `Handled` member from this session's state.
    ///
    /// Every arm mirrors one handler body: the same field, the same gate and the
    /// same class. An arm that would need state this session does not carry is
    /// not written here — the row is `Open` instead.
    fn answer(&mut self, row: &RootMember, args: &[Variant]) -> Result<Variant> {
        let member = row.name;
        let number = |value: i32| Ok(Variant::Number(f64::from(value)));
        let flag = |value: bool| Ok(Variant::Boolean(value));
        match member {
            // `0x426F90`: the handler posts a window-close message through
            // `[0x4C5390]`. The port owns no window; it records the request and
            // [`SrpgVm::step`] answers `VmYield::Halted` after the calling
            // frame commits, which is the shared adapter port's terminal yield
            // (the runtime skips a halted session and the desktop host closes
            // when every session halted).
            "endGame" => {
                self.end_game = true;
                Ok(Variant::Undefined)
            }
            // `[0x503108]` / `[0x503110]`: the game area the host presents.
            "getGameAreaWidth" => number(self.screen[0] as i32),
            "getGameAreaHeight" => number(self.screen[1] as i32),
            // `[0x510550]` vtable `+0x20`: the input device's pointer.
            "getMouseX" => number(self.pointer[0]),
            "getMouseY" => number(self.pointer[1]),
            // `0x426F40`: the C `rand()` step over `[0x503118]`.
            "getRandomNumber" => number(self.random()),
            // `0x426F20`: the immediate `0x524`.
            "getScriptVersion" => number(0x524),
            // `0x427B40`: no map scene exists in the port; the demo entry
            // reads false and returns NotEnter.
            "openMap" => flag(false),
            // `0x425CB0`: the input device's held state for one engine key.
            // The engine's `InputType` ids map onto the host button word;
            // a key the host never presses reads false, which is the query's
            // own meaning, not a guessed answer.
            "isInputState" => {
                let code = long_arg(args, 0, member)?;
                let mask = input_key_mask(code);
                flag(mask != 0 && self.buttons & mask != 0)
            }
            // `0x425CE0`: the device's action table for one engine key
            // (vtable `+0x28`, `0x458600`). The poll `0x458060` clears the
            // 15-dword action table each tick and the pad sources set an entry
            // only on an up->down transition (`0x45827e`, `0x458352`); the
            // port answers its running frame's action word, whose transition
            // is taken against the previous frame's held word.
            "isInputAction" => {
                let code = long_arg(args, 0, member)?;
                let mask = input_key_mask(code);
                flag(mask != 0 && self.frame_action & mask != 0)
            }
            // `0x4255D0`: the mouse state table (vtable `+0x2c`, `0x4586a0`
            // reads backend `+0x1c`). The mouse poll `0x458ae0` keeps button
            // state from the DirectInput button bits and latches the movement
            // and wheel entries; only device re-activation (`0x458440`)
            // clears them.
            "isMouseState" => {
                let code = long_arg(args, 0, member)?;
                let held = match code {
                    1 => self.buttons & buttons::MOUSE_LEFT != 0,
                    2 => self.buttons & buttons::MOUSE_RIGHT != 0,
                    3 => self.buttons & buttons::MOUSE_MIDDLE != 0,
                    _ => false,
                };
                flag(match code {
                    0 => self.mouse_moved,
                    4 => self.wheel_down,
                    5 => self.wheel_up,
                    _ => held,
                })
            }
            // `0x425600`: the mouse action table (vtable `+0x30`, `0x4586e0`
            // reads backend `+0x58`). The poll `0x458ae0` clears it each tick,
            // sets index 0 on a movement event, indices 1..=3 from the button
            // events/latches and 4/5 from the wheel sign; the port answers its
            // running frame's action word, with MOV from the pointer delta.
            "isMouseAction" => {
                let code = long_arg(args, 0, member)?;
                flag(match code {
                    0 => self.pointer_moved,
                    1 => self.frame_action & buttons::MOUSE_LEFT != 0,
                    2 => self.frame_action & buttons::MOUSE_RIGHT != 0,
                    3 => self.frame_action & buttons::MOUSE_MIDDLE != 0,
                    4 => self.frame_action & buttons::WHEEL_DOWN != 0,
                    5 => self.frame_action & buttons::WHEEL_UP != 0,
                    _ => false,
                })
            }
            // `[0x503270]+offset`: the project record.
            "getLargeFaceWidth" => number(self.project.large_face[0]),
            "getLargeFaceHeight" => number(self.project.large_face[1]),
            "isLargeFaceUse" => flag(self.project.large_face_use),
            "isMessageBlackOutEnabled" => flag(self.project.message_blackout),
            "isMessageWindowFixed" => flag(self.project.message_window_fixed),
            "getCharChipWidth" => number(self.project.char_chip[0]),
            "getCharChipHeight" => number(self.project.char_chip[1]),
            "getIconWidth" => number(self.project.icon[0]),
            "getIconHeight" => number(self.project.icon[1]),
            "getMapChipWidth" => number(self.project.map_chip[0]),
            "getMapChipHeight" => number(self.project.map_chip[1]),
            // `[0x5102CC]` / `[0x5102C8]`: the viewport origin.
            "getViewportX" => number(self.viewport[0]),
            "getViewportY" => number(self.viewport[1]),
            "setViewportPos" => {
                self.viewport = [
                    long_arg(args, 0, member)?,
                    long_arg(args, 1, member)?,
                ];
                Ok(Variant::Undefined)
            }
            // `0x426FB0`: 0 from the screen-mode state, else 1/2 from the
            // full-screen flag.
            "getAppScreenMode" => number(if self.screen_state != 0 {
                0
            } else if self.full_screen {
                1
            } else {
                2
            }),
            // `[0x502FB4]+0x4F1D8`: the high-performance flag.
            "isHighPerfMode" => flag(self.high_perf),
            // `0x425D10`: the `game.ini` test-play integer.
            "isTestPlay" => flag(self.test_play),
            // `0x425DA0`: FALSE from the null pointer, else `[ptr+8]`.
            "isAbsoluteHit" => flag(self.absolute_hit.unwrap_or(false)),
            // `0x425D60`: FALSE without the console, else the project flag.
            "isOpeningEventSkip" => {
                flag(self.console && self.project.opening_event_skip)
            }
            // `0x427AB0`: the console gate, then the text.
            "log" => {
                if self.console {
                    log::info!(
                        "srpgstudio: {}",
                        match args.first() {
                            Some(Variant::Text(text)) => text.as_str(),
                            _ => "",
                        }
                    );
                }
                Ok(Variant::Undefined)
            }
            // `[0x502FB4]+type*4+0x57208`: seven bounded slots.
            "isSystemSettings" => {
                let slot = long_arg(args, 0, member)?;
                let Some(value) = usize::try_from(slot)
                    .ok()
                    .and_then(|slot| self.settings.get(slot))
                else {
                    bail!(
                        "srpgstudio: root.{member} takes a settings slot 0..=6, got {slot}; \
                         the native handler bounds the index and leaves the answer unwritten"
                    );
                };
                flag(*value)
            }
            // `[0x502FB4]+lIndex*4+0x5715C`: unbounded in the native writer.
            "setSelfSwitch" => {
                let slot = long_arg(args, 0, member)?;
                let value = flag_arg(args, 1, member)?;
                self.self_switches.insert(slot as u32, value);
                crate::script_js::set_self_switch(slot as u32, value);
                Ok(Variant::Undefined)
            }
            // `0x426170`: FALSE unless an event command runs.
            "isEventSkipMode" => flag(self.in_event_scene() && self.skip_mode),
            // `0x426150`: the write itself is ungated.
            "setEventSkipMode" => {
                self.skip_mode = flag_arg(args, 0, member)?;
                Ok(Variant::Undefined)
            }
            // `0x427A80`: the write is gated on a running event command.
            "setEventExitCode" => {
                let code = long_arg(args, 0, member)?;
                if self.in_event_scene() {
                    self.exit_code = code;
                }
                Ok(Variant::Undefined)
            }
            // `[0x502FB4]+0x4F20C`: the last exit code.
            "getEventExitCode" => number(self.exit_code),
            // `0x4279E0`: -1 when no command runs on the top record.
            "getEventCommandType" => number(
                self.top()
                    .and_then(|scene| scene.command_type)
                    .unwrap_or(-1),
            ),
            // `0x425E70`: the top record's scene type against `0x0A`.
            "isEventSceneActived" => flag(self.in_event_scene()),
            // `0x425F20` / `0x425F50`: the top and the base record.
            "getCurrentScene" => number(self.current_scene()),
            "getBaseScene" => number(self.base_scene()),
            // `0x425EA0`: the stored slot count minus one.
            "getChainEventCount" => number(self.chain_slots.wrapping_sub(1)),
            // `0x426810`: the event layer is the screen effect and the async
            // event list. The port models neither (the fade has no Visual
            // variant; no async event is registered), so the call
            // draws nothing and answers Undefined.
            "drawAsyncEventData" => Ok(Variant::Undefined),
            // `0x426120`: the background state against `0x64`.
            "isEventBackgroundVisible" => flag(self.background == BACKGROUND_VISIBLE),
            "changeScene" => {
                let scene_type = long_arg(args, 0, member)?;
                ensure!(
                    Self::is_valid_scene(scene_type),
                    "srpgstudio: root.changeScene received unknown scene type {scene_type}"
                );
                scene::change_scene(&mut self.scenes, scene_type);
                self.pending_scene_change = Some(scene_type);
                Ok(Variant::Undefined)
            }
            "closeMap" => {
                self.installed_map = None;
                crate::script_js::clear_last_terrain();
                Ok(Variant::Undefined)
            }
            "endEventCommand" => {
                let code = long_arg(args, 0, member)?;
                self.exit_code = code;
                self.pending_end_event_command = Some(code);
                Ok(Variant::Undefined)
            }
            "getBacklogCommandCount" => number(self.backlog.len() as i32),
            "msg" => {
                let text = match args.first() {
                    Some(Variant::Text(text)) => text.clone(),
                    Some(Variant::Number(n)) => n.to_string(),
                    Some(Variant::Boolean(b)) => b.to_string(),
                    _ => String::new(),
                };
                log::info!("srpgstudio msg: {text}");
                Ok(Variant::Undefined)
            }
            "queryCommand" => {
                let key = match args.first() {
                    Some(Variant::Text(text)) => text.as_str(),
                    _ => "",
                };
                let label = match key {
                    "ok" | "decision" => "OK",
                    "cancel" => "Cancel",
                    "config" => "Config",
                    "save" => "Save",
                    "load" => "Load",
                    "exit" => "Exit",
                    _ => "",
                };
                Ok(Variant::Text(label.to_string()))
            }
            "resetGame" => {
                self.reset_game_state();
                Ok(Variant::Undefined)
            }
            "resetVisualEventObject" => {
                self.background = 0;
                Ok(Variant::Undefined)
            }
            "setMousePos" => {
                let x = long_arg(args, 0, member)?;
                let y = long_arg(args, 1, member)?;
                self.pointer = [x, y];
                self.pointer_moved = true;
                self.mouse_moved = true;
                Ok(Variant::Undefined)
            }
            "startBackgroundChange" => {
                self.background = BACKGROUND_VISIBLE;
                Ok(Variant::Undefined)
            }
            other => bail!(
                "srpgstudio: root.{other} is a {:?} member and this port has no service \
                 behind it yet",
                row.dependency
            ),
        }
    }
}

/// One script value as the VARIANT the host boundary carries.
fn variant_of(value: &JsValue) -> Result<Variant> {
    if value.is_undefined() {
        return Ok(Variant::Undefined);
    }
    if let Some(boolean) = value.as_boolean() {
        return Ok(Variant::Boolean(boolean));
    }
    if let Some(number) = value.as_number() {
        return Ok(Variant::Number(number));
    }
    if let Some(text) = value.as_string() {
        return Ok(Variant::Text(text.to_std_string_escaped()));
    }
    bail!(
        "srpgstudio: a script argument of this kind has no VARIANT shape at the host \
         boundary ({} call site(s) use the member)",
        host_api::DENOMINATOR
    )
}

/// The VARIANT a member answered as the script's value.
fn value_of(variant: Variant) -> Result<JsValue> {
    match variant {
        Variant::Undefined => Ok(JsValue::undefined()),
        Variant::Boolean(boolean) => Ok(JsValue::from(boolean)),
        Variant::Number(number) => Ok(JsValue::from(number)),
        Variant::Text(text) => Ok(JsValue::from(JsString::from(text))),
        Variant::Handle(_) => bail!(
            "srpgstudio: an opaque handle cannot cross into the script layer; the port \
             carries no handle table yet"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        path::VfsPath,
        service::FileSystem,
        state::Command,
    };

    struct Host {
        clock: u64,
    }

    impl FileSystem for Host {
        fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(
            &mut self,
            _client: ClientId,
            _path: &VfsPath,
            _data: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(Error::ReadOnly)
        }
    }

    impl HostServices for Host {
        fn submit(
            &mut self,
            _client: ClientId,
            _commands: &[Command],
        ) -> crysirror_core::Result<()> {
            Ok(())
        }
        fn now_ms(&self) -> u64 {
            self.clock
        }
    }

    fn session(pointer: [i32; 2]) -> Rc<RefCell<Session>> {
        let mut state = Session::new([640, 480]);
        state.pointer = pointer;
        Rc::new(RefCell::new(state))
    }

    #[test]
    fn root_surface_answers_the_established_members() -> Result<()> {
        let mut host = Host { clock: 0 };
        let session = session([17, 23]);
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        js.set_dispatch(Box::new(RootSurface {
            session: Rc::clone(&session),
            client: ClientId(0),
        }));
        for member in host_api::ROOT_MEMBERS {
            js.register_root(member.name)?;
        }
        let mut scope = js.host(&mut host);
        let width = scope.eval_code("root.getGameAreaWidth()")?;
        assert_eq!(width.as_number(), Some(640.0));
        let height = scope.eval_code("root.getGameAreaHeight()")?;
        assert_eq!(height.as_number(), Some(480.0));
        let x = scope.eval_code("root.getMouseX()")?;
        assert_eq!(x.as_number(), Some(17.0));
        let y = scope.eval_code("root.getMouseY()")?;
        assert_eq!(y.as_number(), Some(23.0));
        // `0x426F40` answers `(state >> 16) & 0x7FFF` from the LCG step, so the
        // first value of the default seed is a whole number in `[0, 32767]`.
        let first = scope.eval_code("root.getRandomNumber()")?;
        let first = first.as_number().expect("a number");
        assert!(
            (0.0..=32767.0).contains(&first) && first.fract() == 0.0,
            "the session stream answers the C rand() step, got {first}"
        );
        // The engine's own constant, and the project record's zeroed metrics.
        let version = scope.eval_code("root.getScriptVersion()")?;
        assert_eq!(version.as_number(), Some(1316.0));
        let chip = scope.eval_code("root.getCharChipWidth()")?;
        assert_eq!(chip.as_number(), Some(0.0));
        // A setter writes the session and its getter reads it back.
        scope.eval_code("root.setViewportPos(32, 48)")?;
        let viewport = scope.eval_code("root.getViewportX() + root.getViewportY()")?;
        assert_eq!(viewport.as_number(), Some(80.0));
        // The bounded settings table refuses a slot the native handler bounds.
        let refused = scope
            .eval_code("root.isSystemSettings(7)")
            .expect_err("the native comparison bounds the slot at 6");
        assert!(
            refused.to_string().contains("isSystemSettings"),
            "the refusal names the member: {refused}"
        );
        // The session object answers the members the Setup path and the title's
        // map layer reach: a simulator whose configuration setters run, a null
        // map info, and map draw calls that record no operation. The members of
        // the map scene the port does not step fail by name.
        let game_session = scope.eval_code("root.getCurrentSession()")?;
        assert!(game_session.as_object().is_some(), "the session is an object");
        scope.eval_code("root.getCurrentSession().createMapSimulator().disableRestrictedPass()")?;
        let map = scope.eval_code("root.getCurrentSession().getCurrentMapInfo()")?;
        assert!(map.is_null(), "the port opens no map");
        scope.eval_code("root.getCurrentSession().drawMapSet(0, 0)")?;
        let refused = scope
            .eval_code("root.getCurrentSession().noSuchSessionMember()")
            .expect_err("undeclared session members fail by name");
        assert!(
            refused.to_string().contains("noSuchSessionMember"),
            "the refusal names the member: {refused}"
        );
        let refused = scope
            .eval_code("root.getCurrentSession().createMapSimulator().startSimulation({}, 4)")
            .expect_err("the simulation cost computation is not decoded");
        assert!(
            refused.to_string().contains("startSimulation"),
            "the refusal names the member: {refused}"
        );
        let error = scope
            .eval_code("root.getAllResourceHandle()")
            .expect_err("a member outside the declared surface");
        assert!(
            error.to_string().contains("getAllResourceHandle"),
            "an unlisted member fails with its name: {error}"
        );
        // 06.11b: the two project-config objects answer from the session's
        // decoded block on every call. Before the data section is read the
        // member fails by name; with a block set, both objects answer their
        // declared members.
        let refused = scope
            .eval_code("root.getConfigInfo()")
            .expect_err("the session holds no decoded project block yet");
        assert!(
            refused.to_string().contains("project config"),
            "the refusal names the block: {refused}"
        );
        session.borrow_mut().project_config = Some(Ok(fixture_project_config()));
        let option = scope.eval_code("root.getConfigInfo().isGameOptionOn(0)")?;
        assert_eq!(option.as_boolean(), Some(true));
        let max = scope.eval_code("root.getConfigInfo().getMaxValue(2)")?;
        assert_eq!(max.as_number(), Some(20.0));
        let title = scope.eval_code("root.getConfigInfo().getWindowTitle().length")?;
        assert_eq!(title.as_number(), Some(7.0), "the stored NUL stays in the text");
        let critical = scope.eval_code("root.getUserExtension().getCriticalFactor()")?;
        assert_eq!(critical.as_number(), Some(105.0));
        let option = scope.eval_code("root.getUserExtension().isUserOptionOn(0)")?;
        assert_eq!(option.as_boolean(), Some(true));
        Ok(())
    }

    #[test]
    fn core_root_input_and_window_skin_cover_05_5() -> Result<()> {
        for id in 0..=11 {
            assert_ne!(input_key_mask(id), 0, "InputType {id} must map to a host button");
        }
        assert_eq!(input_key_mask(12), 0);

        let mut host = Host { clock: 0 };
        let session = session([10, 20]);
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        js.set_dispatch(Box::new(RootSurface {
            session: Rc::clone(&session),
            client: ClientId(0),
        }));
        for member in host_api::ROOT_MEMBERS {
            js.register_root(member.name)?;
        }
        let draw = Rc::new(RefCell::new(crate::draw::DrawState::new([640, 480])));
        let _draw_scope = crate::draw::lend(Rc::clone(&draw));
        let mut scope = js.host(&mut host);

        scope.eval_code("root.changeScene(1)")?;
        assert_eq!(session.borrow().pending_scene_change, Some(1));
        assert!(scope.eval_code("root.changeScene(-99)").is_err());

        scope.eval_code("root.startBackgroundChange()")?;
        assert_eq!(
            scope.eval_code("root.isEventBackgroundVisible()")?.as_boolean(),
            Some(true)
        );
        scope.eval_code("root.resetVisualEventObject()")?;
        assert_eq!(
            scope.eval_code("root.isEventBackgroundVisible()")?.as_boolean(),
            Some(false)
        );

        let layout = scope.eval_code("root.getDefaultMessageLayout(0)")?;
        assert!(layout.as_object().is_some());
        assert!(scope.eval_code("root.getDefaultMessageLayout(99)").is_err());

        let gfx = scope.eval_code("root.queryGraphicsHandle()")?;
        assert!(gfx.as_object().is_some());
        assert_eq!(
            scope.eval_code("root.queryGraphicsHandle().isNullHandle()")?.as_boolean(),
            Some(true)
        );
        assert_eq!(
            scope.eval_code("root.queryGraphicsHandle('missing').isNullHandle()")?.as_boolean(),
            Some(true)
        );
        let cfg = scope.eval_code("root.queryCommand('config')")?;
        assert_eq!(
            cfg.as_string().map(|s| s.to_std_string_escaped()),
            Some("Config".to_string())
        );
        let screen = scope.eval_code("root.queryScreen('Config')")?;
        assert!(screen.as_object().is_some());

        scope.eval_code("root.drawMapAll(null)")?;
        scope.eval_code("root.resetGame()")?;
        assert!(session.borrow().pending_reset_game);
        assert_eq!(
            session.borrow().top().map(|s| s.scene_type),
            Some(scene::TITLE_SCENE)
        );

        let style = crate::draw::WindowSkinStyle::default();
        draw.borrow_mut().draw_window_frame(
            crysirror_core::state::Rect {
                x: 8,
                y: 8,
                width: 240,
                height: 96,
            },
            &style,
        )?;
        assert!(
            draw.borrow_mut()
                .draw_window_frame(
                    crysirror_core::state::Rect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 40,
                    },
                    &style,
                )
                .is_err()
        );

        session.borrow_mut().project_ui = Some(Ok(ProjectUi {
            ui_offset: 0,
            ui: vec![crate::project::UiRecord {
                id: 0,
                image: 0,
                graphics: 0x0001_0002,
                group: 3,
                display: "Cursor".to_string(),
                key: "cursor".to_string(),
            }],
            text_ui_offset: 0,
            text_ui: vec![crate::project::TextUiRecord {
                id: 0,
                font: 0,
                color: 0x0011_2233,
                image_group: 0,
                image: 5,
                option: 2,
                display: "Title".to_string(),
                key: "title_cmd".to_string(),
            }],
        }));
        assert_eq!(
            scope.eval_code("root.queryGraphicsHandle('cursor').getResourceId()")?.as_number(),
            Some(2.0)
        );
        assert_eq!(
            scope.eval_code("root.queryGraphicsHandle('cursor').getHandleType()")?.as_number(),
            Some(1.0)
        );
        assert!(scope.eval_code("root.queryTextUI('title_cmd').getUIImage()")?.is_null());

        let mut type0 = vec![Vec::new(); crate::project::GRAPHICS_LISTS];
        type0[2].push(crate::project::GraphicsRecord {
            id: 5,
            kind: 0,
            name: "title_skin".to_string(),
            category: 2,
        });
        session.borrow_mut().project_graphics = Some(Ok(ProjectGraphics {
            structure_offset: Some(0),
            type0,
            type1: vec![Vec::new(); crate::project::GRAPHICS_LISTS],
        }));
        assert_eq!(
            scope
                .eval_code("root.queryTextUI('title_cmd').getUIImage().getName()")?
                .as_string()
                .map(|s| s.to_std_string_escaped()),
            Some("title_skin".to_string())
        );
        scope.eval_code("root.queryTextUI('title_cmd').getUIImage().drawParts(0, 0, 0, 0, 32, 32)")?;
        Ok(())
    }

    /// The 06.11b fixture: distinct words so an answer proves its field, plus a
    /// stored title with the trailing NUL the retail loader keeps.
    fn fixture_project_config() -> ProjectConfig {
        let mut words = [0u32; crate::project::EXTENSION_WORD_COUNT];
        for (index, word) in words.iter_mut().enumerate() {
            *word = 100 + index as u32;
        }
        ProjectConfig {
            structure_offset: 0,
            window_title: "Window\0".to_string(),
            game_title: "Game".to_string(),
            staff_roll_string: String::new(),
            other_texts: [String::new(), String::new(), String::new()],
            game_options: [1, 0, 1, 0, 0, 1, 0, 1],
            max_values: [999999, 999999, 20, 8, 250, 200, 50],
            max_parameters: [9999, 999, 999, 999, 999, 999, 999, 999, 99, 99, 30],
            battle_values: [5, 1, 40, 20],
            resolution_index: 1,
            tail_words: [0; 5],
            user_extension: crate::project::UserExtension {
                voice_category_name: "Voice".to_string(),
                words,
            },
        }
    }
}

impl SrpgVm {
    fn observe_title_menu(&mut self) {
        let on_title = self
            .session
            .borrow()
            .top()
            .is_some_and(|scene| scene.scene_type == scene::TITLE_SCENE);
        if !on_title {
            self.session.borrow_mut().title_menu = None;
            return;
        }
        let Some(js) = self.js.as_mut() else {
            return;
        };
        match crate::script_js::title_menu(js) {
            Ok(menu) => self.session.borrow_mut().title_menu = menu,
            Err(error) => {
                log::debug!("srpgstudio: the title menu probe did not read: {error:#}");
            }
        }
    }
}
