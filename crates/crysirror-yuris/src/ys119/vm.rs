// SPDX-License-Identifier: MPL-2.0
//! Script interpreter and frame loop of the version-119 engine.
//!
//! One engine tick follows `sub_4665F4`: a held Ctrl skips waits and text;
//! the native UI (if any) runs; then the script runs unless a WAIT is
//! counting down, and the typewriter draws due glyphs. A script step
//! (`sub_428D6C`) executes until WAIT, a RETURNCODE that stops the text, a
//! WORD/VWORD while glyphs remain to be typed, or a command that hands
//! control to the native UI. Mouse click edges last for one tick.
use super::{
    Ys119Config,
    expr::{self, Store, System},
    gfx::{self, Grid, Layer, Picture},
    program::{self, Arg, Instr, Script, Value},
    text::{Queued, Text},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::image_processing::{ImageInput, ImageJob, ImageProcessState};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices, InputFrame, MediaPhase, MediaRequest, buttons,
    },
    state::ClientId,
};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

pub(super) mod op {
    pub const BGM: u8 = 0;
    pub const CG: u8 = 1;
    pub const CHANGE: u8 = 2;
    pub const COPY: u8 = 5;
    pub const DEL: u8 = 6;
    pub const ELSE: u8 = 7;
    pub const END: u8 = 8;
    pub const ENDIF: u8 = 9;
    pub const ENDSUB: u8 = 10;
    pub const FLOAT: u8 = 11;
    pub const FPS: u8 = 12;
    pub const GO: u8 = 18;
    pub const GOSUB: u8 = 20;
    pub const IF: u8 = 21;
    pub const INT: u8 = 22;
    pub const INPUT: u8 = 23;
    pub const LABEL: u8 = 24;
    pub const LET: u8 = 25;
    pub const LINT: u8 = 26;
    pub const MATH: u8 = 28;
    pub const MOUSE: u8 = 29;
    pub const MPEG: u8 = 31;
    pub const MPEGEND: u8 = 32;
    pub const RETURNCODE: u8 = 34;
    pub const SYSTEM: u8 = 38;
    pub const TEXT: u8 = 39;
    pub const WAIT: u8 = 42;
    pub const WORD: u8 = 43;
    pub const VWORD: u8 = 44;
    pub const ZZZ_KIDOKU: u8 = 45;
    pub const ZZZ_TITLE: u8 = 46;
    pub const ZZZ_MENU: u8 = 47;
    pub const ZZZ_SHIFT: u8 = 48;
    pub const ZZZ_MOUSOU: u8 = 49;
    pub const ZZZ_MOUSOU2: u8 = 50;
    pub const ZZZ_KAISOU: u8 = 51;
    pub const WAV: u8 = 52;
    pub const WAVSTOP: u8 = 53;
    pub const SELECT: u8 = 54;
    pub const POSITION_001: u8 = 55;
    pub const POSITION_005: u8 = 59;
}

/// The stock command order of this generation; `yscom.dat` must match it
/// because the engine dispatches on these numbers.
const COMMANDS: [&str; 60] = [
    "BGM", "CG", "CHANGE", "CHAR", "CLICKABLE", "COPY", "DEL", "ELSE", "END", "ENDIF", "ENDSUB", "FLOAT",
    "FPS", "FUNCTION", "G_FLOAT", "G_INT", "G_LINT", "G_STR", "GO", "GO_MINI", "GOSUB", "IF", "INT", "INPUT",
    "LABEL", "LET", "LINT", "MACRO", "MATH", "MOUSE", "MOVIE", "MPEG", "MPEGEND", "REM", "RETURNCODE", "RND",
    "STR", "SUB", "SYSTEM", "TEXT", "THREAD", "VER", "WAIT", "WORD", "VWORD", "ZZZ_KIDOKU", "ZZZ_TITLE",
    "ZZZ_MENU", "ZZZ_SHIFT", "ZZZ_MOUSOU", "ZZZ_MOUSOU2", "ZZZ_KAISOU", "WAV", "WAVSTOP", "SELECT",
    "POSITION_001", "POSITION_002", "POSITION_003", "POSITION_004", "POSITION_005",
];

pub(super) const BGM_CHANNEL: u32 = 0x7900;
pub(super) const WAV_CHANNEL: u32 = 0x7910;
const MOVIE_MEDIA: u32 = 0;
/// KAKU's 2×2 permutations (`byte_48CEA0`, filled at start-up). Entries
/// 16 and 17 repeat pixel 2 and drop pixel 3, as the release table does.
const KAKU_PERM: [[u8; 4]; 24] = [
    [0, 1, 2, 3], [0, 1, 3, 2], [0, 2, 1, 3], [0, 2, 3, 1], [0, 3, 1, 2], [0, 3, 2, 1],
    [1, 0, 2, 3], [1, 0, 3, 2], [1, 2, 0, 3], [1, 2, 3, 0], [1, 3, 0, 2], [1, 3, 2, 0],
    [2, 0, 1, 3], [2, 0, 3, 1], [2, 1, 0, 3], [2, 1, 3, 0], [2, 2, 0, 1], [2, 2, 1, 0],
    [3, 0, 1, 2], [3, 0, 2, 1], [3, 1, 0, 2], [3, 1, 2, 0], [3, 2, 0, 1], [3, 2, 1, 0],
];
const MOVIE_LAYER: u32 = 0x07A0_0000;
const DEPTH: usize = 256;
/// Resume points `dword_7505C4..DC`: POSITION_001 (0), POSITION_002 (1),
/// POSITION_004 (3), ZZZ_MOUSOU2 (5, resumed by POSITION_005), SELECT (6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Position {
    pub pc: u32,
    pub script: u32,
    pub ifs: usize,
    pub calls: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    pc: u32,
    script: u32,
    ifs: usize,
    label: u32,
}

/// Values of engine variables 1..999 for one tick.
#[derive(Clone, Copy, Default)]
struct Sys {
    held: u64,
    keys: bool,
    left: bool,
    right: bool,
    middle: bool,
    wheel: i8,
    movie: bool,
    /// `GetLocalTime` fields (year, month, day, weekday, hour, minute,
    /// second, ms): the latest host sample and the one taken at start-up.
    local: [i64; 8],
    boot: [i64; 8],
}
/// MSVCRT `printf("%f")`, including its non-finite spellings.
fn msvc_f(v: f64) -> String {
    if v.is_nan() {
        if v.is_sign_negative() { "-1.#IND00".into() } else { "1.#QNAN0".into() }
    } else if v.is_infinite() {
        if v < 0. { "-1.#INF00".into() } else { "1.#INF00".into() }
    } else {
        format!("{v:.6}")
    }
}
/// `_mbbtombc` of the bytes the two formats print (CP932 full-width
/// forms at U+FF01 + offset for these; other ASCII has its own table).
fn widen(c: char) -> char {
    match c {
        '0'..='9' | '-' | '.' | '#' | 'A'..='Z' => char::from_u32(0xFF01 + (c as u32 - 0x21)).unwrap(),
        c => c,
    }
}
fn civil_fields(t: &crysirror_core::service::CivilTime) -> [i64; 8] {
    let weekday = crysirror_core::service::civil_weekday(t.year, t.month, t.day).map_or(0, i64::from);
    [i64::from(t.year), i64::from(t.month), i64::from(t.day), weekday, i64::from(t.hour), i64::from(t.minute), i64::from(t.second), i64::from(t.millisecond)]
}
impl System for Sys {
    fn int(&self, id: u32) -> i64 {
        // Keys are read only while keyboard input is enabled.
        let key = |vk: u32| self.keys && buttons::windows_virtual_key(vk).is_some_and(|m| self.held & m != 0);
        i64::from(match id {
            3..=28 => key(id - 3 + 0x41),
            29..=38 => key(id - 29 + 0x30),
            39..=48 => key(id - 39 + 0x60),
            49..=72 => key(id - 49 + 0x70),
            73 => key(8),
            74 => key(9),
            75 => key(13),
            76 => key(32),
            77 => key(16),
            78 => key(17),
            79 => key(37),
            80 => key(39),
            81 => key(38),
            82 => key(40),
            83 => key(45),
            84 => key(46),
            85 => key(47),
            86 => key(145),
            87 => key(144),
            88 => self.left,
            89 => self.right,
            90 => self.middle,
            91 => self.wheel == 1,
            92 => self.wheel == -1,
            93 => self.movie,
            _ => false,
        })
    }
    /// Variable 0 (reader `sub_42F458`): fields 0–7 read the local time,
    /// 8–15 the start-up sample (`sub_466464`); other offsets read −1.
    fn clock(&self, field: i64) -> i64 {
        match field {
            0..=7 => self.local[field as usize],
            8..=15 => self.boot[field as usize - 8],
            _ => -1,
        }
    }
}

pub(super) struct Machine {
    pub ui: super::native::Ui,
    pub id: ClientId,
    pub config: Ys119Config,
    commands: Vec<String>,
    pub project: program::Project,
    scripts: BTreeMap<u32, Arc<Script>>,
    pub store: Store,
    pc: u32,
    script: u32,
    ifs: Vec<u32>,
    calls: Vec<Frame>,
    /// `dword_481D4C`: text line within the current label, for kidoku.
    label: u32,
    pub positions: [Position; 7],
    /// `dword_574794`: the text line counter at the last line-end call.
    pub line_mark: u32,
    /// `dword_574758`: the slot POSITION_003 restores.
    pub load_slot: u32,
    wait_frames: i64,
    wait_ms: i64,
    wait_start: u64,
    pub grid: Grid,
    pub text: Text,
    /// Active text layer (`word_73C56C/70`); (0, 0) before any TEXT ACT.
    pub text_layer: (u16, u16),
    /// Per-glyph wait in ms (`dword_487374`).
    pub char_wait: i32,
    /// Text pen origin (`dword_4873F0`, `dword_481D2C`).
    pub margin: (i32, i32),
    /// `byte_4873A0`: a RETURNCODE stopped text this tick.
    pub text_stop: bool,
    /// `byte_48736C`: show the remaining queued glyphs at once.
    pub text_instant: bool,
    /// `byte_4873EC`: skip key held this tick.
    skip: bool,
    word_pending: bool,
    /// `byte_750580`: WORD waits until its glyphs are typed (AUTOCLICK 0).
    word_wait: bool,
    line_return: bool,
    line_page: bool,
    line_gosub: Option<(u32, u32)>,
    /// Per-script kidoku bits of 8192 text lines each (`save/pk.dat`).
    pub kidoku: BTreeMap<u32, Vec<u8>>,
    /// `dword_4873E4`: the line just shown had been read before.
    pub read_before: bool,
    /// The engine's backlog ring.
    pub backlog: super::backlog::Ring,
    pub redraw: bool,
    pub fps: i32,
    /// `dword_7D9F08` native UI mode and `dword_7505B4` its state.
    pub native: i32,
    pub native_state: i32,
    pub halted: bool,
    pub keyboard: bool,
    mouse: bool,
    sys: Sys,
    civil: Option<Box<dyn crysirror_core::service::CivilTimeQuery>>,
    civil_ready: bool,
    civil_unavailable: bool,
    pub pointer: (i32, i32),
    /// `yu-ris.dat` options (`dword_67B4B8..`): music volume, voice/effect
    /// volume, text speed (1..5), animation speed (1..3, `@01007`), face,
    /// window, right click (1 hides the window, 2 opens the menu), skip scope.
    pub options: [i32; 8],
    /// The raw `yu-ris.dat` block, rewritten with the options.
    pub config_block: Vec<u8>,
    /// The message face alias and its bold weight (option 5).
    pub face: (String, bool),
    /// The BGM player volume (`SetVolume`), kept across tracks.
    pub bgm_gain: f32,
    /// `byte_7D9F00..05` virtual pad (right, left, down, up, decide, cancel)
    /// and its release latches (`byte_4872E4..D0`).
    pub pad: [bool; 6],
    pub pad_latch: [bool; 6],
    pub now: u64,
    tick_ms: u64,
    pub bgm: Option<String>,
    pub bgm_playing: bool,
    pub bgm_loop: bool,
    movie: u8,
    /// MSVCRT `rand()` state; the engine seeds it from the clock at start.
    seed: u32,
    /// A CG effect job: the slot whose bitmap it replaces. The script
    /// waits for it, as the engine edits bitmaps in place.
    bitmap: Option<((u16, u16), ImageJob)>,
    bitmap_serial: u32,
    generated: Vec<String>,
    /// Audio preparations awaiting publication, with requests to submit
    /// once the voice exists (a fade-in's gain ramp).
    audio: Vec<(u64, Vec<AudioRequest>)>,
    movie_path: Option<String>,
    pub movie_status: String,
    movie_shown: bool,
    assets: BTreeMap<String, Vec<String>>,
    last_input: u64,
}

fn latin(s: &[u8]) -> String {
    let (t, _, _) = encoding_rs::SHIFT_JIS.decode(s);
    t.into_owned()
}

impl Machine {
    pub fn new(id: ClientId, config: Ys119Config) -> Self {
        Self {
            ui: Default::default(),
            id,
            config,
            commands: vec![],
            project: program::Project { count: 0, entry: 0, global: 0 },
            scripts: BTreeMap::new(),
            store: Store::default(),
            pc: 0,
            script: 0,
            ifs: vec![],
            calls: vec![],
            label: 1,
            positions: [Position::default(); 7],
            line_mark: 0,
            load_slot: 0,
            wait_frames: 0,
            wait_ms: 0,
            wait_start: 0,
            grid: Grid::default(),
            text: Text::default(),
            text_layer: (0, 0),
            char_wait: 0,
            margin: (0, 352),
            text_stop: false,
            text_instant: false,
            skip: false,
            word_pending: false,
            word_wait: false,
            line_return: false,
            line_page: false,
            line_gosub: None,
            kidoku: BTreeMap::new(),
            read_before: false,
            backlog: Default::default(),
            redraw: true,
            fps: 60,
            native: 0,
            native_state: 0,
            halted: false,
            keyboard: false,
            mouse: false,
            sys: Sys::default(),
            civil: None,
            civil_ready: false,
            civil_unavailable: false,
            pointer: (0, 0),
            options: [1; 8],
            config_block: Vec::new(),
            face: ("default".into(), false),
            bgm_gain: 1.0,
            pad: [false; 6],
            pad_latch: [false; 6],
            now: 0,
            tick_ms: 0,
            bgm: None,
            bgm_playing: false,
            bgm_loop: false,
            movie: 0,
            seed: 0,
            bitmap: None,
            bitmap_serial: 0,
            generated: Vec::new(),
            audio: Vec::new(),
            movie_path: None,
            movie_status: String::new(),
            movie_shown: false,
            assets: BTreeMap::new(),
            last_input: 0,
        }
    }

    /// Case-insensitive lookup of a Windows-style path among the mounted
    /// assets; the original reads loose files before `pac/update1.ypf` and
    /// the named package, which the launcher's mount order reproduces.
    pub fn resolve(&mut self, host: &mut dyn HostServices, name: &str) -> Result<String> {
        let wanted = name.replace('\\', "/");
        let storage = host.storage(self.id)?;
        let mut dir = String::new();
        for (i, part) in wanted.split('/').filter(|p| !p.is_empty()).enumerate() {
            if !self.assets.contains_key(&dir) {
                let mut names = storage.list(Mount::Asset, &dir).unwrap_or_default();
                names.sort();
                self.assets.insert(dir.clone(), names);
            }
            let found = self.assets[&dir]
                .iter()
                .find(|n| n.trim_end_matches('/').eq_ignore_ascii_case(part))
                .map(|n| n.trim_end_matches('/').to_owned())
                .with_context(|| format!("YSTB 119 asset {name} not found"))?;
            if i > 0 || !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(&found);
        }
        Ok(dir)
    }
    fn read(&mut self, host: &mut dyn HostServices, name: &str) -> Result<Vec<u8>> {
        let path = self.resolve(host, name)?;
        Ok(host.storage(self.id)?.read(&VfsPath::new(Mount::Asset, &path)?)?)
    }

    pub fn boot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let commands = program::commands(&self.read(host, "ysbin/yscom.dat")?)?;
        ensure!(
            commands.len() == COMMANDS.len() && commands.iter().zip(COMMANDS).all(|((n, _), c)| n == c),
            "yscom.dat does not match the version-119 command order"
        );
        self.commands = commands.into_iter().map(|(n, _)| n).collect();
        self.project = program::project(&self.read(host, "ysbin/yst.dat")?)?;
        let globals = program::globals(&self.read(host, "ysbin/ysh.dat")?)?;
        self.store.load(&globals)?;
        self.load_system(host)?;
        // The engine's text speed: 60 ms per glyph at speed 1 to 0 at 5.
        let speed = self.options[2];
        self.char_wait = 8 * (-2 * speed + 10) - (5 - speed);
        self.script = self.project.entry;
        self.load_script(host, self.script)?;
        self.pc = 0;
        self.now = host.now_ms();
        self.seed = (self.now / 1000) as u32;
        Ok(())
    }
    fn rand(&mut self) -> i32 {
        self.seed = self.seed.wrapping_mul(214_013).wrapping_add(2_531_011);
        ((self.seed >> 16) & 0x7FFF) as i32
    }
    fn load_script(&mut self, host: &mut dyn HostServices, n: u32) -> Result<()> {
        ensure!(n < self.project.count.max(1) + 1 && n < program::SCRIPTS, "YSTB 119 script {n} out of range");
        if !self.scripts.contains_key(&n) {
            let s = program::script(&self.read(host, &format!("ysbin/yst{n:05}.dat"))?)
                .with_context(|| format!("ysbin/yst{n:05}.dat"))?;
            self.scripts.insert(n, Arc::new(s));
        }
        Ok(())
    }
    fn current(&self) -> Result<Arc<Script>> {
        self.scripts.get(&self.script).cloned().context("YSTB 119 current script not loaded")
    }
    fn jump(&mut self, host: &mut dyn HostServices, script: u32, pc: u32) -> Result<()> {
        self.load_script(host, script)?;
        self.script = script;
        self.pc = pc;
        Ok(())
    }

    pub fn location(&self) -> String {
        let name = self
            .current()
            .ok()
            .and_then(|s| s.instr(self.pc).ok())
            .and_then(|i| self.commands.get(usize::from(i.op)).cloned())
            .unwrap_or_default();
        format!("yst{:05}.dat:{:#x} {name}", self.script, self.pc)
    }

    fn int(&self, s: &Script, a: &Arg) -> Result<i64> {
        expr::int(s.text(a)?, a.kind, &self.store, &self.sys)
    }
    fn float(&self, s: &Script, a: &Arg) -> Result<f64> {
        expr::float(s.text(a)?, a.kind, &self.store, &self.sys)
    }
    fn text_of(s: &Script, a: &Arg) -> Result<String> {
        Ok(latin(s.text(a)?))
    }

    /// Input for the next tick. Click edges are latched until consumed.
    pub fn observe(&mut self, input: InputFrame) {
        self.sys.held = input.buttons_down;
        self.sys.keys = self.keyboard;
        if self.mouse {
            let p = input.buttons_pressed;
            self.sys.left |= p & buttons::MOUSE_LEFT != 0;
            self.sys.right |= p & buttons::MOUSE_RIGHT != 0;
            self.sys.middle |= p & buttons::MOUSE_MIDDLE != 0;
            if p & buttons::WHEEL_UP != 0 {
                self.sys.wheel = 1;
            } else if p & buttons::WHEEL_DOWN != 0 {
                self.sys.wheel = -1;
            }
            self.pointer = (input.pointer_x, input.pointer_y);
        }
        if input.buttons_pressed != 0 {
            self.last_input = self.now;
        }
    }
    /// `sub_466EB8`: the keyboard/wheel virtual pad of this tick.
    fn sample_pad(&mut self) {
        let k = |vk: u32| self.held(buttons::windows_virtual_key(vk).unwrap_or(0));
        self.pad = [
            k(39) || k(102),
            k(37) || k(100),
            k(40) || k(98),
            k(38) || k(104),
            k(13) || (self.keyboard && (self.sys.wheel == -1 || self.sys.middle)),
            k(32),
        ];
        for i in 0..6 {
            if !self.pad[i] {
                self.pad_latch[i] = false;
            }
        }
    }
    /// A pad button pressed since its last release, latching it.
    pub fn pad_edge(&mut self, i: usize) -> bool {
        if self.pad[i] && !self.pad_latch[i] {
            self.pad_latch[i] = true;
            return true;
        }
        false
    }
    /// Start a voice; `then` is submitted after it is published.
    pub fn play(&mut self, host: &mut dyn HostServices, request: AudioRequest, then: Vec<AudioRequest>) -> Result<()> {
        ensure!(self.audio.len() < 64, "YSTB 119 audio preparation backlog");
        let ticket = host.begin_audio(self.id, request)?;
        self.audio.push((ticket, then));
        Ok(())
    }
    fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut i = 0;
        while i < self.audio.len() {
            let p = host.audio_preparation(self.id, self.audio[i].0)?;
            match p.phase {
                AudioPreparePhase::Pending => i += 1,
                AudioPreparePhase::Failed => {
                    let (ticket, _) = self.audio.remove(i);
                    host.release_audio(self.id, ticket)?;
                    bail!("YSTB 119 audio preparation failed: {:?}", p.error);
                }
                AudioPreparePhase::Ready => {
                    let (ticket, then) = self.audio.remove(i);
                    host.release_audio(self.id, ticket)?;
                    for r in then {
                        host.submit_audio(self.id, r)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub fn set_global(&mut self, id: u32, v: i32) -> Result<()> {
        self.store.assign(id, &[], 0, i64::from(v), 0.0)
    }
    /// Reset the text queue and the active text layer (TEXT PAGE).
    pub fn reset_text(&mut self) {
        let margin = self.margin;
        if let Ok(l) = self.grid.get_mut(self.text_layer) {
            self.text.clear(l, margin);
        }
        self.line_return = false;
        self.line_page = false;
        self.text.last_ms = 0;
        self.text_instant = false;
        self.word_wait = false;
        self.redraw = true;
    }
    /// The wheel this tick: 1 up, -1 down (only while the mouse is on).
    pub fn wheel(&self) -> i8 {
        self.sys.wheel
    }
    pub fn wheel_up(&self) -> bool {
        self.sys.wheel == 1
    }
    pub fn clicked(&self) -> (bool, bool) {
        (self.sys.left, self.sys.right)
    }
    pub fn consume_clicks(&mut self) {
        self.sys.left = false;
        self.sys.right = false;
    }
    pub fn held(&self, mask: u64) -> bool {
        self.keyboard && self.sys.held & mask != 0
    }

    /// Engine ticks due for the elapsed host time at the script's FPS.
    pub fn due_ticks(&mut self, now: u64) -> u32 {
        let period = 1000 / self.fps.clamp(1, 256) as u64;
        if self.tick_ms == 0 {
            self.tick_ms = now;
            return 1;
        }
        let n = (now.saturating_sub(self.tick_ms) / period.max(1)).min(4);
        self.tick_ms += n * period;
        if now.saturating_sub(self.tick_ms) > 250 {
            self.tick_ms = now;
        }
        n as u32
    }

    /// One engine frame (`sub_4665F4`), without the native UI part.
    pub fn tick(&mut self, host: &mut dyn HostServices, now: u64) -> Result<()> {
        self.now = now;
        // Local time: the first sample is also the start-up time; scripts
        // start once it exists. Later samples refresh once per tick.
        if self.civil.is_none() && !self.civil_unavailable {
            match host.begin_civil_time(self.id) {
                Ok(job) => self.civil = Some(job),
                // A host without local time reads −1 like an invalid field.
                Err(crysirror_core::Error::Unsupported(what)) => {
                    eprintln!("YSTB 119 clock variable unavailable: {what}");
                    self.civil_unavailable = true;
                    self.civil_ready = true;
                    self.sys.local = [-1; 8];
                    self.sys.boot = [-1; 8];
                }
                Err(e) => return Err(e.into()),
            }
        }
        let state = match &mut self.civil {
            Some(job) => job.poll()?,
            None => crysirror_core::service::CivilTimeState::Pending,
        };
        match state {
            crysirror_core::service::CivilTimeState::Pending => {}
            crysirror_core::service::CivilTimeState::Ready(t) => {
                ensure!(t.client == self.id, "foreign YSTB 119 local time");
                self.sys.local = civil_fields(&t);
                if !self.civil_ready {
                    self.sys.boot = self.sys.local;
                    self.civil_ready = true;
                }
                self.civil = None;
            }
            crysirror_core::service::CivilTimeState::Failed(e) => bail!("YSTB 119 local time: {e}"),
        }
        if !self.civil_ready {
            return Ok(());
        }
        self.poll_audio(host)?;
        self.poll_bitmap(host)?;
        self.movie_poll(host)?;
        self.sample_pad();
        // Skip mode (@01017): text is shown at once; any click, decide or
        // cancel ends it and hides the skip lamp (140,40).
        if self.store.int(1017, &[]).unwrap_or(0) == 1 {
            self.skip = true;
            let (l, r) = (self.sys.left, self.sys.right);
            let cancel = l || (!self.pad_latch[5] && self.pad[5]);
            let decide = r || (!self.pad_latch[4] && self.pad[4]);
            if cancel || decide {
                if cancel && self.pad[5] {
                    self.pad_latch[5] = true;
                }
                if decide && self.pad[4] {
                    self.pad_latch[4] = true;
                }
                self.consume_clicks();
                if let Some(l) = self.grid.layers.get_mut(&(140, 40)) {
                    l.alpha = 0;
                }
                self.store.assign(1017, &[], 0, 0, 0.0)?;
                self.redraw = true;
            }
        }
        if self.held(buttons::CTRL) {
            self.wait_ms = 0;
            self.wait_start = 0;
            self.consume_clicks();
            self.text_stop = false;
            self.skip = true;
        }
        if self.native == 1 {
            self.step(host)?;
        } else if self.native == 0 {
            if self.wait_frames > 0 || self.wait_ms > 0 {
                if self.wait_frames > 0 {
                    self.wait_frames -= 1;
                }
                if self.wait_ms > 0 {
                    if self.wait_start == 0 {
                        self.wait_start = now;
                    }
                    if self.wait_start + self.wait_ms as u64 <= now {
                        self.wait_ms = 0;
                        self.wait_start = 0;
                    }
                }
            } else {
                self.step(host)?;
            }
        }
        self.typewriter();
        if self.native != 0 || !self.skip {
            self.skip = false;
        }
        self.skip = false;
        self.sys.middle = false;
        self.sys.wheel = 0;
        Ok(())
    }
    /// Clear the message layer and type the whole queue again at once, as
    /// the option screen does after a face or animation change.
    pub fn retype_message(&mut self) {
        let margin = self.margin;
        if let Ok(l) = self.grid.get_mut(self.text_layer) {
            l.glyphs.clear();
            l.pen = margin;
            self.text.read = 0;
            self.text.tick(l, self.now, true, margin.0);
            self.redraw = true;
        }
    }
    fn typewriter(&mut self) {
        let instant = self.skip || self.text_instant;
        let margin = self.margin.0;
        if let Ok(l) = self.grid.get_mut(self.text_layer) {
            // Line breaks count into the backlog slot being written; a new
            // queue restarts that count (`sub_429910`).
            let slot = self.backlog.write;
            let base = if self.text.read == 0 {
                self.backlog.wraps[slot] = 0;
                0
            } else {
                self.text.lines
            };
            if self.text.tick(l, self.now, instant, margin) {
                self.redraw = true;
            }
            let added = self.text.lines.saturating_sub(base) as u8;
            self.backlog.wraps[slot] = self.backlog.wraps[slot].wrapping_add(added);
        }
    }

    /// A script step (`sub_428D6C`).
    pub fn step(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if std::mem::take(&mut self.line_return) {
            self.queue_return()?;
        }
        if std::mem::take(&mut self.line_page) {
            self.clear_page()?;
        }
        let mut budget = 200_000u32;
        loop {
            if self.halted || self.bitmap.is_some() || (self.word_wait && self.text.pending()) {
                break;
            }
            budget -= 1;
            ensure!(budget > 0, "YSTB 119 script did not yield at {}", self.location());
            let s = self.current()?;
            let i = s.instr(self.pc)?;
            let code = i.op;
            self.execute(host, &s, &i).with_context(|| self.location())?;
            match code {
                op::TEXT if self.text_stop => break,
                op::RETURNCODE => {
                    self.redraw = true;
                    if self.text_stop || self.line_return || self.line_page {
                        break;
                    }
                }
                op::WAIT => break,
                op::WORD | op::VWORD if self.word_wait => {
                    self.text.last_ms = 0;
                    break;
                }
                op::ZZZ_SHIFT | op::ZZZ_MOUSOU | op::ZZZ_MOUSOU2 | op::ZZZ_KAISOU | op::SELECT => break,
                c if c == op::POSITION_001 + 2 || c == op::POSITION_005 => break,
                _ => {}
            }
        }
        self.consume_clicks();
        Ok(())
    }

    fn queue_return(&mut self) -> Result<()> {
        let l = self.grid.get(self.text_layer)?;
        self.text.queue.push(Queued { kind: 9, ch: '\n', color: l.color, w: l.cell.0, h: l.cell.1, wait: 0 });
        Ok(())
    }
    fn clear_page(&mut self) -> Result<()> {
        let margin = self.margin;
        let l = self.grid.get_mut(self.text_layer)?;
        self.text.clear(l, margin);
        self.redraw = true;
        Ok(())
    }

    fn args(i: &Instr) -> BTreeMap<u32, (Arg, [u8; 16])> {
        i.args.iter().map(|(a, raw)| (a.attr, (*a, *raw))).collect()
    }

    fn execute(&mut self, host: &mut dyn HostServices, s: &Script, i: &Instr) -> Result<()> {
        let next = i.next;
        match i.op {
            op::BGM => {
                self.bgm(host, s, i)?;
                self.pc = next;
            }
            op::CG => {
                self.cg(host, s, i)?;
                self.pc = next;
            }
            op::CHANGE | op::COPY => {
                let a = Self::args(i);
                let val = |k: u32, d: i64| a.get(&k).map_or(Ok(d), |(x, _)| self.int(s, x));
                let (ano, ano2, bno, bno2) = (val(0, 0)?, val(1, 1)?, val(2, 0)?, val(3, 1)?);
                if i.op == op::CHANGE {
                    if [ano, ano2, bno, bno2].contains(&0) {
                        self.pc = next;
                        return Ok(());
                    }
                    let (x, y) = (gfx::slot(ano, ano2)?, gfx::slot(bno, bno2)?);
                    let (lx, ly) = (self.grid.layers.remove(&x), self.grid.layers.remove(&y));
                    if let Some(l) = lx {
                        self.grid.insert(y, l)?;
                    }
                    if let Some(l) = ly {
                        self.grid.insert(x, l)?;
                    }
                } else {
                    let (from, to) = (gfx::slot(ano, ano2)?, gfx::slot(bno, bno2)?);
                    let src = self.grid.get(from)?.clone();
                    ensure!(
                        !matches!(src.picture, Picture::Black) || src.kind != 0 || src.w > 0,
                        "YSTB 119 COPY of an empty layer"
                    );
                    let mut dst = self.grid.layers.get(&to).cloned().unwrap_or_else(|| {
                        let mut l = Layer::new(Picture::Black, [0, 0]);
                        l.cell = (24, 24);
                        l
                    });
                    // `sub_42E424`: bitmap and composition fields, not text state.
                    dst.picture = src.picture.clone();
                    dst.glyphs = src.glyphs.clone();
                    dst.visible = src.visible;
                    (dst.w, dst.h, dst.x, dst.y) = (src.w, src.h, src.x, src.y);
                    (dst.mask, dst.alpha, dst.t, dst.rule, dst.ta) = (src.mask, src.alpha, src.t, src.rule, src.ta);
                    (dst.mode, dst.kind) = (src.mode, src.kind);
                    self.grid.insert(to, dst)?;
                }
                self.redraw = true;
                self.pc = next;
            }
            op::DEL => {
                let a = Self::args(i);
                let val = |k: u32, d: i64| a.get(&k).map_or(Ok(d), |(x, _)| self.int(s, x));
                let (mode, no, no2) = (val(0, 0)?, val(1, 0)?, val(2, 1)?);
                ensure!(mode <= 1, "YSTB 119 DEL MODE {mode}");
                if mode == 0 && self.grid.layers.remove(&gfx::slot(no, no2)?).is_some() {
                    self.redraw = true;
                }
                self.pc = next;
            }
            op::ELSE => {
                // Reached at the end of a taken branch: leave the IF.
                self.pc = self.ifs.pop().context("YSTB 119 ELSE without IF")?;
            }
            op::END => {
                self.halted = true;
                self.pc = next;
            }
            op::ENDIF => {
                self.ifs.pop().context("YSTB 119 ENDIF without IF")?;
                self.pc = next;
            }
            op::ENDSUB => {
                let f = self.calls.pop().context("YSTB 119 ENDSUB without GOSUB")?;
                self.jump(host, f.script, f.pc)?;
                self.ifs.truncate(f.ifs);
                self.label = f.label;
            }
            op::INT | op::FLOAT | op::LINT => {
                let kind = match i.op {
                    op::INT => 0,
                    op::FLOAT => 1,
                    _ => 2,
                };
                let (t, _) = i.args.first().context("YSTB 119 declaration target")?;
                let (id, dims) = expr::target(s.text(t)?, &self.store, &self.sys)?;
                let dims = dims
                    .into_iter()
                    .map(|d| u32::try_from(d).ok().filter(|&d| d > 0).context("YSTB 119 extent"))
                    .collect::<Result<Vec<_>>>()?;
                let value = match i.args.get(1) {
                    Some((v, _)) if kind == 1 => Value::Float(self.float(s, v)?),
                    Some((v, _)) => Value::Int(self.int(s, v)?),
                    None => Value::Int(0),
                };
                self.store.declare(id, kind, &dims, value)?;
                self.pc = next;
            }
            op::FPS => {
                let a = Self::args(i);
                if let Some((x, _)) = a.get(&0) {
                    let v = self.int(s, x)?;
                    ensure!((0..=256).contains(&v), "YSTB 119 FPS {v}");
                    self.fps = clamp_op(self.fps, x.op, v as i32, 0, 256);
                    self.tick_ms = 0;
                }
                self.pc = next;
            }
            op::GO => {
                let (a, raw) = i.args.get(1).context("YSTB 119 GO target")?;
                ensure!(i.args[0].0.attr == 0, "YSTB 119 GO with an unexpected label argument");
                let (script, pc, depth) = a.target(raw);
                self.jump(host, script, pc)?;
                let base = self.calls.last().map_or(0, |f| f.ifs);
                let depth = base + depth as usize;
                ensure!(depth < DEPTH, "YSTB 119 IF nesting overflow");
                self.ifs.resize(depth, 0);
            }
            op::GOSUB => {
                let (a, raw) = i.args.get(1).context("YSTB 119 GOSUB target")?;
                ensure!(i.args[0].0.attr == 0, "YSTB 119 GOSUB with an unexpected label argument");
                let (script, pc, _) = a.target(raw);
                ensure!(self.calls.len() + 1 < DEPTH, "YSTB 119 GOSUB nesting overflow");
                self.calls.push(Frame { pc: next, script: self.script, ifs: self.ifs.len(), label: self.label });
                self.label = 1;
                self.jump(host, script, pc)?;
            }
            op::IF => self.branch(s, i)?,
            op::INPUT => {
                let a = Self::args(i);
                if let Some((x, _)) = a.get(&0) {
                    self.keyboard = self.int(s, x)? != 0;
                }
                if let Some((x, _)) = a.get(&2) {
                    self.mouse = self.int(s, x)? != 0;
                }
                self.pc = next;
            }
            op::LABEL => {
                self.label = i.args.first().map_or(1, |(a, _)| a.size);
                self.pc = next;
            }
            op::LET => {
                let ((t, _), (v, _)) = (
                    i.args.first().context("YSTB 119 LET target")?,
                    i.args.get(1).context("YSTB 119 LET value")?,
                );
                let (id, index) = expr::target(s.text(t)?, &self.store, &self.sys)?;
                ensure!(
                    index.is_empty() || index.len() == self.store.dims(id)?.len(),
                    "YSTB 119 LET index count for @{id:05}"
                );
                let (int, float) = if self.store.kind(id)? == 1 {
                    (0, self.float(s, v)?)
                } else {
                    (self.int(s, v)?, 0.0)
                };
                self.store.assign(id, &index, t.attr, int, float)?;
                self.pc = next;
            }
            op::MOUSE => {
                // Cursor visibility and autohide are host policy.
                self.pc = next;
            }
            op::MPEG => {
                self.pc = next;
                self.movie_start(host)?;
            }
            op::MPEGEND => {
                self.pc = next;
                self.movie_stop(host)?;
            }
            op::RETURNCODE => {
                self.pc = next;
                self.returncode(host)?;
            }
            op::SYSTEM => {
                // CAPTION retitles the host window; SCREENMODE and LAYERMAX
                // belong to the host. Validate the values only.
                for (a, _) in &i.args {
                    self.int(s, a).ok();
                }
                self.pc = next;
            }
            op::TEXT => {
                self.text_command(s, i)?;
                self.pc = next;
            }
            op::WAIT => {
                let a = Self::args(i);
                if let Some((x, _)) = a.get(&0) {
                    let v = self.int(s, x)?;
                    ensure!(v > 0, "YSTB 119 WAIT FRAME {v}");
                    self.wait_frames = v - 1;
                }
                if let Some((x, _)) = a.get(&1) {
                    let v = self.int(s, x)?;
                    ensure!(v > 0, "YSTB 119 WAIT TIME {v}");
                    self.wait_ms = v;
                }
                self.pc = next;
            }
            op::WORD => {
                self.pc = next;
                for (a, _) in &i.args {
                    self.word(&latin(s.text(a)?))?;
                }
            }
            // `sub_43C448`: the first value printed with `%I64d` (integer
            // kind) or `%f`, each byte widened by `_mbbtombc`.
            op::VWORD => {
                self.pc = next;
                let (a, _) = i.args.first().context("YSTB 119 VWORD without a value")?;
                let text = if a.kind == 0 { self.int(s, a)?.to_string() } else { msvc_f(self.float(s, a)?) };
                self.word(&text.chars().map(widen).collect::<String>())?;
            }
            op::POSITION_001..=op::POSITION_005 => {
                self.pc = next;
                match i.op - op::POSITION_001 {
                    0 => self.positions[0] = self.position(),
                    1 => self.positions[1] = self.position(),
                    2 => self.load_position(host)?,
                    3 => self.positions[3] = self.position(),
                    _ => self.resume(host, self.positions[5])?,
                }
            }
            op::ZZZ_TITLE => {
                self.pc = next;
                self.consume_clicks();
                self.native = 1;
                self.native_state = 0;
            }
            op::ZZZ_SHIFT => {
                self.pc = next;
                self.consume_clicks();
                self.native = 11;
                self.native_state = 0;
            }
            op::ZZZ_MOUSOU | op::ZZZ_KAISOU => {
                self.pc = next;
                self.consume_clicks();
                self.native = if i.op == op::ZZZ_MOUSOU { 15 } else { 14 };
                self.native_state = 1000;
            }
            op::ZZZ_MOUSOU2 => {
                self.pc = next;
                self.positions[5] = self.position();
                self.consume_clicks();
                self.native = 15;
                self.native_state = 2000;
            }
            op::SELECT => {
                // `sub_43E920`: remember the resume point, then let the
                // native choice screen (mode 5) run.
                self.positions[6] = self.position();
                let mut id = 0;
                let mut count = 0;
                let mut texts = vec![String::new(); 6];
                for (a, _) in &i.args {
                    match a.attr {
                        0 => {
                            id = self.int(s, a)?;
                            ensure!(id <= 16, "YSTB 119 SELECT ID {id}");
                        }
                        1 => {
                            count = self.int(s, a)?;
                            ensure!((1..=6).contains(&count), "YSTB 119 SELECT NUM {count}");
                        }
                        k @ 2..=7 => {
                            let t = s.text(a)?;
                            ensure!(t.len() <= 28, "YSTB 119 SELECT choice too long");
                            texts[k as usize - 2] = latin(t);
                        }
                        _ => {}
                    }
                }
                self.pc = next;
                self.ui.choice = super::native::Choice { id: id as i32, count: count as i32, texts, picked: 0 };
                self.native = 5;
                self.native_state = 0;
                self.set_global(1040, 1)?;
            }
            op::MATH => {
                self.math(s, i)?;
                self.pc = next;
            }
            op::ZZZ_MENU => {
                self.pc = next;
                self.zzz_menu(host)?;
            }
            op::ZZZ_KIDOKU => {
                self.pc = next;
                let bits = self.kidoku.entry(self.script).or_insert_with(|| vec![0; 0x400]);
                let n = self.label as usize;
                ensure!(n < 0x2000, "YSTB 119 kidoku line overflow");
                bits[n / 8] |= 1 << (n % 8);
                self.label += 1;
            }
            op::WAV | op::WAVSTOP => {
                self.wav(host, s, i)?;
                self.pc = next;
            }
            other => {
                let name = self.commands.get(usize::from(other)).map_or("?", String::as_str);
                bail!("YSTB 119 command {name} is not implemented yet");
            }
        }
        Ok(())
    }

    pub fn position(&self) -> Position {
        Position { pc: self.pc, script: self.script, ifs: self.ifs.len(), calls: self.calls.len() }
    }
    /// POSITION_005 and the native UIs: return to a saved point, dropping
    /// IF and GOSUB frames above it.
    pub fn resume(&mut self, host: &mut dyn HostServices, p: Position) -> Result<()> {
        self.jump(host, p.script, p.pc)?;
        self.ifs.truncate(p.ifs);
        self.ifs.resize(p.ifs, 0);
        self.calls.truncate(p.calls);
        Ok(())
    }

    fn branch(&mut self, s: &Script, i: &Instr) -> Result<()> {
        ensure!(i.args.len() == 4, "YSTB 119 IF argument count");
        let (l, r, e, f) = (&i.args[0].0, &i.args[1].0, &i.args[2].0, &i.args[3].0);
        ensure!(self.ifs.len() + 1 < DEPTH, "YSTB 119 IF nesting overflow");
        self.ifs.push(f.size);
        let cmp = l.attr;
        let truth = if l.kind == 0 {
            let (a, b) = (self.int(s, l)?, self.int(s, r)?);
            compare(cmp, a.cmp(&b))?
        } else {
            let (a, b) = (self.float(s, l)?, self.float(s, r)?);
            match a.partial_cmp(&b) {
                Some(o) => compare(cmp, o)?,
                // NaN: every comparison but != is false.
                None => cmp == 9,
            }
        };
        if truth {
            self.pc = i.next;
        } else if e.size != 0 {
            self.pc = e.size;
        } else {
            self.pc = f.size;
            self.ifs.pop();
        }
        Ok(())
    }

    fn cg(&mut self, host: &mut dyn HostServices, s: &Script, i: &Instr) -> Result<()> {
        let a = Self::args(i);
        let mut effects = Vec::new();
        let mut file = None;
        let mut vals = BTreeMap::new();
        for (x, _) in &i.args {
            let k = x.attr;
            match k {
                2 => file = Some(Self::text_of(s, x)?),
                // Effect attributes 15..29 append to the layer's bitmap edits.
                15..=29 => {
                    let v = self.int(s, x)?;
                    let code = [2, 3, 4, 5, 6, 7, 8, 10, 9, 11, 12, 13, 14, 15, 16][(k - 15) as usize];
                    let limit = match code {
                        3 => 0xFF_FFFF,
                        6 => 360,
                        7 | 8 | 16 => 1,
                        9 | 10 => 128,
                        _ => 256,
                    };
                    ensure!((0..=limit).contains(&v), "YSTB 119 CG effect value {v}");
                    effects.push((code, v as i32));
                }
                _ => {
                    let v = self.int(s, x)?;
                    let ok = match k {
                        0 | 1 | 4 | 5 => (1..=256).contains(&v),
                        3 => v <= 1,
                        6 | 7 | 10 => v <= 256,
                        8 | 9 => (0..=256).contains(&v),
                        13 => v <= 2,
                        _ => true,
                    };
                    ensure!(ok, "YSTB 119 CG attribute {k} value {v}");
                    vals.insert(k, (v, x.op));
                }
            }
        }
        let get = |k: u32| vals.get(&k).map(|&(v, _)| v);
        let no = get(0).context("YSTB 119 CG without NO")?;
        let no2 = get(1).unwrap_or(1);
        let at = gfx::slot(no, no2)?;
        if let Some(file) = file {
            let picture = if file.is_empty() {
                Picture::Black
            } else {
                ensure!(file.to_ascii_lowercase().ends_with(".bmp"), "YSTB 119 CG file {file} is not a BMP");
                Picture::Image(self.resolve(host, &file)?)
            };
            let size = match &picture {
                Picture::Image(p) | Picture::Generated(p) => host.image_size(self.id, p)?.map(|v| v as i32),
                Picture::Black => self.config.canvas.map(|v| v as i32),
            };
            self.grid.insert(at, Layer::new(picture, size))?;
        } else {
            ensure!(self.grid.get(at)?.kind != 2, "YSTB 119 CG on a text layer");
        }
        if !effects.is_empty() {
            self.cg_effects(host, at, &effects)?;
        }
        let l = self.grid.get_mut(at)?;
        if let Some(v) = get(3) {
            l.visible = v != 0;
        }
        if let Some(&(v, o)) = vals.get(&6) {
            l.alpha = clamp_op(l.alpha, o, v as i32, 0, 256);
        }
        if let Some(&(v, o)) = vals.get(&7) {
            l.t = clamp_op(l.t, o, v as i32, 0, 256);
        }
        if let Some(v) = get(8) {
            l.rule = (v as i32, get(9).unwrap_or(1) as i32);
        }
        if let Some(v) = get(10) {
            l.ta = v as i32;
        }
        if let Some(v) = get(4) {
            l.mask = (v as i32, get(5).unwrap_or(1) as i32);
        }
        if let Some(&(v, o)) = vals.get(&11) {
            l.x = arith_op(l.x, o, v as i32);
        }
        if let Some(&(v, o)) = vals.get(&12) {
            l.y = arith_op(l.y, o, v as i32);
        }
        if let Some(v) = get(13) {
            l.mode = v as u8;
        }
        self.redraw = true;
        let _ = a;
        Ok(())
    }

    /// `sub_460A2C`: CG color/geometry edits of a layer's bitmap, in order.
    /// SAI 2, MEI 3, AKA 4, MONO 5, VER 7, HOR 8, MOZA 11, KAKU 13 and REV
    /// 16 edit pixels; the engine leaves KAI 6, DIVY 9, DIVX 10, BOKA 12 and
    /// the loops 14/15 unimplemented. The engine's bitmaps are bottom-up
    /// BGR DIBs; MOZA and KAKU sweep in that row order. The CG parser
    /// always selects mode 0 of MOZA (centre) and KAKU (sweeps).
    fn cg_effects(&mut self, host: &mut dyn HostServices, at: (u16, u16), effects: &[(u8, i32)]) -> Result<()> {
        let mut list = Vec::new();
        let curve = |v: i32| -> Vec<u8> {
            (0..256i32)
                .map(|x| if v >= 128 { x + (((v - 128) * (255 - x)) >> 7) } else { x - ((x * (128 - v)) >> 7) } as u8)
                .collect()
        };
        let [w, h] = {
            let l = self.grid.get(at)?;
            [l.w.max(0) as u32, l.h.max(0) as u32]
        };
        for &(code, v) in effects {
            match code {
                2 if v == 128 => {}
                // `sub_460C9C`: the same mean-based saturation as 0.5xx SAIDO.
                2 => list.push(json!({"kind":"bitmap_filter","spec":{"filter":{"filter":"saturation","value":v}}})),
                // `sub_4613C4`: channel mean below the value is black.
                5 => list.push(json!({"kind":"bitmap_filter","spec":{"filter":{"filter":"mean_threshold","threshold":v}}})),
                11 if v <= 1 => {}
                // `sub_4617B0` mode 0: quadrants from (w/2, h/2) of the
                // bottom-up DIB, in the order +x+y, +x−y, −x+y, −x−y there.
                11 => list.push(json!({"kind":"bitmap_filter","spec":{"filter":{"filter":"mosaic","size":v,
                    "origin":[w / 2, (h as i32 - 1 - (h / 2) as i32).max(0)],"sweeps":[[1,-1],[1,1],[-1,-1],[-1,1]]}}})),
                13 if v <= 1 => {}
                // `sub_463FC8` mode 0: v/2 passes, drawing the scripts' rand().
                13 => {
                    let passes = (v / 2) as u32;
                    let seed = self.seed;
                    for _ in 0..crysirror_image::bitmap_filter::block_shuffle_draws(w, h, passes) {
                        self.rand();
                    }
                    list.push(json!({"kind":"bitmap_filter","spec":{"filter":{"filter":"block_shuffle","passes":passes,"seed":seed,
                        "perm":KAKU_PERM,"bottom_up":true}}}));
                }
                3 if v == 0x80_8080 => {}
                3 => list.push(json!({"kind":"rgb_lookup","spec":{
                    "red":curve((v >> 16) & 0xFF),"green":curve((v >> 8) & 0xFF),"blue":curve(v & 0xFF),
                    "profile":"straight_rgba"}})),
                4 if v == 128 => {}
                4 => {
                    let t: Vec<u8> = (0..256i32).map(|x| (x + v - 128).clamp(0, 255) as u8).collect();
                    list.push(json!({"kind":"rgb_lookup","spec":{"red":t,"green":t,"blue":t,"profile":"straight_rgba"}}));
                }
                7 | 8 if v != 0 => list.push(json!({"kind":"flip","horizontal":code == 8,"vertical":code == 7})),
                16 if v != 0 => list.push(json!({"kind":"invert"})),
                6 | 7 | 8 | 9 | 10 | 12 | 14 | 15 | 16 => {}
                c => bail!("YSTB 119 CG effect {c}"),
            }
        }
        if list.is_empty() {
            return Ok(());
        }
        let l = self.grid.get(at)?;
        let size = [l.w as u32, l.h as u32];
        let images = host.image_metadata(self.id)?;
        let input = match &l.picture {
            Picture::Image(a) => {
                ImageInput::Asset { path: a.clone(), size, fingerprint: Some(images.fingerprint(a)?) }
            }
            Picture::Generated(a) => ImageInput::Resource(
                host.published_image_resource(self.id, a)?.context("YSTB 119 edited bitmap expired")?,
            ),
            Picture::Black => bail!("YSTB 119 CG effect on an empty layer"),
        };
        let job = images.begin_process(input, serde_json::to_vec(&list)?.into())?;
        self.bitmap = Some((at, job));
        Ok(())
    }
    fn poll_bitmap(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some((at, job)) = &mut self.bitmap else {
            return Ok(());
        };
        let image = match job.poll()? {
            ImageProcessState::Pending => return Ok(()),
            ImageProcessState::Failed(e) => bail!("YSTB 119 CG effect: {e}"),
            ImageProcessState::Ready(image) => image,
        };
        let at = *at;
        self.bitmap = None;
        self.bitmap_serial = self.bitmap_serial.wrapping_add(1);
        let path = host.publish_image_resource(self.id, self.bitmap_serial, image)?.path.relative().to_owned();
        if let Ok(l) = self.grid.get_mut(at) {
            l.picture = Picture::Generated(path.clone());
        }
        self.generated.push(path);
        // Release edited bitmaps no layer shows any more.
        let live: Vec<String> = self
            .grid
            .layers
            .values()
            .filter_map(|l| match &l.picture {
                Picture::Generated(p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        let (keep, drop): (Vec<_>, Vec<_>) = self.generated.drain(..).partition(|p| live.contains(p));
        for p in drop {
            host.release_image_resource(self.id, &p)?;
        }
        self.generated = keep;
        self.redraw = true;
        Ok(())
    }

    /// `sub_4377D4`: LET = f(VAL[, VAL2]). Functions are tried in the
    /// engine's order; trigonometry runs in single precision, SQRT, EXP,
    /// LOG and LOG10 in double; RND draws MSVCRT `rand()`.
    fn math(&mut self, s: &Script, i: &Instr) -> Result<()> {
        let a = Self::args(i);
        let (t, _) = a.get(&0).context("YSTB 119 MATH without LET")?;
        let (id, index) = expr::target(s.text(t)?, &self.store, &self.sys)?;
        let val = |m: &Self, k: u32| -> Result<f64> {
            let (x, _) = a.get(&k).context("YSTB 119 MATH without VAL")?;
            m.float(s, x)
        };
        let single = |f: fn(f32) -> f32, m: &Self| -> Result<f64> { Ok(f64::from(f(val(m, 1)? as f32))) };
        let has = |k: u32| a.contains_key(&k);
        let result = if has(3) {
            single(f32::sin, self)?
        } else if has(6) {
            single(f32::cos, self)?
        } else if has(9) {
            single(f32::tan, self)?
        } else if has(4) {
            single(f32::asin, self)?
        } else if has(7) {
            single(f32::acos, self)?
        } else if has(5) {
            single(f32::sinh, self)?
        } else if has(8) {
            single(f32::cosh, self)?
        } else if has(12) {
            single(f32::tanh, self)?
        } else if has(10) {
            single(f32::atan, self)?
        } else if has(11) {
            f64::from((val(self, 1)? as f32).atan2(val(self, 2)? as f32))
        } else if has(13) {
            val(self, 1)?.sqrt()
        } else if has(14) {
            let (x, _) = a.get(&1).context("YSTB 119 MATH ABS without VAL")?;
            if x.kind == 0 {
                let v = i64::from((self.int(s, x)? as i32).wrapping_abs());
                return self.store.assign(id, &index, 0, v, v as f64);
            }
            val(self, 1)?.abs()
        } else if has(15) {
            val(self, 1)?.exp()
        } else if has(16) {
            val(self, 1)?.ln()
        } else if has(17) {
            val(self, 1)?.log10()
        } else if has(18) {
            val(self, 1)?.powf(f64::from(val(self, 2)? as f32))
        } else if has(19) {
            let (lo, hi) = (
                self.int(s, &a.get(&1).context("YSTB 119 MATH RND without VAL")?.0)?,
                self.int(s, &a.get(&2).context("YSTB 119 MATH RND without VAL2")?.0)?,
            );
            let span = (hi - lo + 1) as i32;
            ensure!(span != 0, "YSTB 119 MATH RND range");
            let v = i64::from(self.rand() % span) + lo;
            return self.store.assign(id, &index, 0, v, v as f64);
        } else {
            return Ok(());
        };
        self.store.assign(id, &index, 0, result as i64, result)
    }

    fn text_command(&mut self, s: &Script, i: &Instr) -> Result<()> {
        let mut vals = BTreeMap::new();
        for (x, raw) in &i.args {
            if x.attr == 28 {
                // GOSUB: the scripted line-end handler (script, offset).
                let (script, pc, _) = x.target(raw);
                self.line_gosub = Some((script, pc));
                continue;
            }
            if x.attr == 2 {
                continue;
            }
            let v = self.int(s, x)?;
            let ok = match x.attr {
                0 | 1 | 4 | 5 | 8 | 9 => (1..=256).contains(&v),
                6 | 7 | 10 => v <= 256,
                13 | 14 => (1..=2048).contains(&v),
                15 => v <= 2048,
                17 => v <= 2,
                18 => v < 0x100_0000,
                19 => (8..=128).contains(&v),
                16 | 20..=27 => v <= 1,
                _ => true,
            };
            ensure!(ok, "YSTB 119 TEXT attribute {} value {v}", x.attr);
            vals.insert(x.attr, (v, x.op));
        }
        let get = |k: u32| vals.get(&k).map(|&(v, _)| v);
        let at = match get(0) {
            Some(no) => gfx::slot(no, get(1).unwrap_or(1))?,
            None if self.text_layer.0 == 0 => return Ok(()),
            None => self.text_layer,
        };
        if !self.grid.layers.contains_key(&at) {
            let canvas = self.config.canvas.map(|v| v as i32);
            let mut l = Layer::new(Picture::Black, canvas);
            l.cell = (24, 24);
            l.pen = self.margin;
            l.shadow = 1;
            l.kind = 2;
            self.grid.insert(at, l)?;
        } else if self.grid.get(at)?.kind != 2 {
            // TEXT addresses only text layers; a CG layer is left alone.
            return Ok(());
        }
        let margin = self.margin;
        let char_wait = &mut self.char_wait;
        let l = self.grid.get_mut(at)?;
        l.kind = 2;
        if let Some(&(v, o)) = vals.get(&13) {
            l.w = clamp_op(l.w, o, v as i32, 0, 2048);
        }
        if let Some(&(v, o)) = vals.get(&14) {
            l.h = clamp_op(l.h, o, v as i32, 0, 2048);
        }
        if let Some(v) = get(3) {
            l.visible = v != 0;
        }
        if let Some(&(v, o)) = vals.get(&6) {
            l.alpha = clamp_op(l.alpha, o, v as i32, 0, 256);
        }
        if let Some(&(v, o)) = vals.get(&11) {
            l.x = arith_op(l.x, o, v as i32);
        }
        if let Some(&(v, o)) = vals.get(&12) {
            l.y = arith_op(l.y, o, v as i32);
        }
        if let Some(&(v, o)) = vals.get(&15) {
            *char_wait = clamp_op(*char_wait, o, v as i32, 0, 2048);
        }
        let mut cleared = false;
        if let Some(v) = get(16) {
            if v as u8 != l.direction {
                l.direction = v as u8;
                cleared = true;
            }
        }
        if let Some(v) = get(17) {
            l.mode = v as u8;
        }
        if let Some(&(v, o)) = vals.get(&18) {
            l.color = clamp_op(l.color as i32, o, v as i32, 0, 0xFF_FFFF) as u32;
        }
        if let Some(&(v, o)) = vals.get(&19) {
            let w = clamp_op(i32::from(l.cell.0), o, v as i32, 0, 128);
            let h = clamp_op(i32::from(l.cell.1), o, v as i32, 0, 128);
            l.cell = (w as u8, h as u8);
        }
        if let Some(v) = get(20) {
            l.shadow = v as u8;
        }
        if let Some(v) = get(25) {
            l.auto_return = v == 1;
        }
        if let Some(v) = get(26) {
            l.auto_page = v == 1;
        }
        if let Some(v) = get(27) {
            l.auto_click = v == 1;
            self.word_wait = v == 0;
        }
        if cleared {
            self.text.clear(l, margin);
        }
        if get(21) == Some(1) {
            self.text_layer = at;
        }
        if get(22) == Some(1) {
            let l = self.grid.get(at)?;
            self.text.queue.push(Queued { kind: 9, ch: '\n', color: l.color, w: l.cell.0, h: l.cell.1, wait: 0 });
        }
        if get(23) == Some(1) {
            let l = self.grid.get_mut(at)?;
            self.text.clear(l, margin);
        }
        if get(24) == Some(1) {
            self.text_stop = true;
        }
        self.redraw = true;
        Ok(())
    }

    fn word(&mut self, s: &str) -> Result<()> {
        ensure!(self.text_layer.0 != 0, "YSTB 119 WORD without an active TEXT layer");
        let l = self.grid.get(self.text_layer)?;
        let wait = self.char_wait.clamp(0, 2048) as u16;
        for ch in s.chars() {
            ensure!(self.text.queue.len() < 8190, "YSTB 119 text buffer overflow");
            let kind = if ch.is_ascii() || ('\u{ff61}'..='\u{ff9f}').contains(&ch) { 1 } else { 2 };
            self.text.queue.push(Queued { kind, ch, color: l.color, w: l.cell.0, h: l.cell.1, wait });
        }
        self.word_pending = true;
        Ok(())
    }

    /// `sub_439D54`: end of a text line.
    fn returncode(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if !std::mem::take(&mut self.word_pending) {
            return Ok(());
        }
        let bits = self.kidoku.entry(self.script).or_insert_with(|| vec![0; 0x400]);
        let n = self.label as usize;
        ensure!(n < 0x2000, "YSTB 119 kidoku line overflow");
        self.read_before = bits[n / 8] & (1 << (n % 8)) != 0;
        bits[n / 8] |= 1 << (n % 8);
        self.label += 1;
        self.text_stop = true;
        let queue = super::save::queue_arrays(&self.text.queue)?;
        self.backlog.append(&queue[0], &queue[1]);
        let Some((script, pc)) = self.line_gosub else {
            let l = self.grid.get(self.text_layer)?;
            if l.auto_click {
                self.text_stop = true;
            }
            self.line_return = l.auto_return;
            self.line_page = l.auto_page;
            return Ok(());
        };
        ensure!(self.calls.len() + 1 < DEPTH, "YSTB 119 GOSUB nesting overflow");
        self.calls.push(Frame { pc: self.pc, script: self.script, ifs: self.ifs.len(), label: self.label });
        self.line_mark = self.label;
        self.label = 1;
        self.jump(host, script, pc)
    }

    /// The program state as the save files record it.
    pub fn save_state(&self) -> super::save::State {
        let p = |p: &Position| [p.pc, p.script, p.ifs as u32, p.calls as u32];
        super::save::State {
            at: p(&self.position()),
            ifs: self.ifs.clone(),
            frames: self.calls.iter().map(|f| [f.ifs as u32, f.pc, f.script, f.label]).collect(),
            line: self.line_mark,
            select: p(&self.positions[6]),
        }
    }
    /// POSITION_003 (`sub_43F018`): restore the program and text queue of
    /// the slot being loaded, at the SELECT point while @01040 (a choice
    /// is pending) is set.
    fn load_position(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let bytes = self.read_save(host, self.load_slot)?.context("YSTB 119 loaded save slot is missing")?;
        let (state, queue) = super::save::state(&bytes)?;
        let pos = |a: [u32; 4]| Position { pc: a[0], script: a[1], ifs: a[2] as usize, calls: a[3] as usize };
        self.positions[3] = pos(state.at);
        self.positions[6] = pos(state.select);
        ensure!(state.ifs.len() >= 256 && state.frames.len() >= 256, "YSTB 119 save stacks");
        self.text.queue = queue;
        self.label = state.line;
        let target = if self.store.int(1040, &[]).unwrap_or(0) != 0 { self.positions[6] } else { self.positions[3] };
        ensure!(target.ifs < DEPTH && target.calls < DEPTH, "YSTB 119 save stack depth");
        self.calls = state.frames[..target.calls]
            .iter()
            .map(|f| Frame { ifs: f[0] as usize, pc: f[1], script: f[2], label: f[3] })
            .collect();
        for f in self.calls.clone() {
            self.load_script(host, f.script)?;
        }
        self.ifs = state.ifs[..target.ifs].to_vec();
        self.jump(host, target.script, target.pc)
    }
    /// A save slot's bytes, if it exists.
    pub fn read_save(&mut self, host: &mut dyn HostServices, slot: u32) -> Result<Option<Vec<u8>>> {
        let path = VfsPath::new(Mount::Save, &format!("save/{slot:03}.dat"))?;
        let storage = host.storage(self.id)?;
        if !storage.exists(&path) {
            return Ok(None);
        }
        Ok(Some(storage.read(&path)?))
    }

    fn bgm(&mut self, host: &mut dyn HostServices, s: &Script, i: &Instr) -> Result<()> {
        let mut file = None;
        let mut vals = BTreeMap::new();
        for (x, _) in &i.args {
            if x.attr == 0 {
                file = Some(Self::text_of(s, x)?);
                continue;
            }
            let v = self.int(s, x)?;
            let ok = match x.attr {
                1..=5 => v <= 1,
                6 | 7 | 10 => v <= 256,
                8 | 9 => v >= 0,
                _ => true,
            };
            ensure!(ok, "YSTB 119 BGM attribute {} value {v}", x.attr);
            vals.insert(x.attr, v);
        }
        if let Some(f) = file {
            ensure!(f.to_ascii_lowercase().ends_with(".ogg"), "YSTB 119 BGM file {f} is not Ogg");
            self.bgm = Some(self.resolve(host, &f)?);
            self.bgm_playing = false;
            host.submit_audio(self.id, AudioRequest::Stop { channel: BGM_CHANNEL, fade_ms: 0.0 })?;
        }
        let Some(path) = self.bgm.clone() else {
            return Ok(());
        };
        let fade_ms = vals.get(&8).copied().unwrap_or(2000) as f32;
        let play = |m: &mut Self, host: &mut dyn HostServices, gain: f32, then: Vec<AudioRequest>| -> Result<()> {
            let request = AudioRequest::PlayAsset {
                channel: BGM_CHANNEL,
                source: AudioAsset { path: VfsPath::new(Mount::Asset, &path)?, frame_limit: None },
                intro: None,
                parameters: AudioParameters { gain, looping: m.bgm_loop, ..Default::default() },
            };
            m.play(host, request, then)?;
            m.bgm_playing = true;
            Ok(())
        };
        if vals.contains_key(&1) {
            self.bgm_loop = vals.get(&9).is_some_and(|&v| v != 0);
            let gain = self.bgm_gain;
            play(self, host, gain, vec![])?;
        }
        if vals.contains_key(&2) && self.bgm_playing {
            host.submit_audio(self.id, AudioRequest::Pause { channel: BGM_CHANNEL, paused: true, fade_ms: 0.0 })?;
            self.bgm_playing = false;
        }
        if vals.contains_key(&3) || vals.contains_key(&4) {
            host.submit_audio(self.id, AudioRequest::Stop { channel: BGM_CHANNEL, fade_ms: 0.0 })?;
            self.bgm_playing = false;
        }
        if vals.contains_key(&5) {
            if self.bgm_playing {
                host.submit_audio(self.id, AudioRequest::Stop { channel: BGM_CHANNEL, fade_ms })?;
                self.bgm_playing = false;
            } else {
                // Fade in to the music option's level (`@01011`).
                self.bgm_gain = self.music_gain();
                let ramp = AudioRequest::SetGain { channel: BGM_CHANNEL, gain: self.bgm_gain, fade_ms };
                play(self, host, 0.0, vec![ramp])?;
            }
        }
        if let Some(&v) = vals.get(&10) {
            self.bgm_gain = v as f32 / 256.0;
            host.submit_audio(self.id, AudioRequest::SetGain { channel: BGM_CHANNEL, gain: self.bgm_gain, fade_ms: 0.0 })?;
        }
        Ok(())
    }

    fn wav(&mut self, host: &mut dyn HostServices, s: &Script, i: &Instr) -> Result<()> {
        let a = Self::args(i);
        if i.op == op::WAVSTOP {
            let no = a.get(&0).map_or(Ok(1), |(x, _)| self.int(s, x))?;
            ensure!((1..=8).contains(&no), "YSTB 119 WAVSTOP NO {no}");
            host.submit_audio(self.id, AudioRequest::Stop { channel: WAV_CHANNEL + no as u32, fade_ms: 0.0 })?;
            return Ok(());
        }
        let (Some((n, _)), Some((l, _))) = (a.get(&1), a.get(&2)) else {
            return Ok(());
        };
        let (number, looping) = (self.int(s, n)?, self.int(s, l)?);
        ensure!(number > 0 && looping <= 1, "YSTB 119 WAV NO/LOOP");
        let (name, channel) = wav_path(number)?;
        // Effects 900..999 follow the music option, the rest the voice one.
        let gain = self.effect_gain(if channel == 4 { 0 } else { 1 });
        let path = self.resolve(host, &name)?;
        self.play(
            host,
            AudioRequest::PlayAsset {
                channel: WAV_CHANNEL + channel,
                source: AudioAsset { path: VfsPath::new(Mount::Asset, &path)?, frame_limit: None },
                intro: None,
                parameters: AudioParameters { gain, looping: looping != 0, ..Default::default() },
            },
            vec![],
        )?;
        Ok(())
    }

    /// `sub_439B74`: the engine plays its fixed `movie\\pkitchen.mpg` in a
    /// full-screen MCI window above the layers and reports state 1 in
    /// variable 93 until MPEGEND (state 2).
    fn movie_start(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let asset = self.resolve(host, "movie\\pkitchen.mpg")?;
        let path = host.media_request(
            self.id,
            MediaRequest::Play { id: MOVIE_MEDIA, asset, looping: false, audio: true, gain: 1.0 },
        )?;
        self.movie = 1;
        self.movie_path = Some(path.relative().to_owned());
        self.movie_shown = false;
        self.sys.movie = true;
        let [w, h] = self.config.canvas;
        host.submit_engine(
            self.id,
            1,
            &serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{"id":MOVIE_LAYER,
                "rect":[0,0,w,h],"order":[i32::MAX,0],"paint":{"kind":"solid","color":[0,0,0,255]}}}]}))?,
        )?;
        Ok(())
    }
    /// The MCI stop notification of a finished movie arrives as a left click
    /// and closes the movie window; variable 93 stays 1 until MPEGEND.
    pub fn movie_poll(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(path) = self.movie_path.clone() else {
            return Ok(());
        };
        let info = host.media_info(self.id, MOVIE_MEDIA)?;
        self.movie_status = format!("{:?} frames {} at {} ms", info.phase, info.published_frames, info.position_ms);
        if matches!(info.phase, MediaPhase::Ended | MediaPhase::Stopped | MediaPhase::Failed) {
            self.sys.left = true;
            self.movie_close(host)?;
            return Ok(());
        }
        if info.published_frames > 0 && !self.movie_shown {
            let [w, h] = self.config.canvas;
            host.submit_engine(
                self.id,
                1,
                &serde_json::to_vec(&json!({"layers":[{"op":"put","layer":{"id":MOVIE_LAYER,
                    "rect":[0,0,w,h],"order":[i32::MAX,0],"paint":{"kind":"image","asset":path}}}]}))?,
            )?;
            self.movie_shown = true;
        }
        Ok(())
    }
    fn movie_close(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.movie_path.take().is_some() {
            host.media_request(self.id, MediaRequest::Stop { id: MOVIE_MEDIA })?;
            host.media_request(self.id, MediaRequest::Remove { id: MOVIE_MEDIA })?;
            host.submit_engine(
                self.id,
                1,
                &serde_json::to_vec(&json!({"layers":[{"op":"remove","id":MOVIE_LAYER}]}))?,
            )?;
            self.redraw = true;
        }
        Ok(())
    }
    fn movie_stop(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.movie_close(host)?;
        self.movie = 2;
        self.sys.movie = false;
        Ok(())
    }

    pub fn publish(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if !std::mem::take(&mut self.redraw) {
            return Ok(());
        }
        let ops = self.grid.ops(self.config.canvas, &self.face.0, self.face.1)?;
        if !ops.is_empty() {
            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
        }
        Ok(())
    }
}

fn compare(cmp: u32, o: std::cmp::Ordering) -> Result<bool> {
    use std::cmp::Ordering::*;
    Ok(match cmp {
        5 => o == Less,
        6 => o != Greater,
        7 => o == Greater,
        8 => o != Less,
        9 => o != Equal,
        10 => o == Equal,
        c => bail!("YSTB 119 IF comparison {c}"),
    })
}
/// Assignment operators on a clamped engine field.
fn clamp_op(cur: i32, op: u8, v: i32, lo: i32, hi: i32) -> i32 {
    match op {
        0 => v,
        1 => cur.saturating_add(v).min(hi),
        2 => cur.saturating_sub(v).max(lo),
        3 => cur.saturating_mul(v).clamp(lo, hi),
        4 if v != 0 => (cur / v).clamp(lo, hi),
        _ => cur,
    }
}
/// Assignment operators on an unclamped field (layer X/Y).
fn arith_op(cur: i32, op: u8, v: i32) -> i32 {
    match op {
        0 => v,
        1 => cur.wrapping_add(v),
        2 => cur.wrapping_sub(v),
        3 => cur.wrapping_mul(v),
        4 if v != 0 => cur / v,
        _ => cur,
    }
}

/// `sub_43D768`: WAV NO numbering. Below 900 an effect `dat\se\seNNN.wav`;
/// 900..999 an effect on the music volume; 1000 and above a voice
/// `dat\<speaker folder>\DD<listener><speaker>NNN.wav` from the digits
/// DD·L·K·S·NNN (day, letter or listener, kind, speaker, line).
pub(super) fn wav_path(n: i64) -> Result<(String, u32)> {
    ensure!((1..=99_999_999_999).contains(&n), "YSTB 119 WAV NO {n}");
    if n < 1000 {
        return Ok((format!("dat\\se\\se{:03}.wav", n % 1000), if n >= 900 { 4 } else { 3 }));
    }
    const FOLDERS: [&str; 9] = ["na", "ne", "ka", "yo", "mi", "ik", "yr", "ak", "other"];
    const NAMES: [&str; 6] = ["na", "ne", "ka", "yo", "mi", "ik"];
    let day = n / 1_000_000;
    let letter = (n % 1_000_000) / 100_000;
    let listener = (n % 100_000) / 10_000;
    let speaker = (n % 10_000) / 1000;
    let line = n % 1000;
    ensure!((1..=9).contains(&speaker), "YSTB 119 WAV speaker in {n}");
    let folder = FOLDERS[speaker as usize - 1];
    let name = if letter > 0 {
        format!("dat\\{folder}\\{day:02}{}{listener}{speaker}{line:03}.wav", (b'`' + letter as u8) as char)
    } else if listener == 0 {
        format!("dat\\{folder}\\2300{speaker}{line:03}.wav")
    } else {
        ensure!(listener <= 6, "YSTB 119 WAV listener in {n}");
        format!("dat\\{folder}\\{day:02}{}{speaker}{line:03}.wav", NAMES[listener as usize - 1])
    };
    Ok((name, 1))
}
