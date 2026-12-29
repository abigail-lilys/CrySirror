// SPDX-License-Identifier: MPL-2.0
//! Runs scenario bytecode of the PC releases and keeps the state of one playthrough.
//!
//! An instruction that has no layout, no known meaning or bad operands stops the
//! machine with an error, and the position stays on it. [`Machine::lenient`] goes on
//! where the length is known, runs unconfirmed meanings and counts both.
//!
//! Scripts can start further threads. One thread is in front: it alone has the text and
//! what [`Machine::run`] returns. The others move on in [`Machine::tick`], and one that
//! shows text or a movie comes to the front. How threads work follows the descendant
//! engine; the front is this crate's own.

use crate::{
    bytes::{self, Cursor},
    code::{self, Arg, Instruction, Token},
    expr::{Expr, Memory, Space},
    profile::{Op, Profile, Slot, Stops, Transition, View, find},
    scr::Script,
    surface::{SurfaceOp, field, flag},
    text::{self, Encoding},
};

mod native;
mod never7;
mod system;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use system::Native;

pub const MEMORY: usize = 2048;
/// Not known for this engine; its descendant has 6400 flags.
const FLAGS: i32 = 8192;
const THREAD: i32 = 256;
const MAX_CALLS: usize = 64;
const MAX_LOG: usize = 200;
/// *Ever17*'s pool: 420-byte threads from `0x4602e0` to `0x7a82e0` (`0x429440`).
const MAX_THREADS: usize = 8192;
/// Instructions that a thread behind the front may run in one tick.
const TURN: usize = 10_000;
/// Which script slot an address belongs to is kept above its offset.
const SLOT_SHIFT: u32 = 24;
const SAVE: &[u8; 8] = b"KIDSAVE\x08";
const PREVIOUS_SAVE: &[u8; 8] = b"KIDSAVE\x07";
const PROGRESS: &[u8; 8] = b"KIDPROG\x03";

/// Where scenario files come from.
pub trait Scripts {
    /// Optional SCRIP-400 entry points in the current asset root.
    fn append_entries(&self) -> &[String] {
        &[]
    }
    /// Track or scene captions from the installed edition's string table.
    fn caption(&self, _scene: bool, _index: usize, _encoding: Encoding) -> Result<String> {
        anyhow::bail!("KID caption table unavailable")
    }
    /// Read-only credit rows in the installed Windows release, with centering.
    fn credit_rows(&self, _ending: usize, _encoding: Encoding) -> Result<Vec<(String, bool)>> {
        anyhow::bail!("KID ending credits need the installed program's resource table")
    }

    /// Reads a scenario file by the name scripts use, without extension.
    fn script(&self, name: &str) -> Result<Vec<u8>>;

    /// The `PRT` file of a picture in one of the program's archives, by its number there
    /// (see [`SurfaceOp::Load`]).
    fn picture_file(&self, archive: i32, name: &str) -> Result<Vec<u8>> {
        bail!("no pictures of archive {archive} for {name}")
    }

    /// Width and height of the surface that a picture loads into.
    fn picture_size(&self, archive: i32, name: &str) -> Result<[u32; 2]> {
        let header = crate::prt::header(&self.picture_file(archive, name)?)?;
        Ok([header.width, header.height])
    }

    /// A pixel of a picture as the program keeps it, `0xAARRGGBB`; hit tests of
    /// *Ever17*'s title menu read them (`0x42ce00`).
    fn picture_pixel(&self, archive: i32, name: &str, x: u32, y: u32) -> Result<u32> {
        let picture = crate::prt::words(&self.picture_file(archive, name)?, true)?;
        ensure!(
            x < picture.width && y < picture.height,
            "KID pixel {x}, {y} is outside {name}"
        );
        Ok(picture.pixels[(y * picture.width + x) as usize])
    }
}

/// Why the machine stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Text is shown up to here; continues when the reader goes on.
    Text,
    /// Text is shown up to here and goes on after this many ticks.
    Pause(i32),
    /// Continues after [`Machine::choose`].
    Choice,
    /// The picture changed and can be blended in, in this many ticks if the script
    /// says so.
    Scene {
        transition: Transition,
        ticks: Option<i32>,
    },
    /// The background view moves from here to the current one in this many ticks.
    Pan {
        from: Option<[i32; 4]>,
        ticks: i32,
    },
    Delay(i32),
    Movie(String),
    End,
    /// The instruction budget is used up; call again.
    Budget,
}

/// Sound and unlock requests since the last [`Machine::take_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Score([i32; 2]),
    MovieClose,
    /// Volumes go from 0 to 100.
    Music {
        track: i32,
        volume: i32,
    },
    MusicStop,
    Sound {
        name: String,
        volume: i32,
        looping: bool,
    },
    SoundStop,
    Voice(String),
    VoiceStop,
    Wallpaper(String),
    /// The number of an effect that starts.
    Effect(i32),
    /// Effects ended; [`Scene::effects`] has the rest.
    EffectStop,
    Surface(SurfaceOp),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Background {
    /// Colour number in the profile.
    Fill(i32),
    /// The view is `x, y, width, height` in image pixels; none is the whole image.
    Image {
        file: String,
        view: Option<[i32; 4]>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Character {
    pub file: String,
    pub position: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub text: String,
    /// Drawn in large letters.
    pub large: bool,
    pub voice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub background: Background,
    /// By slot.
    pub characters: BTreeMap<i32, Character>,
    /// Slots from front to back, if the script gave an order.
    pub order: Vec<i32>,
    pub page: Page,
    pub box_hidden: bool,
    pub clock: Option<[i32; 2]>,
    /// Whose view the story takes, by the game's numbers.
    pub perspective: i32,
    /// Numbers of the effects that run until they are stopped.
    pub effects: Vec<i32>,
    /// Track and volume.
    pub music: Option<(i32, i32)>,
    /// The repeating sound and its volume.
    pub ambience: Option<(String, i32)>,
    /// Number of the story scene, as scripts count them.
    pub section: i32,
    pub chapter: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: Option<u16>,
    /// Text, and whether it is offered. Hidden options keep their number.
    pub options: Vec<(String, bool)>,
    pub picked: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Position {
    script: String,
    block: u32,
    pc: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Thread {
    /// From 1 on.
    id: i32,
    group: i32,
    /// The script slot it runs from.
    slot: i32,
    script: Arc<Script>,
    at: Position,
    // Saves before version 8 only retained the script name.
    calls: Vec<(Option<i32>, Position)>,
    vars: BTreeMap<i32, i32>,
    /// The value that cases compare with.
    register: i32,
    /// Target of the running loop and how often it still jumps there.
    turns: Option<(u16, i32)>,
    /// Ticks before it goes on.
    wait: i32,
    halted: bool,
    ended: bool,
    /// Where its second program is (`01-00`).
    second: Option<Position>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    /// The running thread.
    run: Thread,
    others: Vec<Thread>,
    /// Number of the thread in front.
    front: i32,
    last_thread: i32,
    paused: BTreeSet<i32>,
    /// Conversation number and position in it; only the front has one.
    talk: Option<(u16, u32)>,
    /// Scripts that others can jump to, by slot.
    loaded: BTreeMap<i32, (String, Arc<Script>)>,
    memory: Vec<i32>,
    flags: BTreeSet<i32>,
    random: u64,
    choice: Option<Choice>,
    /// Whether the next option is offered.
    offered: bool,
    /// The next text starts a new page.
    page_done: bool,
    /// Length of the page at the last two stops.
    shown: [usize; 2],
    /// Ticks of the next transition.
    staged: Option<i32>,
    /// *Never7* names the voice before the text.
    next_voice: Option<String>,
    scene: Scene,
    /// What was read without a known value, when lenient.
    guessed: Option<Vec<String>>,
    /// Copy of [`Machine::pressed`] for the input operators.
    pressed: bool,
    /// What the input operators read when the machine runs the program: the buttons
    /// pressed this frame, those held, and the pointer as `x + (y << 16)`.
    keys: Option<[i32; 3]>,
    native: Native,
}

/// Kept across playthroughs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Script, conversation and position of pages that were read.
    pub read: BTreeSet<(String, u16, u32)>,
    pub images: BTreeSet<String>,
    /// The variables that [`Profile::kept`] names.
    pub kept: BTreeMap<i32, i32>,
}

pub struct Machine {
    // Startup runs synchronously until a child first yields. Limit just
    // this nesting, independently of the number of live script threads.
    startup_depth: usize,
    pub(crate) native_store: Option<Arc<dyn crate::player::Store + Send + Sync>>,
    pub(crate) checkpoint: Option<Vec<u8>>,
    pub(crate) restore_slot: Option<usize>,
    pub profile: &'static Profile,
    pub encoding: Encoding,
    pub lenient: bool,
    /// Whether the reader pressed something since the last run while no text waited. Which
    /// button it was, and whether it is still held, is not told apart.
    pub pressed: bool,
    /// What a lenient run left out, and how often.
    pub left_out: BTreeMap<String, u32>,
    pub progress: Progress,
    pub log: Vec<Page>,
    state: State,
    events: Vec<Event>,
    /// What a thread that came to the front wants.
    pending: Option<Stop>,
    /// Milliseconds from any start, for the timer of `00-21`.
    pub now: u64,
    /// Started with [`Machine::program`]: group 10 runs the program's own routines.
    program: bool,
    /// Where the pointer is on the 800 by 600 screen (`dword_4593d0`); 2000, 2000 while
    /// the keyboard is used.
    pub pointer: [i32; 2],
    /// Buttons pressed since the last tick, as `dword_4565b0` has them: 4 up, 8 down,
    /// 0x10 skip, 0x100 confirm.
    pub buttons: u32,
    /// Buttons held, as `dword_456748` has them: 0x40 skip, 0x100 confirm.
    pub held: u32,
    /// Whether the sound, voice and music channels play.
    pub playing: [bool; 3],
    keys: native::Keys,
}

impl Thread {
    fn load(&self, address: i32) -> Option<i32> {
        // `0x4294d0` clears every new thread, the first one too. Variable 7 holds the
        // value of the last store and what some instructions return.
        Some(self.vars.get(&address).copied().unwrap_or(0))
    }

    fn store(&mut self, address: i32, value: i32) -> Result<()> {
        ensure!(
            (0..THREAD).contains(&address),
            "KID thread variable {address}"
        );
        self.vars.insert(address, value);
        Ok(())
    }
}

impl State {
    /// Whether nothing waits for the reader.
    fn reader_free(&self) -> bool {
        self.talk.is_none() && self.choice.is_none()
    }

    fn ready(&self, thread: &Thread) -> bool {
        !thread.halted
            && !thread.ended
            && !self.paused.contains(&thread.group)
            && thread.flags() & flag::PAUSED == 0
    }

    fn other(&mut self, id: i32) -> Result<&mut Thread> {
        if self.run.id == id {
            return Ok(&mut self.run);
        }
        let mut others = self.others.iter_mut();
        others
            .find(|thread| thread.id == id && !thread.ended)
            .with_context(|| format!("KID thread {id} does not run"))
    }

    /// The parsed script in a slot.
    fn slot(&self, slot: i32) -> Result<&(String, Arc<Script>)> {
        self.loaded
            .get(&slot)
            .with_context(|| format!("KID script slot {slot} is empty"))
    }

    // Resolve an encoded script address before adding the offset. Carry
    // into another slot must never turn an invalid access into a valid one.
    fn script_address(&self, base: i32, delta: i64) -> Result<(i32, &str, &Arc<Script>, usize)> {
        let offset = usize::try_from(i64::from(base & ((1 << SLOT_SHIFT) - 1)) + delta)?;
        ensure!(offset < 1 << SLOT_SHIFT, "KID offset outside script slot");
        match base >> SLOT_SHIFT {
            0 => Ok((self.run.slot, &self.run.at.script, &self.run.script, offset)),
            encoded => {
                let (name, script) = self.slot(encoded - 1)?;
                Ok((encoded - 1, name, script, offset))
            }
        }
    }

    fn read_word(&self, base: i32, delta: i64) -> Result<i32> {
        let (_, _, script, offset) = self.script_address(base, delta)?;
        script.number(offset)
    }

    // Ever17 0x401fff / 0x402018: both stores target a 32-bit cell.
    // All threads using one loaded slot must see the same private copy.
    fn write_word(&mut self, base: i32, delta: i64, value: i32) -> Result<()> {
        let (slot, name, script, offset) = self.script_address(base, delta)?;
        let name = name.to_owned();
        let mut script = script.clone();
        Arc::make_mut(&mut script).write_number(offset, value)?;
        self.replace_script(slot, &name, script);
        Ok(())
    }

    fn replace_script(&mut self, slot: i32, name: &str, script: Arc<Script>) {
        if let Some((key, loaded)) = self.loaded.get_mut(&slot)
            && key == name
        {
            *loaded = script.clone();
        }
        for thread in std::iter::once(&mut self.run).chain(&mut self.others) {
            if thread.slot == slot && thread.at.script == name {
                thread.script = script.clone();
            }
        }
    }

    fn guess(&mut self, value: Option<i32>, what: String) -> Result<i32> {
        if let Some(value) = value {
            return Ok(value);
        }
        let notes = self.guessed.as_mut();
        notes
            .with_context(|| format!("{what} is unknown"))?
            .push(what);
        Ok(0)
    }
}

impl Memory for State {
    fn load(&mut self, space: Space, address: i32) -> Result<i32> {
        match space {
            Space::Variable => {
                let slot = usize::try_from(address)
                    .ok()
                    .and_then(|at| self.memory.get(at));
                slot.copied()
                    .with_context(|| format!("KID variable {address} is out of range"))
            }
            Space::Flag => Ok(i32::from(self.flags.contains(&address))),
            Space::Thread => {
                let value = self.run.load(address);
                self.guess(value, format!("KID thread variable {address}"))
            }
            Space::Remote(thread) if thread < 0 => {
                let value = self.other(thread.wrapping_neg())?.load(address);
                self.guess(value, format!("KID thread variable {address}"))
            }
            Space::Remote(start) => self.read_word(start, i64::from(address) * 4),
            Space::ByteOffset(handle) if handle < 0 => {
                ensure!(address % 4 == 0, "unaligned KID thread field");
                self.load(Space::Remote(handle), address / 4)
            }
            Space::ByteOffset(start) => self.read_word(start, i64::from(address)),
        }
    }

    fn store(&mut self, space: Space, address: i32, value: i32) -> Result<()> {
        match space {
            Space::Variable => {
                let slot = usize::try_from(address)
                    .ok()
                    .and_then(|at| self.memory.get_mut(at));
                *slot.with_context(|| format!("KID variable {address} is out of range"))? = value;
            }
            Space::Flag => {
                ensure!(
                    (0..FLAGS).contains(&address),
                    "KID flag {address} is out of range"
                );
                if value == 0 {
                    self.flags.remove(&address);
                } else {
                    self.flags.insert(address);
                }
            }
            Space::Thread => self.run.store(address, value)?,
            Space::ByteOffset(handle) if handle < 0 => {
                ensure!(address % 4 == 0, "unaligned KID thread field");
                self.store(Space::Remote(handle), address / 4, value)?;
            }
            Space::ByteOffset(start) => self.write_word(start, i64::from(address), value)?,
            Space::Remote(start) if start >= 0 => {
                self.write_word(start, i64::from(address) * 4, value)?
            }
            Space::Remote(thread) => {
                self.other(thread.wrapping_neg())?.store(address, value)?;
            }
        }
        Ok(())
    }

    fn block(&mut self, slot: Option<i32>, index: i32) -> Result<i32> {
        let index = usize::try_from(index)?;
        let Some(slot) = slot else {
            return Ok(i32::try_from(self.run.script.event_offset(index)?)?);
        };
        ensure!((0..127).contains(&slot), "KID script slot {slot}");
        let offset = i32::try_from(self.slot(slot)?.1.event_offset(index)?)?;
        ensure!(offset >> SLOT_SHIFT == 0, "KID script is too long");
        Ok((slot + 1) << SLOT_SHIFT | offset)
    }

    fn number(&mut self, address: i32) -> Result<i32> {
        self.read_word(address, 0)
    }

    fn random(&mut self, limit: i32) -> Result<i32> {
        // `0x402420` gives 0 below 2. Its numbers come from a shuffled table whose seed is
        // not followed here; xorshift64 stands in.
        if limit <= 1 {
            return Ok(0);
        }
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        Ok(((self.random >> 33) % limit as u64) as i32)
    }

    fn input(&mut self, op: u8) -> Result<i32> {
        // The expression reader's operators `2f` to `32` (`0x4018a0`).
        if let Some([pressed, held, pointer]) = self.keys {
            return Ok(match op {
                0x2f => pressed,
                0x30 => held,
                0x31 => pointer,
                _ => 0,
            });
        }
        Ok(match op {
            // Bits 4 and 8 are the confirm buttons (Enter, left button, Z) of the
            // tables at `0x453c40`; the player reports only that something was pressed.
            0x2f | 0x30 if self.pressed => 0x110,
            // `0x40e970` parks the pointer at 2000, 2000 while it is not reported.
            0x31 => 2000 | 2000 << 16,
            _ => 0,
        })
    }

    fn stored(&mut self, value: i32) -> Result<()> {
        self.run.store(7, value)
    }
}

/// Operands of one instruction.
struct Args<'a>(&'a [Arg]);

impl Args<'_> {
    fn number(&self, at: usize) -> Result<u16> {
        match self.0.get(at) {
            Some(Arg::Number(value) | Arg::Block(value) | Arg::Data(value)) => Ok(*value),
            arg => bail!("KID operand {at} is {arg:?}, not a number"),
        }
    }

    fn expr(&self, at: usize) -> Result<&Expr> {
        match self.0.get(at) {
            Some(Arg::Expr(expr)) => Ok(expr),
            arg => bail!("KID operand {at} is {arg:?}, not an expression"),
        }
    }

    /// An expression, or the plain number that group 80 has there.
    fn value(&self, at: usize, state: &mut State) -> Result<i32> {
        match self.0.get(at) {
            Some(Arg::Number(value)) => Ok((*value).into()),
            Some(Arg::Long(value)) => Ok(*value),
            _ => self.expr(at)?.one(state),
        }
    }

    fn name(&self, at: usize) -> Result<&str> {
        match self.0.get(at) {
            Some(Arg::Name(name)) => Ok(name),
            arg => bail!("KID operand {at} is {arg:?}, not a name"),
        }
    }

    fn file(&self, at: usize, script: &Script) -> Result<String> {
        match self.0.get(at) {
            Some(Arg::File(index, _)) => script.file((*index).into()),
            arg => bail!("KID operand {at} is {arg:?}, not a file"),
        }
    }

    fn view(&self, view: View, state: &mut State) -> Result<Option<[i32; 4]>> {
        Ok(match view {
            View::Whole => None,
            View::Top => Some([0, 0, 800, 600]),
            View::Step(at) => {
                let top = self
                    .value(at, state)?
                    .checked_mul(300)
                    .context("KID view position")?;
                Some([0, top, 800, 600])
            }
            View::Rect(at) => {
                let mut rect = [0; 4];
                for (i, side) in rect.iter_mut().enumerate() {
                    *side = self.value(at + i, state)?;
                }
                Some(rect)
            }
        })
    }
}

impl Machine {
    pub fn new(profile: &'static Profile, scripts: &dyn Scripts, seed: u64) -> Result<Self> {
        Self::starting(profile, profile.start, scripts, seed)
    }

    /// Starts with a chosen scenario. Use [`Machine::program`] for the original startup sequence.
    pub fn starting(
        profile: &'static Profile,
        start: &str,
        scripts: &dyn Scripts,
        seed: u64,
    ) -> Result<Self> {
        let scene = Scene {
            background: Background::Fill(0),
            characters: BTreeMap::new(),
            order: Vec::new(),
            page: Page::default(),
            box_hidden: false,
            clock: None,
            perspective: 0,
            effects: Vec::new(),
            music: None,
            ambience: None,
            section: 0,
            chapter: None,
        };
        let script = Arc::new(Script::parse(scripts.script(start)?).context("KID start script")?);
        // The original keeps `system.scr` in slot 1 from the start and after every
        // restart (Ever17 `0x40dd70`, `0x40e8f0`); stories far-call its routines. A game
        // without it leaves the slot empty, and a jump there fails with the slot's number.
        let mut loaded = BTreeMap::from([(0, (start.into(), script.clone()))]);
        if let Ok(system) = read("system", scripts) {
            loaded.insert(1, system);
        }
        Ok(Self {
            startup_depth: 0,
            native_store: None,
            checkpoint: None,
            restore_slot: None,
            profile,
            encoding: Encoding::default(),
            lenient: false,
            pressed: false,
            left_out: BTreeMap::new(),
            progress: Progress::default(),
            log: Vec::new(),
            state: State {
                run: Thread {
                    id: 1,
                    group: 0,
                    slot: 0,
                    script: script.clone(),
                    at: Position {
                        script: start.into(),
                        block: 0,
                        pc: 0,
                    },
                    calls: Vec::new(),
                    vars: BTreeMap::new(),
                    register: 0,
                    turns: None,
                    wait: 0,
                    halted: false,
                    ended: false,
                    second: None,
                },
                others: Vec::new(),
                front: 1,
                last_thread: 1,
                paused: BTreeSet::new(),
                talk: None,
                loaded,
                memory: vec![0; MEMORY],
                flags: BTreeSet::new(),
                random: seed | 1,
                choice: None,
                offered: true,
                page_done: true,
                shown: [0; 2],
                staged: None,
                next_voice: None,
                scene,
                guessed: None,
                pressed: false,
                keys: None,
                native: Native::default(),
            },
            events: Vec::new(),
            pending: None,
            now: 0,
            program: false,
            pointer: [2000; 2],
            buttons: 0,
            held: 0,
            playing: [false; 3],
            keys: native::Keys::default(),
        })
    }

    /// Starts with the program's own first script, `startup`, as *Ever17*'s program
    /// does (`0x42f330`): group 10 runs the routines of [`Profile::program`], with the
    /// settings that `0x416ce0` makes without `save_sys.dat`.
    pub fn program(profile: &'static Profile, scripts: &dyn Scripts, seed: u64) -> Result<Self> {
        ensure!(
            !profile.program.is_empty(),
            "the program's routines of {} have not been read",
            profile.name
        );
        let mut machine = Self::starting(profile, "startup", scripts, seed)?;
        machine.program = true;
        machine.program_boot();
        Ok(machine)
    }

    /// Takes over what outlives a playthrough.
    pub fn set_progress(&mut self, progress: Progress) {
        self.progress = progress;
        self.recall();
    }

    fn recall(&mut self) {
        for (address, value) in &self.progress.kept {
            if let Some(cell) = self.state.memory.get_mut(*address as usize) {
                *cell = *value;
            }
        }
    }

    /// Characters of the page that were there before the last stop.
    pub fn shown_before(&self) -> usize {
        self.state.shown[0]
    }

    pub fn scene(&self) -> &Scene {
        &self.state.scene
    }

    /// The open choice.
    pub(crate) fn in_conversation(&self) -> bool {
        self.state.talk.is_some()
    }

    pub fn choice(&self) -> Option<&Choice> {
        self.state
            .choice
            .as_ref()
            .filter(|choice| self.state.talk.is_none() && choice.picked.is_none())
    }

    pub fn memory(&self) -> &[i32] {
        &self.state.memory
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// For messages: script, block, position, and the conversation when inside one.
    pub fn position(&self) -> String {
        let at = &self.state.run.at;
        match self.state.talk {
            Some((talk, pc)) => format!("{} conversation {talk} at {pc:#x}", at.script),
            None => format!("{} block {} at {:#x}", at.script, at.block, at.pc),
        }
    }

    /// Whether the page the machine stopped at was already read before.
    pub fn page_was_read(&self) -> bool {
        self.page_key()
            .is_some_and(|key| self.progress.read.contains(&key))
    }

    /// Marks the current page as read.
    pub fn mark_read(&mut self) {
        self.progress.read.extend(self.page_key());
    }

    fn page_key(&self) -> Option<(String, u16, u32)> {
        self.state
            .talk
            .map(|(talk, pc)| (self.state.run.at.script.clone(), talk, pc))
    }

    /// Answers the open choice by the option's number, hidden ones counted.
    pub fn choose(&mut self, option: usize) -> Result<()> {
        ensure!(self.choice().is_some(), "no KID choice is open");
        let choice = self
            .state
            .choice
            .as_mut()
            .context("no KID choice is open")?;
        let (text, shown) = choice
            .options
            .get(option)
            .context("KID option does not exist")?;
        ensure!(*shown, "KID option {option} is hidden");
        self.log.push(Page {
            text: text.clone(),
            ..Page::default()
        });
        choice.picked = Some(u32::try_from(option)?);
        Ok(())
    }

    /// Runs the thread in front for up to `budget` instructions or tokens.
    pub fn run(&mut self, scripts: &dyn Scripts, budget: usize) -> Result<Stop> {
        self.state.run.wait = 0;
        self.state.pressed = self.pressed;
        self.state.keys = self.program_keys();
        let stop = self.steps(scripts, budget);
        self.pressed = false;
        self.state.pressed = false;
        self.note_guesses();
        if let Ok(Stop::Delay(ticks)) = &stop {
            self.state.run.wait = *ticks;
        }
        stop
    }

    fn steps(&mut self, scripts: &dyn Scripts, budget: usize) -> Result<Stop> {
        self.state.guessed = self.lenient.then(Vec::new);
        for _ in 0..budget {
            if let Some(stop) = self.pending.take() {
                return Ok(stop);
            }
            if self.choice().is_some() {
                return Ok(Stop::Choice);
            }
            if !self.state.ready(&self.state.run) && self.state.reader_free() {
                match self.next_front() {
                    None => return Ok(Stop::End),
                    Some(0) => {}
                    Some(ticks) => return Ok(Stop::Delay(ticks)),
                }
            }
            if let Some(stop) = self.step(scripts)? {
                return Ok(stop);
            }
        }
        Ok(Stop::Budget)
    }

    fn step(&mut self, scripts: &dyn Scripts) -> Result<Option<Stop>> {
        let stop = if self.state.talk.is_some() && self.state.run.id == self.state.front {
            self.talk_step()
        } else {
            self.event_step(scripts)
        };
        // A failed step leaves the position where it was.
        stop.with_context(|| format!("KID script {}", self.position()))
    }

    fn note_guesses(&mut self) {
        for what in self.state.guessed.take().unwrap_or_default() {
            *self.left_out.entry(what).or_default() += 1;
        }
    }

    /// The thread in front is over: the next one that can run takes its place. Returns
    /// how long that one still waits.
    fn next_front(&mut self) -> Option<i32> {
        let state = &mut self.state;
        let ready = (0..state.others.len()).filter(|at| state.ready(&state.others[*at]));
        let next = ready.min_by_key(|at| (state.others[*at].group, state.others[*at].id))?;
        std::mem::swap(&mut state.run, &mut state.others[next]);
        state.front = state.run.id;
        state.others.retain(|thread| !thread.ended);
        Some(std::mem::take(&mut state.run.wait))
    }

    fn program_keys(&self) -> Option<[i32; 3]> {
        let [x, y] = self.pointer;
        let pointer = x.wrapping_add(y << 16);
        self.program
            .then_some([self.buttons as i32, self.held as i32, pointer])
    }

    /// Whether there are threads behind the front, or a second program in front.
    pub fn has_threads(&self) -> bool {
        !self.state.others.is_empty() || self.state.run.flags() & flag::SECOND != 0
    }

    // Story scripts can enter the same audio waits as the startup threads.
    pub(crate) fn needs_tick(&self) -> bool {
        let program = &self.state.native.program;
        self.has_threads() || program.sound_fade != 0 || program.voice_fade != 0
    }

    /// `0x4270e0`: everything starts again from `startup`; what outlives a
    /// playthrough stays.
    fn restart(&mut self, scripts: &dyn Scripts) -> Result<()> {
        let fresh = Self::starting(self.profile, "startup", scripts, self.state.random)?;
        self.state = fresh.state;
        if self.program {
            self.program_boot();
        }
        self.pending = None;
        self.events
            .extend([Event::MusicStop, Event::SoundStop, Event::EffectStop]);
        Ok(())
    }

    /// Lets the threads behind the front run for one tick. Returns whether another
    /// thread came to the front, which [`Machine::run`] then goes on with. Call it
    /// while the front waits, but not during a movie.
    pub fn tick(&mut self, scripts: &dyn Scripts) -> Result<bool> {
        let front = self.state.front;
        self.state.keys = self.program_keys();
        self.state.run.wait = self.state.run.wait.saturating_sub(1).max(0);
        self.state.guessed = self.lenient.then(Vec::new);
        // `0x429960` frees them, `0x429a40` orders the rest by variable 4.
        let freed = |thread: &Thread| thread.flags() & flag::FREED != 0;
        self.state.others.retain(|thread| !freed(thread));
        let mut order: Vec<_> = self.state.others.iter().collect();
        let priority = |thread: &Thread| thread.vars.get(&field::PRIORITY).copied().unwrap_or(0);
        order.sort_by_key(|thread| (priority(thread), thread.group, thread.id));
        let order: Vec<_> = order.iter().map(|thread| thread.id).collect();
        self.program_tick();
        let mut result = order.into_iter().try_for_each(|id| self.turn(id, scripts));
        if result.is_ok() && self.state.ready(&self.state.run) {
            result = self.second_program(scripts);
        }
        self.note_guesses();
        self.state.others.retain(|thread| !thread.ended);
        result.map(|()| self.state.front != front)
    }

    /// One thread behind the front runs until it waits.
    fn turn(&mut self, id: i32, scripts: &dyn Scripts) -> Result<()> {
        let state = &mut self.state;
        let at = |state: &State, id| state.others.iter().position(|thread| thread.id == id);
        let Some(place) = at(state, id).filter(|at| state.ready(&state.others[*at])) else {
            return Ok(());
        };
        let thread = &mut state.others[place];
        thread.wait = thread.wait.saturating_sub(1).max(0);
        let waits = thread.wait > 0;
        if waits && thread.flags() & flag::SECOND == 0 {
            return Ok(());
        }
        std::mem::swap(&mut state.run, &mut state.others[place]);
        let back = state.others[place].id;
        let mut result = if waits {
            Ok(())
        } else {
            self.turn_steps(id, scripts)
        };
        if result.is_ok() && self.state.run.id == id {
            result = self.second_program(scripts);
        }
        let state = &mut self.state;
        // Otherwise this one, or one that it started, is in front now.
        if state.run.id == id && state.front != id {
            let place = at(state, back).context("KID thread is lost")?;
            std::mem::swap(&mut state.run, &mut state.others[place]);
        }
        result
    }

    fn turn_steps(&mut self, id: i32, scripts: &dyn Scripts) -> Result<()> {
        for _ in 0..TURN {
            let run = &self.state.run;
            if run.id != id || run.ended || run.halted || run.id == self.state.front {
                break;
            }
            match self.step(scripts)? {
                Some(Stop::Delay(ticks)) => {
                    self.state.run.wait = ticks.max(1);
                    break;
                }
                stop @ Some(Stop::Movie(_)) => self.pending = stop,
                // Pictures change at once; blending them would hold up the front.
                _ => {}
            }
        }
        Ok(())
    }

    /// The running thread needs the reader.
    fn come_to_front(&mut self) -> Result<()> {
        let state = &mut self.state;
        ensure!(
            state.run.id == state.front || state.reader_free(),
            "two KID threads want to show text"
        );
        state.front = state.run.id;
        Ok(())
    }

    fn start_thread(
        &mut self,
        group: i32,
        slot: i32,
        block: u32,
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let state = &mut self.state;
        ensure!(self.startup_depth < 32, "KID nested thread startup limit");
        ensure!(state.others.len() + 1 < MAX_THREADS, "too many KID threads");
        let (name, script) = state.slot(slot)?.clone();
        script.event(block as usize)?;
        let id = state
            .last_thread
            .checked_add(1)
            .context("KID thread number")?;
        state.last_thread = id;
        // Both get the other's handle (`0x426fc0`).
        state.run.vars.insert(7, id.wrapping_neg());
        state.others.push(Thread {
            id,
            group,
            slot,
            script,
            at: Position {
                script: name,
                block,
                pc: 0,
            },
            calls: Vec::new(),
            vars: BTreeMap::from([(7, state.run.id.wrapping_neg())]),
            register: 0,
            turns: None,
            wait: 0,
            halted: false,
            ended: false,
            second: None,
        });
        // It runs first, and then the one that started it.
        self.startup_depth += 1;
        let result = self.turn(id, scripts);
        self.startup_depth -= 1;
        result
    }

    /// A thread waits for a flag, or for good if there is nobody to change it.
    fn wait_for_flag(&mut self, flag: i32, at: Position) -> Result<Option<Stop>> {
        let state = &self.state;
        if !state.others.iter().any(|thread| state.ready(thread)) {
            self.unknown(format!("what changes flag {flag}"))?;
            return Ok(None);
        }
        self.state.run.at = at;
        Ok(Some(Stop::Delay(1)))
    }

    fn talk_step(&mut self) -> Result<Option<Stop>> {
        let (talk, pc) = self.state.talk.context("no KID conversation")?;
        let mut input = Cursor::new(self.state.run.script.talk(talk.into())?, pc as usize);
        if input.is_empty() || input.peek() == Some(0) {
            if let Some(choice) = &self.state.choice {
                ensure!(
                    choice.options.iter().any(|option| option.1),
                    "KID choice has no visible option"
                );
            }
            self.finish_page();
            self.state.talk = None;
            return Ok(None);
        }
        let token = code::token(self.profile, &mut input)?;
        let next = u32::try_from(input.at)?;
        let mut stop = None;
        match token {
            Token::Text(raw) => {
                self.start_page();
                if let Some(voice) = self.state.next_voice.take() {
                    self.voice(voice);
                }
                self.state
                    .scene
                    .page
                    .text
                    .push_str(&text::decode(&raw, self.encoding));
            }
            Token::NewLine => {
                if !self.state.page_done {
                    self.state.scene.page.text.push('\n');
                }
            }
            Token::Voice(name) => {
                self.start_page();
                self.voice(name);
            }
            Token::Wait => {
                self.stop_page();
                stop = Some(Stop::Text);
            }
            Token::Pause(ticks) => {
                let ticks = ticks.one(&mut self.state)?;
                self.stop_page();
                stop = Some(Stop::Pause(ticks));
            }
            Token::Page | Token::Section => self.finish_page(),
            Token::Large => {
                self.state.run.set(102, 3);
                self.start_page();
                self.state.scene.page.large = true;
            }
            Token::Condition(expr) => {
                self.state.offered = match expr.run(&mut self.state)?[..] {
                    [] => true,
                    [value] => value != 0,
                    _ => bail!("KID option condition has several values"),
                };
            }
            Token::Choice(id) => self.open_choice(Some(id))?,
            Token::Option {
                text,
                shown_if,
                number,
            } => {
                if self.state.choice.is_none() {
                    ensure!(number.is_some(), "KID option without a choice");
                    self.open_choice(None)?;
                }
                let shown = shown_if.map_or(Ok(1), |expr| expr.one(&mut self.state))? != 0
                    && std::mem::replace(&mut self.state.offered, true);
                let text = text::decode(&text, self.encoding);
                let choice = self
                    .state
                    .choice
                    .as_mut()
                    .context("KID option without a choice")?;
                ensure!(choice.picked.is_none(), "KID choice is already answered");
                choice.options.push((text, shown));
            }
            Token::Other(code, operands) => {
                if self.talk_control(code, &Args(&operands))? {
                    return Ok(Some(Stop::Delay(1)));
                }
            }
        }
        self.state.talk = Some((talk, next));
        Ok(stop)
    }

    // Never 7 0x410a78 and Ever17 0x4147bc. Thread fields below
    // are DWORD indices. True keeps the conversation byte PC on this
    // instruction so the scheduler can poll the voice or yield an empty slot.
    fn talk_control(&mut self, code: u8, args: &Args) -> Result<bool> {
        let state = &mut self.state;
        match code {
            5 => {
                let face = args.value(0, state)?;
                state.run.set(0x130 / 4, face);
                if self.profile == &crate::profile::NEVER7 {
                    // 0x41059a uses the second operand to index 0x430a94.
                    const PALETTE: [i32; 9] = [
                        0x887722, 0x775588, 0x778877, 0x558844, 0x8b99d4, 0x626c72, 0x5c989c,
                        0x65a2c4, 0xa36f6d,
                    ];
                    let index = args.value(1, state)?;
                    let color = PALETTE
                        .get(usize::try_from(index)?)
                        .context("KID text palette")?;
                    state.run.set(0x124 / 4, *color);
                } else {
                    state.flags.insert(0x151);
                }
            }
            6 | 7 => {
                let first = args.value(0, state)?;
                let second = args.value(1, state)?;
                let field = if code == 6 { 0x118 / 4 } else { 0x13c / 4 };
                state.run.set(field, first);
                state.run.set(field + 1, second);
            }
            8 | 0xf => return Ok(true),
            9 => {
                let value = args.value(0, state)?;
                state.run.set(0x138 / 4, value);
            }
            10 => {
                let color = args.value(0, state)?;
                state.run.set(0x148 / 4, i32::from(color != -1));
                if color != -1 {
                    state.run.set(0x124 / 4, color);
                }
            }
            0xc => return Ok(self.wait_for_voice()),
            0x10 => match args.number(0)? {
                // Both labels enter the same increment-only handler at 0x413d68.
                0 | 1 => {}
                2 | 3 => {
                    let (x, y) = if args.number(0)? == 2 {
                        (args.number(1)?, args.number(2)?)
                    } else {
                        (0, 0)
                    };
                    state.run.set(0x19c / 4, x.into());
                    state.run.set(0x1a0 / 4, y.into());
                }
                5 => state.memory[78] = args.value(1, state)?,
                6 => return Ok(self.wait_for_voice()),
                // 0x413fb7 clears a latch which has no reader in this build.
                7 => {}
                other => bail!("KID text format {other}"),
            },
            0x11 => {
                let size = args.number(0)?;
                state.run.set(0x198 / 4, size.into());
                self.start_page();
                self.state.scene.page.large = false;
            }
            0x12 => {
                let column = state.run.field(0x13c / 4);
                state.run.set(0x13c / 4, column.wrapping_add(15));
            }
            _ => self.unknown(format!("KID text control {code:02x}"))?,
        }
        Ok(false)
    }

    fn wait_for_voice(&self) -> bool {
        (self.playing[1]
            || self
                .events
                .iter()
                .any(|event| matches!(event, Event::Voice(_))))
            && self.buttons & 0x10 == 0
            && self.held & 0x40 == 0
            && !self.pressed
    }

    pub(crate) fn dialogue_color(&self) -> [u8; 4] {
        let thread = &self.state.run;
        if thread.field(0x148 / 4) == 0 {
            return [255; 4];
        }
        let [b, g, r, _] = thread.field(0x124 / 4).to_le_bytes();
        [r, g, b, 255]
    }

    fn open_choice(&mut self, id: Option<u16>) -> Result<()> {
        ensure!(
            self.state.choice.is_none(),
            "KID choice inside another choice"
        );
        self.state.choice = Some(Choice {
            id,
            options: Vec::new(),
            picked: None,
        });
        Ok(())
    }

    fn start_page(&mut self) {
        let scene = &mut self.state.scene;
        if std::mem::take(&mut self.state.page_done) {
            scene.page = Page::default();
            self.state.shown = [0; 2];
        }
        scene.box_hidden = false;
    }

    fn stop_page(&mut self) {
        let state = &mut self.state;
        let length = if state.page_done {
            0
        } else {
            state.scene.page.text.chars().count()
        };
        state.shown = [state.shown[1].min(length), length];
    }

    fn finish_page(&mut self) {
        if !std::mem::replace(&mut self.state.page_done, true) {
            let page = &mut self.state.scene.page;
            page.text.truncate(page.text.trim_end_matches('\n').len());
            self.log.push(page.clone());
            let extra = self.log.len().saturating_sub(MAX_LOG);
            self.log.drain(..extra);
        }
    }

    fn voice(&mut self, name: String) {
        self.events.push(Event::Voice(name.clone()));
        self.state.scene.page.voice = Some(name);
    }

    fn event_step(&mut self, scripts: &dyn Scripts) -> Result<Option<Stop>> {
        let at = self.state.run.at.clone();
        let mut input = Cursor::new(
            self.state.run.script.event(at.block as usize)?,
            at.pc as usize,
        );
        if input.is_empty() {
            self.jump(at.block + 1)?;
            return Ok(None);
        }
        let op = code::instruction_in(self.profile, &mut input, self.program)?;
        self.state.run.at.pc = u32::try_from(input.at)?;
        let number = op.code;
        let id = self.state.run.id;
        let result = self
            .perform(op, &at, scripts)
            .with_context(|| format!("instruction {number:04x}"));
        if result.is_err() && self.state.run.id == id {
            self.state.run.at = at;
        }
        result
    }

    fn jump(&mut self, block: u32) -> Result<()> {
        self.state.run.script.event(block as usize)?;
        (self.state.run.at.block, self.state.run.at.pc) = (block, 0);
        Ok(())
    }

    /// Replaces the script in the slot of the running thread.
    fn enter(&mut self, script: &str, block: u32, scripts: &dyn Scripts) -> Result<()> {
        let (name, parsed) = read(script, scripts)?;
        self.go(name.clone(), parsed.clone(), block)?;
        let slot = self.state.run.slot;
        self.state.loaded.insert(slot, (name, parsed));
        Ok(())
    }

    fn go(&mut self, script: String, parsed: Arc<Script>, block: u32) -> Result<()> {
        parsed.event(block as usize)?;
        self.state.run.script = parsed;
        self.state.run.at = Position {
            script,
            block,
            pc: 0,
        };
        Ok(())
    }

    fn call(&mut self) -> Result<()> {
        ensure!(
            self.state.run.calls.len() < MAX_CALLS,
            "KID calls are nested too deeply"
        );
        self.state
            .run
            .calls
            .push((Some(self.state.run.slot), self.state.run.at.clone()));
        Ok(())
    }

    /// Goes to another script and remembers this place.
    fn call_script(&mut self, script: &str, block: u32, scripts: &dyn Scripts) -> Result<()> {
        self.call()?;
        self.enter(script, block, scripts).inspect_err(|_| {
            self.state.run.calls.pop();
        })
    }

    /// Goes to a block of the script in a slot.
    fn far(&mut self, args: &Args, slot: usize, target: usize) -> Result<()> {
        let slot = args.value(slot, &mut self.state)?;
        let (name, script) = self.state.slot(slot)?.clone();
        self.go(name, script, args.number(target)?.into())?;
        self.state.run.slot = slot;
        Ok(())
    }

    /// The stop after a change of the picture; operand `number` says how it is blended.
    fn change(&mut self, args: &Args, number: Option<usize>) -> Result<Option<Stop>> {
        let mut transition = Transition::Fade;
        if let Some(at) = number {
            let number = args.value(at, &mut self.state)?;
            match find(self.profile.transitions, number) {
                Some(known) => transition = known,
                None => self.unknown(format!("look of transition {number}"))?,
            }
        }
        // A cut leaves the time to the next transition.
        let ticks = if transition == Transition::Cut {
            None
        } else {
            self.state.staged.take()
        };
        Ok(Some(Stop::Scene { transition, ticks }))
    }

    /// Something whose meaning is unknown: an error, or a note when lenient.
    fn unknown(&mut self, what: String) -> Result<()> {
        ensure!(self.lenient, "{what} is unknown");
        *self.left_out.entry(what).or_default() += 1;
        Ok(())
    }

    fn store_choice(&mut self, address: i32, id: Option<i32>) -> Result<()> {
        let choice = self
            .state
            .choice
            .clone()
            .context("no KID choice to store")?;
        ensure!(
            id.is_none_or(|id| choice.id.map(i32::from) == Some(id)),
            "KID choice {:?} was asked for as {id:?}",
            choice.id
        );
        let picked = choice.picked.context("KID choice is not answered")?;
        self.state
            .store(Space::Variable, address, i32::try_from(picked)?)?;
        self.state.choice = None;
        Ok(())
    }

    fn key_value(&self, mask: i32, kind: i32) -> i32 {
        let bits = match kind {
            0 => self.held,
            1 => self.buttons,
            2 => self.keys.repeat,
            _ => return mask,
        };
        i32::from((mask as u32 & bits) != 0 || (!self.program && self.pressed && mask != 0))
    }

    fn perform(
        &mut self,
        step: Instruction,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let args = Args(&step.args);
        let Some(op) = step.op else {
            ensure!(!step.ends, "meaning is unknown, operands {:?}", step.args);
            self.unknown(format!("meaning of instruction {:04x}", step.code))
                .with_context(|| format!("operands {:?}", step.args))?;
            return Ok(None);
        };
        let routine = self.is_routine(step.code);
        if !routine && self.profile.is_unconfirmed(step.code) {
            self.unknown(format!("meaning of instruction {:04x}", step.code))?;
        }
        let state = &mut self.state;
        match op {
            // Empty dispatch slots leave the PC unchanged. Yield to the host
            // instead of spinning inside the original dispatch loop.
            Op::System(crate::profile::System::Stall) => {
                state.run.at = begin.clone();
                return Ok(Some(Stop::Delay(1)));
            }
            Op::Mark => {}
            // A negative number reads as a thread in [`Space::Remote`].
            Op::Handle => state.run.store(7, state.run.id.wrapping_neg())?,
            // Stays here; other threads may still run.
            Op::End => {
                state.run.at.pc -= 2;
                state.run.halted = true;
            }
            Op::Exit => state.run.ended = true,
            Op::Yield => return Ok(Some(Stop::Delay(1))),
            Op::MovieDone => state.run.store(7, 0)?,
            Op::FlagOn(flag) => state.store(Space::Flag, flag, 1)?,
            Op::Thread {
                group,
                slot,
                target,
            } => {
                let (group, slot) = (args.value(group, state)?, args.value(slot, state)?);
                let block = args.number(target)?.into();
                self.start_thread(group, slot, block, scripts)?;
            }
            Op::Group { group, action } => {
                let (group, action) = (args.value(group, state)?, args.value(action, state)?);
                // `0x4296d0`
                match action {
                    0 => {
                        let others = state.others.iter_mut().chain([&mut state.run]);
                        others
                            .filter(|thread| thread.group == group)
                            .for_each(|thread| thread.ended = true);
                        state.set_group_bits(group, 0, flag::PAUSED)?;
                    }
                    1 => state.set_group_bits(group, flag::PAUSED, 0)?,
                    2 => state.set_group_bits(group, 0, flag::PAUSED)?,
                    3 => state.set_group_bits(group, 0, flag::VISIBLE)?,
                    4 => state.set_group_bits(group, flag::VISIBLE, 0)?,
                    5 => state.set_group_bits(group, flag::LATE, 0)?,
                    6 => state.set_group_bits(group, 0, flag::LATE)?,
                    _ => self.unknown(format!("action {action} on a thread group"))?,
                }
            }
            Op::Loop { target, count } => {
                let block = args.number(target)?;
                let left = match state.run.turns {
                    Some((running, left)) if running == block => left,
                    _ => args.value(count, state)?,
                };
                ensure!(left > 0, "KID loop of {left} turns");
                state.run.turns = (left > 1).then_some((block, left - 1));
                if left > 1 {
                    self.jump(block.into())?;
                }
            }
            Op::SetFlag(flag) => {
                let flag = args.value(flag, state)?;
                state.store(Space::Flag, flag, 1)?;
            }
            Op::ClearFlag(flag) => {
                let flag = args.value(flag, state)?;
                state.store(Space::Flag, flag, 0)?;
            }
            Op::FlagJump {
                wanted,
                flag,
                target,
            } => {
                let flag = args.value(flag, state)?;
                if (state.load(Space::Flag, flag)? != 0) == (args.number(wanted)? != 0) {
                    self.jump(args.number(target)?.into())?;
                }
            }
            Op::FlagWait { value, flag } => {
                let flag = args.value(flag, state)?;
                if (state.load(Space::Flag, flag)? != 0) == (args.number(value)? != 0) {
                    return self.wait_for_flag(flag, begin.clone());
                }
            }
            Op::KeyJump { buttons, target } => {
                let wanted = args.number(0)?;
                let mask = args.value(buttons, state)?;
                let kind = args.value(buttons + 1, state)?;
                if i32::from(wanted) == self.key_value(mask, kind) {
                    self.jump(args.number(target)?.into())?;
                }
            }
            Op::Own { index, value } => {
                let (index, value) = (args.value(index, state)?, args.value(value, state)?);
                state.store(Space::Thread, index, value)?;
            }
            Op::Jump(target) => self.jump(args.number(target)?.into())?,
            Op::JumpTable { index, table } => {
                let index =
                    usize::try_from(args.value(index, state)?).context("KID jump table index")?;
                let at = index.checked_mul(2).context("KID jump table index")?;
                let target =
                    bytes::u16(self.state.run.script.event(args.number(table)?.into())?, at)?;
                self.jump(target.into())?;
            }
            Op::JumpIf {
                wanted,
                value,
                target,
            } => {
                if (args.value(value, state)? != 0) == (args.number(wanted)? != 0) {
                    self.jump(args.number(target)?.into())?;
                }
            }
            Op::Call(target) => {
                let target = args.number(target)?.into();
                self.state.run.script.event(target)?;
                self.call()?;
                self.jump(u32::try_from(target)?)?;
            }
            Op::Return => {
                let (slot, back) = state
                    .run
                    .calls
                    .last()
                    .cloned()
                    .context("KID return without a call")?;
                let slot = slot
                    .or_else(|| {
                        state
                            .loaded
                            .iter()
                            .find(|(_, entry)| entry.0 == back.script)
                            .map(|(&slot, _)| slot)
                    })
                    .unwrap_or(state.run.slot);
                if slot != state.run.slot || back.script != state.run.at.script {
                    let script = match state.loaded.get(&slot) {
                        Some((name, script)) if *name == back.script => script.clone(),
                        _ => {
                            let entry = read(&back.script, scripts)?;
                            let script = entry.1.clone();
                            state.loaded.insert(slot, entry);
                            script
                        }
                    };
                    state.run.slot = slot;
                    state.run.script = script;
                }
                state.run.calls.pop();
                state.run.at = back;
            }
            Op::Load { slot, name } => {
                let slot = args.value(slot, state)?;
                let name = bytes::name(state.run.script.event(args.number(name)?.into())?)?;
                state.loaded.insert(slot, read(&name, scripts)?);
            }
            Op::FarJump { slot, target } => {
                self.far(&args, slot, target)?;
            }
            Op::FarCall { slot, target } => {
                self.call()?;
                self.far(&args, slot, target).inspect_err(|_| {
                    self.state.run.calls.pop();
                })?;
            }
            Op::Switch(value) => state.run.register = args.value(value, state)?,
            Op::Case { value, target } => {
                if args.value(value, state)? == state.run.register {
                    self.jump(args.number(target)?.into())?;
                }
            }
            Op::Store(expr) => {
                args.expr(expr)?.run(state)?;
                let kept = self.profile.kept.iter();
                let kept = kept.map(|at| (*at, self.state.memory[*at as usize]));
                self.progress
                    .kept
                    .extend(kept.filter(|(_, value)| *value != 0));
            }
            Op::Talk(talk) => {
                let talk = args.number(talk)?;
                state.run.script.talk(talk.into())?;
                self.come_to_front()?;
                if self.profile == &crate::profile::EVER17 {
                    // Both entries reset the font-size index at 0x426eb9.
                    self.state.run.set(0x198 / 4, 0);
                }
                self.state.talk = Some((talk, 0));
                self.state.page_done = true;
            }
            Op::Script(name) => self.enter(args.name(name)?, 0, scripts)?,
            // 0x415ed0 (Never 7), 0x41d470 (Ever17). The first
            // expression names the destination slot. Save both caller PC
            // and caller slot even if the same file is loaded twice.
            Op::System(crate::profile::System::CallScript) => {
                let slot = args.value(0, state)?;
                ensure!((0..127).contains(&slot), "KID load call slot {slot}");
                ensure!(state.run.calls.len() < 8, "KID load call stack overflow");
                let (name, script) = read(args.name(1)?, scripts)?;
                script.event(0)?;
                self.call()?;
                self.go(name.clone(), script.clone(), 0)?;
                self.state.loaded.insert(slot, (name, script));
                self.state.run.slot = slot;
            }
            Op::CallScript(name) => self.call_script(args.name(name)?, 0, scripts)?,
            Op::ChoiceResult { address, id } => {
                let address = args.value(address, state)?;
                let id = id.map(|id| args.value(id, state)).transpose()?;
                self.store_choice(address, id)?;
            }
            Op::Image {
                file,
                view,
                transition,
                keep,
            } => {
                let file = args.file(file, &state.run.script)?;
                let view = args.view(view, state)?;
                let stop = self.change(&args, transition)?;
                self.progress.images.insert(file.to_ascii_lowercase());
                if !keep {
                    self.clear_characters();
                }
                self.state.scene.background = Background::Image { file, view };
                return Ok(stop);
            }
            Op::Pan { view, ticks, scale } => {
                let to = args.view(view, state)?;
                let ticks = args.value(ticks, state)?.saturating_mul(scale);
                let Background::Image { view, .. } = &mut state.scene.background else {
                    return Ok(Some(Stop::Delay(ticks)));
                };
                return Ok(Some(Stop::Pan {
                    from: std::mem::replace(view, to),
                    ticks,
                }));
            }
            Op::Fill { color, transition } => {
                let color = args.value(color, state)?;
                ensure!(
                    find(self.profile.colors, color).is_some(),
                    "KID fill colour {color} is unknown"
                );
                let stop = self.change(&args, Some(transition))?;
                self.clear_characters();
                self.state.scene.background = Background::Fill(color);
                return Ok(stop);
            }
            Op::Characters { list, transition } => {
                let mut new = Vec::new();
                for character in list {
                    let slot = match character.slot {
                        Slot::Operand(at) => args.value(at, state)?,
                        Slot::Fixed(slot) => slot,
                    };
                    let file = args.file(character.file, &state.run.script)?;
                    let position = args.value(character.position, state)?;
                    new.push((slot, Character { file, position }));
                }
                let stop = self.change(&args, transition)?;
                self.state.scene.characters.extend(new);
                return Ok(stop);
            }
            Op::RemoveCharacter { slot, transition } => {
                let slot = args.value(slot, state)?;
                let stop = self.change(&args, transition)?;
                self.state.scene.characters.remove(&slot);
                return Ok(stop);
            }
            Op::RemoveCharacters { slots, transition } => {
                let slots = slots.map_or(Ok(-1), |at| args.value(at, state))?;
                let stop = self.change(&args, transition)?;
                self.state
                    .scene
                    .characters
                    .retain(|slot, _| slot & slots == 0);
                return Ok(stop);
            }
            Op::Order(first) => {
                let mut order = Vec::new();
                for at in first..first + 3 {
                    let index = args.value(at, state)?;
                    // 255 leaves a place empty.
                    if (0..3).contains(&index) {
                        order.push(1 << index);
                    }
                }
                state.scene.order = order;
            }
            Op::TransitionTime(ticks) => state.staged = Some(args.value(ticks, state)?),
            Op::HideBox => {
                state.scene.box_hidden = true;
                return Ok(Some(Stop::Scene {
                    transition: Transition::Fade,
                    ticks: None,
                }));
            }
            Op::Effect(number) => {
                let number = args.value(number, state)?;
                if (self.profile == &crate::profile::NEVER7 && matches!(number,0..=3|7..=11|25))
                    || (self.profile == &crate::profile::EVER17
                        && matches!(number, 7 | 11 | 25 | 37))
                {
                    return Ok(None);
                }
                // No general overlay for these system-thread effects. Keep
                // the native surface, cell, task flag and variable operations.
                if self.profile == &crate::profile::EVER17 && matches!(number,33..=36|38..=40|43) {
                    self.effect_start(number, scripts)?;
                    return Ok(None);
                }
                let look = find(self.profile.effects, number);
                if number == 0 && look.is_none() {
                    state.scene.effects.clear();
                    self.events.push(Event::EffectStop);
                    return Ok(None);
                }
                if look.is_none() {
                    self.unknown(format!("look of effect {number}"))?;
                }
                if matches!(
                    look,
                    Some(crate::profile::Effect::Map | crate::profile::Effect::MapRoute)
                ) {
                    self.map_start(number, false)?;
                }
                let lasting = look.is_none_or(|look| look.length().is_none());
                let running = &mut self.state.scene.effects;
                if lasting && !running.contains(&number) {
                    running.push(number);
                }
                self.events.push(Event::Effect(number));
            }
            Op::EffectStop(group) => {
                let group = args.value(group, state)?;
                let members = find(self.profile.groups, group);
                if members.is_none() {
                    self.unknown(format!("effect group {group}"))?;
                }
                let running = &mut self.state.scene.effects;
                let had_map = running.iter().any(|n| matches!(n, 48 | 49));
                match members.unwrap_or(Stops::All) {
                    Stops::All => running.clear(),
                    Stops::Only(members) => running.retain(|effect| !members.contains(effect)),
                }
                if had_map && !running.iter().any(|n| matches!(n, 48 | 49)) {
                    self.map_stop();
                }
                self.events.push(Event::EffectStop);
                if self.profile == &crate::profile::EVER17 && members.is_some() {
                    return self.effect_stop(group);
                }
            }
            Op::Clock(hour, minute) => {
                state.scene.clock = Some([args.value(hour, state)?, args.value(minute, state)?]);
            }
            Op::ClockVariables(hour, minute) => {
                let mut load = |at| state.load(Space::Variable, at);
                let clock = [load(hour)?, load(minute)?];
                state.scene.clock = Some(clock);
            }
            Op::Perspective(at) => state.scene.perspective = args.value(at, state)?,
            Op::Section(at) => state.scene.section = args.value(at, state)?,
            Op::Chapter(name) => state.scene.chapter = Some(args.name(name)?.to_owned()),
            // `0x427230` counts thread variable 6 down, which `01-19` may have set.
            Op::Delay(ticks) => {
                let ticks = args.value(ticks, state)?;
                let counter = state.run.load(field::DELAY).unwrap_or(0);
                let left = if counter <= 0 {
                    ticks & 0x3ff
                } else {
                    counter - 1
                };
                state.run.vars.insert(field::DELAY, 0);
                return Ok(Some(Stop::Delay(left)));
            }
            Op::System(crate::profile::System::TimerWait) => {
                let limit = args.value(0, state)? as u32;
                let elapsed = self.now.wrapping_sub(state.native.timer) as u32;
                if self.profile == &crate::profile::NEVER7 && self.buttons & 32 != 0 {
                    state.run.set(field::RESULT, 0);
                } else if elapsed < limit {
                    state.run.set(field::RESULT, elapsed as i32);
                    state.run.at = begin.clone();
                    return Ok(Some(Stop::Delay(1)));
                }
            }
            Op::System(
                key @ (crate::profile::System::TimedKey | crate::profile::System::WaitKey),
            ) => {
                let timed = key == crate::profile::System::TimedKey;
                let at = usize::from(timed);
                let limit = if timed { args.value(0, state)? } else { 1 };
                let mask = args.value(at, state)?;
                let kind = args.value(at + 1, state)?;
                let left = state.run.field(field::DELAY);
                let remaining = if self.key_value(mask, kind) != 0 {
                    0
                } else if timed && left > 0 {
                    left - 1
                } else {
                    limit
                };
                if timed {
                    self.state.run.set(field::DELAY, remaining);
                }
                if remaining > 0 {
                    self.state.run.at = begin.clone();
                    return Ok(Some(Stop::Delay(1)));
                }
            }
            Op::System(op) if self.profile == &crate::profile::NEVER7 => {
                return self.never7(op, &args, begin, scripts);
            }
            Op::System(crate::profile::System::TextBoxLook) if !routine => {
                let mode = args.value(0, state)?;
                match mode {
                    0..=2 => state.scene.perspective = mode,
                    3 => state.scene.box_hidden = false,
                    4 => state.scene.box_hidden = true,
                    _ => {}
                }
            }
            Op::System(crate::profile::System::ShowBox) => self.state.scene.box_hidden = false,
            Op::System(op) if routine => return self.routine(op, &args, begin, scripts),
            Op::System(op) => return self.system(op, &args, scripts),
            Op::Movie(name) => {
                let name = args.name(name)?.to_owned();
                if self.profile == &crate::profile::NEVER7 {
                    self.state.native.program.movie_data[0] = 1;
                }
                self.come_to_front()?;
                return Ok(Some(Stop::Movie(name)));
            }
            Op::Music { track, volume } => {
                let (track, volume) = (args.value(track, state)?, args.value(volume, state)?);
                state.scene.music = Some((track, volume));
                self.events.push(Event::Music { track, volume });
            }
            Op::MusicStop => {
                state.scene.music = None;
                self.events.push(Event::MusicStop);
            }
            Op::Sound { name, channel } => {
                let name = args.name(name)?.to_owned();
                let (channel, volume) = match channel {
                    Some(at) => (args.value(at, state)?, args.value(at + 1, state)?),
                    None => (1, 100),
                };
                let looping = channel == 0
                    && self
                        .profile
                        .loop_ending
                        .is_some_and(|end| name.ends_with(end));
                if looping {
                    state.scene.ambience = Some((name.clone(), volume));
                }
                self.events.push(Event::Sound {
                    name,
                    volume,
                    looping,
                });
            }
            Op::SoundStop => {
                state.scene.ambience = None;
                self.events.push(Event::SoundStop);
            }
            Op::Voice(name) => state.next_voice = Some(args.name(name)?.to_owned()),
            Op::Wallpaper(file) => {
                let file = args.file(file, &state.run.script)?;
                self.events.push(Event::Wallpaper(file));
            }
        }
        Ok(None)
    }

    fn clear_characters(&mut self) {
        self.state.scene.characters.clear();
        self.state.scene.order.clear();
    }

    /// Writes the playthrough. This is not the original save format, which is unknown.
    pub fn save(&self) -> Vec<u8> {
        let state = &self.state;
        let mut out = Writer(SAVE.to_vec());
        out.text(self.profile.name);
        out.thread(&state.run);
        out.number(state.others.len() as i32);
        state.others.iter().for_each(|thread| out.thread(thread));
        out.number(state.front);
        out.number(state.last_thread);
        out.number(state.paused.len() as i32);
        state.paused.iter().for_each(|group| out.number(*group));
        out.option(state.talk.as_ref(), |out, (talk, pc)| {
            out.number(i32::from(*talk));
            out.number(*pc as i32);
        });
        out.number(state.loaded.len() as i32);
        for (slot, (name, _)) in &state.loaded {
            out.number(*slot);
            out.text(name);
        }
        state.memory.iter().for_each(|value| out.number(*value));
        out.number(state.flags.len() as i32);
        state.flags.iter().for_each(|flag| out.number(*flag));
        out.0.extend(state.random.to_le_bytes());
        out.option(state.choice.as_ref(), |out, choice| {
            out.option(choice.id.as_ref(), |out, id| out.number(i32::from(*id)));
            out.option(choice.picked.as_ref(), |out, picked| {
                out.number(*picked as i32)
            });
            out.number(choice.options.len() as i32);
            for (text, shown) in &choice.options {
                out.text(text);
                out.0.push(u8::from(*shown));
            }
        });
        out.0.push(u8::from(state.offered));
        out.0.push(u8::from(state.page_done));
        out.option(state.staged.as_ref(), |out, ticks| out.number(*ticks));
        out.option(state.next_voice.as_ref(), |out, name| out.text(name));
        let scene = &state.scene;
        match &scene.background {
            Background::Fill(color) => {
                out.0.push(0);
                out.number(*color);
            }
            Background::Image { file, view } => {
                out.0.push(1);
                out.text(file);
                out.option(view.as_ref(), |out, view| {
                    view.iter().for_each(|v| out.number(*v))
                });
            }
        }
        out.number(scene.characters.len() as i32);
        for (slot, character) in &scene.characters {
            out.number(*slot);
            out.text(&character.file);
            out.number(character.position);
        }
        out.number(scene.order.len() as i32);
        scene.order.iter().for_each(|slot| out.number(*slot));
        out.text(&scene.page.text);
        out.0.push(u8::from(scene.page.large));
        out.option(scene.page.voice.as_ref(), |out, name| out.text(name));
        out.0.push(u8::from(scene.box_hidden));
        out.option(scene.clock.as_ref(), |out, clock| {
            clock.iter().for_each(|v| out.number(*v))
        });
        out.number(scene.perspective);
        out.number(scene.effects.len() as i32);
        scene.effects.iter().for_each(|effect| out.number(*effect));
        out.option(scene.music.as_ref(), |out, (track, volume)| {
            out.number(*track);
            out.number(*volume);
        });
        out.option(scene.ambience.as_ref(), |out, (name, volume)| {
            out.text(name);
            out.number(*volume);
        });
        out.number(scene.section);
        out.option(scene.chapter.as_ref(), |out, name| out.text(name));
        state.native.save(&mut out);
        // Persist only the final bytes changed in each live slot.
        let mut modified = BTreeMap::new();
        for (&slot, (name, script)) in &state.loaded {
            if !script.writes.is_empty() {
                modified.insert((slot, name), script);
            }
        }
        for thread in std::iter::once(&state.run).chain(&state.others) {
            if !thread.script.writes.is_empty() {
                modified.insert((thread.slot, &thread.at.script), &thread.script);
            }
        }
        out.number(modified.len() as i32);
        for ((slot, name), script) in modified {
            out.number(slot);
            out.text(name);
            out.number(script.writes.len() as i32);
            for &offset in &script.writes {
                out.number(offset as i32);
                out.number(script.number(offset).expect("validated script write"));
            }
        }
        out.0
    }

    /// Replaces the playthrough; on an error nothing changes.
    pub fn load(&mut self, data: &[u8], scripts: &dyn Scripts) -> Result<()> {
        ensure!(
            data.starts_with(SAVE) || data.starts_with(PREVIOUS_SAVE),
            "not a save of this KID engine version"
        );
        let mut input = Reader(Cursor::new(data, SAVE.len()));
        ensure!(
            input.text()? == self.profile.name,
            "the save belongs to another KID game"
        );
        let current = data.starts_with(SAVE);
        let threads = |input: &mut Reader| input.thread(scripts, current);
        let run = threads(&mut input)?;
        let others = input.list(MAX_THREADS, threads)?;
        let front = input.number()?;
        ensure!(front == run.id, "KID save has no thread in front");
        let last_thread = input.number()?;
        let paused = input.list(256, Reader::number)?;
        let talk = input.option(|input| {
            Ok((
                u16::try_from(input.number()?)?,
                u32::try_from(input.number()?)?,
            ))
        })?;
        let loaded = input.list(256, |input| {
            Ok((input.number()?, read(&input.text()?, scripts)?))
        })?;
        let memory = (0..MEMORY).map(|_| input.number()).collect::<Result<_>>()?;
        let flags = input.list(FLAGS as usize, Reader::number)?;
        ensure!(
            flags.iter().all(|flag| (0..FLAGS).contains(flag)),
            "KID save flag"
        );
        let random = u64::from_le_bytes(input.0.take(8)?.try_into()?);
        ensure!(random != 0, "KID save has no random state");
        let choice = input.option(|input| {
            Ok(Choice {
                id: input.option(|input| Ok(u16::try_from(input.number()?)?))?,
                picked: input.option(|input| Ok(u32::try_from(input.number()?)?))?,
                options: input.list(256, |input| Ok((input.text()?, input.flag()?)))?,
            })
        })?;
        let (offered, page_done) = (input.flag()?, input.flag()?);
        let staged = input.option(Reader::number)?;
        let next_voice = input.option(Reader::text)?;
        let background = if input.flag()? {
            let file = input.text()?;
            let view = |input: &mut Reader| {
                Ok([
                    input.number()?,
                    input.number()?,
                    input.number()?,
                    input.number()?,
                ])
            };
            Background::Image {
                file,
                view: input.option(view)?,
            }
        } else {
            Background::Fill(input.number()?)
        };
        let characters = input.list(256, |input| {
            let slot = input.number()?;
            Ok((
                slot,
                Character {
                    file: input.text()?,
                    position: input.number()?,
                },
            ))
        })?;
        let order = input.list(3, Reader::number)?;
        let page = Page {
            text: input.text()?,
            large: input.flag()?,
            voice: input.option(Reader::text)?,
        };
        let scene = Scene {
            background,
            characters: characters.into_iter().collect(),
            order,
            page,
            box_hidden: input.flag()?,
            clock: input.option(|input| Ok([input.number()?, input.number()?]))?,
            perspective: input.number()?,
            effects: input.list(256, Reader::number)?,
            music: input.option(|input| Ok((input.number()?, input.number()?)))?,
            ambience: input.option(|input| Ok((input.text()?, input.number()?)))?,
            section: input.number()?,
            chapter: input.option(Reader::text)?,
        };
        let native = Native::load(&mut input)?;
        if let Some((talk, _)) = talk {
            run.script.talk(talk.into())?;
        }
        let length = if page_done {
            0
        } else {
            scene.page.text.chars().count()
        };
        let mut restored = State {
            run,
            others,
            front,
            last_thread,
            paused: paused.into_iter().collect(),
            talk,
            loaded: loaded.into_iter().collect(),
            memory,
            flags: flags.into_iter().collect(),
            random,
            choice,
            offered,
            page_done,
            shown: [length; 2],
            staged,
            next_voice,
            scene,
            guessed: None,
            pressed: false,
            keys: None,
            native,
        };
        if current {
            let count = usize::try_from(input.number()?)?;
            ensure!(
                count <= restored.loaded.len() + restored.others.len() + 1,
                "KID save script count"
            );
            for _ in 0..count {
                let slot = input.number()?;
                let name = input.text()?;
                let mut script = restored
                    .loaded
                    .get(&slot)
                    .filter(|(key, _)| key == &name)
                    .map(|(_, script)| script)
                    .or_else(|| {
                        std::iter::once(&restored.run)
                            .chain(&restored.others)
                            .find(|t| t.slot == slot && t.at.script == name)
                            .map(|t| &t.script)
                    })
                    .context("KID save script slot missing")?
                    .clone();
                let count = usize::try_from(input.number()?)?;
                ensure!(count <= 1 << SLOT_SHIFT, "KID save script write count");
                for _ in 0..count {
                    let offset = usize::try_from(input.number()?)?;
                    Arc::make_mut(&mut script).write_number(offset, input.number()?)?;
                }
                restored.replace_script(slot, &name, script);
            }
        }
        ensure!(input.0.is_empty(), "KID save has extra data");
        self.state = restored;
        self.pending = None;
        // Endings seen since then stay seen.
        self.recall();
        self.log.clear();
        let scene = &self.state.scene;
        self.events = vec![Event::EffectStop];
        let replay = self.state.native.replay();
        self.events.extend(replay.into_iter().map(Event::Surface));
        self.events
            .extend(scene.effects.iter().map(|effect| Event::Effect(*effect)));
        let music = scene.music;
        let music = music.map(|(track, volume)| Event::Music { track, volume });
        self.events.push(music.unwrap_or(Event::MusicStop));
        if let Some((name, volume)) = scene.ambience.clone() {
            self.events.push(Event::Sound {
                name,
                volume,
                looping: true,
            });
        }
        Ok(())
    }
}

/// Reads a script by the name scripts use.
fn read(name: &str, scripts: &dyn Scripts) -> Result<(String, Arc<Script>)> {
    let name = name.to_ascii_lowercase();
    let script = Script::parse(scripts.script(&name)?).with_context(|| name.clone())?;
    Ok((name, Arc::new(script)))
}

impl Progress {
    pub fn save(&self) -> Vec<u8> {
        let mut out = Writer(PROGRESS.to_vec());
        out.number(self.read.len() as i32);
        for (script, talk, pc) in &self.read {
            out.text(script);
            out.number(i32::from(*talk));
            out.number(*pc as i32);
        }
        out.number(self.images.len() as i32);
        self.images.iter().for_each(|image| out.text(image));
        out.number(self.kept.len() as i32);
        for (address, value) in &self.kept {
            out.number(*address);
            out.number(*value);
        }
        out.0
    }

    pub fn load(data: &[u8]) -> Result<Self> {
        ensure!(data.starts_with(PROGRESS), "not KID progress data");
        let mut input = Reader(Cursor::new(data, PROGRESS.len()));
        let read = input.list(1 << 20, |input| {
            Ok((
                input.text()?,
                u16::try_from(input.number()?)?,
                u32::try_from(input.number()?)?,
            ))
        })?;
        let images = input.list(1 << 16, Reader::text)?;
        let kept = input.list(MEMORY, |input| Ok((input.number()?, input.number()?)))?;
        ensure!(
            kept.iter().all(|(at, _)| (0..MEMORY as i32).contains(at)),
            "KID progress variable"
        );
        ensure!(input.0.is_empty(), "KID progress has extra data");
        Ok(Self {
            read: read.into_iter().collect(),
            images: images.into_iter().collect(),
            kept: kept.into_iter().collect(),
        })
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, value: i32) {
        self.0.extend(value.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.number(text.len() as i32);
        self.0.extend(text.as_bytes());
    }

    fn option<T>(&mut self, value: Option<&T>, write: impl FnOnce(&mut Self, &T)) {
        self.0.push(u8::from(value.is_some()));
        if let Some(value) = value {
            write(self, value);
        }
    }

    fn thread(&mut self, thread: &Thread) {
        self.number(thread.id);
        self.number(thread.group);
        self.number(thread.slot);
        self.position(&thread.at);
        self.number(thread.calls.len() as i32);
        for (slot, call) in &thread.calls {
            self.option(slot.as_ref(), |out, slot| out.number(*slot));
            self.position(call);
        }
        self.number(thread.vars.len() as i32);
        for (address, value) in &thread.vars {
            self.number(*address);
            self.number(*value);
        }
        self.number(thread.register);
        self.option(thread.turns.as_ref(), |out, (block, left)| {
            out.number(i32::from(*block));
            out.number(*left);
        });
        self.number(thread.wait);
        self.0
            .extend([u8::from(thread.halted), u8::from(thread.ended)]);
        self.option(thread.second.as_ref(), Writer::position);
    }

    fn position(&mut self, position: &Position) {
        self.text(&position.script);
        self.number(position.block as i32);
        self.number(position.pc as i32);
    }
}

struct Reader<'a>(Cursor<'a>);

impl Reader<'_> {
    fn number(&mut self) -> Result<i32> {
        Ok(self.0.u32()? as i32)
    }

    fn flag(&mut self) -> Result<bool> {
        match self.0.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            value => bail!("KID save flag is {value}"),
        }
    }

    fn text(&mut self) -> Result<String> {
        let length = usize::try_from(self.number()?)?;
        Ok(String::from_utf8(self.0.take(length)?.to_vec())?)
    }

    fn option<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<Option<T>> {
        if self.flag()? {
            read(self).map(Some)
        } else {
            Ok(None)
        }
    }

    fn list<T>(&mut self, most: usize, read: impl Fn(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let count = usize::try_from(self.number()?)?;
        ensure!(count <= most, "KID save list of {count} entries");
        (0..count).map(|_| read(self)).collect()
    }

    fn thread(&mut self, scripts: &dyn Scripts, current: bool) -> Result<Thread> {
        let (id, group, slot) = (self.number()?, self.number()?, self.number()?);
        let at = self.position()?;
        let script = read(&at.script, scripts)?.1;
        script.event(at.block as usize)?;
        Ok(Thread {
            id,
            group,
            slot,
            script,
            at,
            calls: self.list(MAX_CALLS, |input| {
                let slot = if current {
                    input.option(Reader::number)?
                } else {
                    None
                };
                Ok((slot, input.position()?))
            })?,
            vars: self
                .list(THREAD as usize, |input| {
                    Ok((input.number()?, input.number()?))
                })?
                .into_iter()
                .collect(),
            register: self.number()?,
            turns: self.option(|input| Ok((u16::try_from(input.number()?)?, input.number()?)))?,
            wait: self.number()?,
            halted: self.flag()?,
            ended: self.flag()?,
            second: self.option(Reader::position)?,
        })
    }

    fn position(&mut self) -> Result<Position> {
        Ok(Position {
            script: self.text()?,
            block: u32::try_from(self.number()?)?,
            pc: u32::try_from(self.number()?)?,
        })
    }
}
