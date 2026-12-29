// SPDX-License-Identifier: MPL-2.0
//! Does what scripts ask for: keeps the stage, the current line, choices and waits, and
//! passes sound and movies on as [`Request`]s.
//!
//! Time runs in ticks of a sixtieth of a second, so a script that counts pictures takes
//! as long on every host.

use crate::{
    animation::{Animation, Playing},
    functions::{self, Call, Function, Functions, Support},
    profile::Profile,
    stage::{
        self, Bitmap, Calendar, Character, Flash, Glide, HEIGHT, Picture, Role, Shake, Stage,
        TICKS_PER_SECOND, WHOLE, WIDTH, Way,
    },
    vm::{Machine, Scripts, State as MachineState, Step, Value},
    weather::{Kind, Strength, Weather},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Items of a program per tick, far more than any scene needs without waiting.
const BUDGET: usize = 2_000_000;
/// Ticks that are made up for after a gap.
const CATCH_UP: u64 = 15;
pub const FLAGS: usize = 1024;
/// Music sets the flag of its number from here on.
pub const MUSIC_FLAGS: usize = 100;
const LOG: usize = 300;
/// A character image number that removes the character.
const NOBODY: i32 = 4000;
/// Ticks that a character takes to appear if the script does not say.
const APPEAR: i32 = 15;
/// Ticks of the card with the date.
const CARD: u64 = 120;
/// The softness of a pattern's edge if the script does not say, as in the shader that
/// comes with *White Album 2*.
const SOFT: f32 = 0.2;
/// The speed of a shake if the script does not say, and the size of what turns on.
const SWING: i32 = 256;
const FULL: i32 = 4096;
/// Voices that can sound together.
pub const VOICES: i32 = 8;
/// The name that copies the background into a slot.
const COPY: &str = "back";

/// The files that a script can name, and its texts.
pub trait Library: Scripts {
    fn functions(&self) -> &Functions;
    fn profile(&self) -> &'static Profile;
    /// Whether a folder of the game has a file.
    fn has(&self, folder: &str, name: &str) -> bool;
    fn has_movie(&self, name: &str) -> bool;
    /// A text of a script without markup, for file names.
    fn name(&self, script: &str, text: u32) -> String;
    /// First values of the variables that all scripts share.
    fn globals(&self) -> Vec<Value>;
    /// Nothing when the file is not there.
    fn animation(&self, folder: &str, name: &str) -> Result<Option<Animation>>;
}

/// Sound and movies, for the host. Volumes are 0 to 255 as scripts give them, times in
/// ticks.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// A piece that plays already goes on, with the new volume.
    Music {
        piece: i32,
        volume: i32,
        fade: u64,
        looping: bool,
    },
    MusicVolume {
        volume: i32,
        fade: u64,
    },
    MusicStop {
        fade: u64,
    },
    /// Music next to the music, in a stream from 1 on.
    Stream(u32, Tune),
    /// Holds the music, or lets it go on.
    MusicPause(bool),
    /// Without a channel it plays next to all others.
    Sound {
        channel: Option<i32>,
        sound: i32,
        volume: i32,
        fade: u64,
        looping: bool,
    },
    /// A sound that comes from a side: -100 left, 100 right.
    Noise {
        sound: i32,
        volume: i32,
        side: i32,
    },
    SoundVolume {
        channel: i32,
        volume: i32,
        fade: u64,
    },
    SoundStop {
        channel: i32,
        fade: u64,
    },
    Voice(Speech),
    VoiceVolume {
        channel: i32,
        volume: i32,
        fade: u64,
    },
    VoiceStop {
        channel: i32,
        fade: u64,
    },
    /// Call [`Engine::movie_done`] afterwards.
    Movie(String),
}

/// What a stream of its own is to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tune {
    Play {
        piece: i32,
        volume: i32,
        fade: u64,
        looping: bool,
    },
    Volume {
        volume: i32,
        fade: u64,
    },
    Stop {
        fade: u64,
    },
}

/// Names a voice file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    pub scene: i32,
    pub line: i32,
    pub who: i32,
}

/// How a voice is to sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Speech {
    pub voice: Voice,
    pub channel: i32,
    pub volume: i32,
    pub looping: bool,
}

/// A line of text on the screen or in the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub script: String,
    pub text: u32,
    pub speaker: Option<u32>,
    pub voice: Option<Voice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Wait {
    /// For the reader to go on after a line.
    Reader,
    /// For any key.
    Key,
    Choice,
    Movie,
    /// Until a tick. The reader can cut it short.
    Until(u64),
    /// Until a tick, whatever the reader does.
    Frame(u64),
    Sound(i32),
    Voice(i32),
    Music,
    /// For the animation of a slot.
    Animation(i32),
    /// For the movie in a slot.
    Picture(i32),
    /// For the last flakes to go.
    Weather,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Skip {
    #[default]
    Off,
    /// Stops at text that was not read before.
    Read,
    All,
}

/// What plays on and has to start again after loading.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sounding {
    /// Piece and volume.
    pub music: Option<(i32, i32)>,
    pub music_held: bool,
    /// Sound and volume of each channel that repeats.
    pub loops: BTreeMap<i32, (i32, i32)>,
}

/// Everything about a running story but the machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Live {
    now: u64,
    timer: u64,
    wait: Option<Wait>,
    stage: Stage,
    line: Option<Line>,
    speaker: Option<u32>,
    page: Vec<Line>,
    /// The next line starts a page.
    page_over: bool,
    novel: bool,
    voice_scene: i32,
    voice: Option<Speech>,
    choices: Vec<u32>,
    demo: Option<u64>,
    sounding: Sounding,
    /// Until when the volumes of the music and of channels change.
    music_fades: u64,
    sound_fades: BTreeMap<i32, u64>,
    replay: i32,
    /// State of the random numbers.
    random: u64,
    /// Numbers the movies in slots.
    #[serde(default)]
    movies: u64,
}

/// All that a save slot has to keep.
#[derive(Serialize, Deserialize)]
struct Saved {
    machine: MachineState,
    story: Live,
}

/// What outlives a playthrough.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub flags: Vec<i32>,
    /// Texts that were read, by script.
    pub read: BTreeMap<String, BTreeSet<u32>>,
    /// Names of event pictures that were shown.
    pub seen: BTreeSet<String>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            flags: vec![0; FLAGS],
            read: BTreeMap::new(),
            seen: BTreeSet::new(),
        }
    }
}

impl Progress {
    pub fn flag(&self, index: usize) -> bool {
        self.flags.get(index).is_some_and(|flag| *flag != 0)
    }

    pub fn has_read(&self, line: &Line) -> bool {
        let texts = self.read.get(&line.script);
        texts.is_some_and(|texts| texts.contains(&line.text))
    }
}

pub struct Engine {
    machine: Machine,
    state: Live,
    pub progress: Progress,
    pub log: Vec<Line>,
    pub skip: Skip,
    /// Goes on past functions of unknown name, and notes them in [`Engine::problems`].
    pub lenient: bool,
    /// What was left out or is not certain, each once.
    pub problems: BTreeSet<String>,
    requests: Vec<Request>,
    /// What the host is playing: channels, voice, music.
    pub sounds: BTreeSet<i32>,
    /// Channels of voices that do not repeat.
    pub voices: BTreeSet<i32>,
    pub music_on: bool,
    /// Movies in slots that still play, by their numbers.
    pub movies: BTreeSet<u64>,
    /// Counts the lines that came up.
    pub messages: u64,
    /// The reader pressed something since the last tick.
    pressed: bool,
    ended: bool,
    /// Left over time in milliseconds times [`TICKS_PER_SECOND`].
    rest: u64,
}

/// A function's arguments. What a script leaves out has the game's own default, or 0.
struct Arguments<'a> {
    values: Vec<Value>,
    library: &'a dyn Library,
    script: String,
}

impl Arguments<'_> {
    fn value(&self, index: usize) -> Value {
        self.values.get(index).copied().unwrap_or(Value::ZERO)
    }

    fn int(&self, index: usize) -> i32 {
        self.value(index).int()
    }

    /// An argument that this engine knows a default for.
    fn or(&self, index: usize, default: i32) -> i32 {
        self.values.get(index).map_or(default, |value| value.int())
    }

    fn number(&self, index: usize) -> f32 {
        self.value(index).number() as f32
    }

    fn numbers<const N: usize>(&self, first: usize) -> [f32; N] {
        std::array::from_fn(|i| self.number(first + i))
    }

    fn text(&self, index: usize) -> Option<u32> {
        match self.value(index) {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    /// A text as a name. Scripts may also give a number.
    fn name(&self, index: usize) -> String {
        match self.value(index) {
            Value::Text(text) => self.library.name(&self.script, text).trim().to_owned(),
            Value::Int(0) | Value::Float(_) => String::new(),
            Value::Int(number) if number < 0 => String::new(),
            Value::Int(number) => number.to_string(),
        }
    }

    fn ticks(&self, index: usize) -> u64 {
        span(self.int(index))
    }

    fn channel(&self, index: usize) -> i32 {
        self.int(index).clamp(0, VOICES - 1)
    }
}

/// What a function leaves behind.
enum Done {
    Value(Value),
    /// Its result comes when the wait is over.
    Wait(Wait),
    /// The machine went somewhere else and needs no result now.
    Moved,
}

/// Ticks as scripts give them. Two negative numbers stand for usual lengths.
fn span(ticks: i32) -> u64 {
    match ticks {
        -1 => 15,
        -2 => 30,
        _ => ticks.max(0) as u64,
    }
}

const NOTHING: Result<Done> = Ok(Done::Value(Value::ZERO));

fn ticks(milliseconds: i32) -> u64 {
    (milliseconds.max(0) as u64 * TICKS_PER_SECOND).div_ceil(1000)
}

impl Engine {
    /// Starts at a script. `replay` is the number of a replayed scene, or 0.
    pub fn new(
        library: &dyn Library,
        script: &str,
        replay: i32,
        progress: Progress,
        seed: u64,
    ) -> Result<Self> {
        let program = library.program(script)?;
        let program = program.with_context(|| format!("there is no script {script}"))?;
        let machine = Machine::new(program, library.globals());
        let mut engine = Self::with(machine, progress);
        engine.state.replay = replay;
        engine.state.random = seed;
        Ok(engine)
    }

    fn with(machine: Machine, progress: Progress) -> Self {
        Self {
            machine,
            state: Live::default(),
            progress,
            log: Vec::new(),
            skip: Skip::Off,
            lenient: false,
            problems: BTreeSet::new(),
            requests: Vec::new(),
            sounds: BTreeSet::new(),
            voices: BTreeSet::new(),
            music_on: false,
            movies: BTreeSet::new(),
            messages: 0,
            pressed: false,
            ended: false,
            rest: 0,
        }
    }

    /// The state, for a save slot.
    pub fn save(&self) -> Result<Vec<u8>> {
        ensure!(self.can_save(), "cannot save here");
        let saved = Saved {
            machine: self.machine.state.clone(),
            story: self.state.clone(),
        };
        Ok(serde_json::to_vec(&saved)?)
    }

    /// Goes on from a saved state, and asks for the sounds that were on.
    pub fn load(data: &[u8], library: &dyn Library, progress: Progress) -> Result<Self> {
        let saved: Saved = serde_json::from_slice(data).context("a damaged save slot")?;
        let machine = Machine::restore(saved.machine, library)?;
        let mut engine = Self::with(machine, progress);
        engine.state = saved.story;
        engine.state.stage.finish();
        engine.log.extend(engine.state.page.iter().cloned());
        if let Some((piece, volume)) = engine.state.sounding.music {
            engine.requests.push(Request::Music {
                piece,
                volume,
                fade: 0,
                looping: true,
            });
        }
        if engine.state.sounding.music_held {
            engine.requests.push(Request::MusicPause(true));
        }
        for (channel, (sound, volume)) in &engine.state.sounding.loops {
            engine.requests.push(Request::Sound {
                channel: Some(*channel),
                sound: *sound,
                volume: *volume,
                fade: 0,
                looping: true,
            });
        }
        Ok(engine)
    }

    /// While the reader decides, except in a replayed scene.
    pub fn can_save(&self) -> bool {
        self.state.replay == 0 && matches!(self.state.wait, Some(Wait::Reader | Wait::Choice))
    }

    pub fn stage(&self) -> &Stage {
        &self.state.stage
    }

    pub fn now(&self) -> u64 {
        self.state.now
    }

    pub fn wait(&self) -> Option<&Wait> {
        self.state.wait.as_ref()
    }

    /// The line in the message window.
    pub fn line(&self) -> Option<&Line> {
        self.state.line.as_ref()
    }

    /// The lines of the page, if text covers the whole screen.
    pub fn page(&self) -> Option<&[Line]> {
        self.state.novel.then_some(&self.state.page)
    }

    /// Starts a page with the current line, since the last one is full.
    pub fn turn_page(&mut self) {
        let page = &mut self.state.page;
        page.drain(..page.len().saturating_sub(1));
    }

    /// The texts to choose from.
    pub fn choices(&self) -> &[u32] {
        match self.state.wait {
            Some(Wait::Choice) => &self.state.choices,
            _ => &[],
        }
    }

    /// Ticks after which lines go on by themselves, if a script wants that.
    pub fn demo(&self) -> Option<u64> {
        self.state.demo
    }

    pub fn script(&self) -> &str {
        self.machine.script()
    }

    pub fn position(&self) -> String {
        self.machine.position()
    }

    pub fn replay(&self) -> i32 {
        self.state.replay
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn movie_done(&mut self) {
        self.finish_if(|wait| *wait == Wait::Movie);
    }

    /// The reader takes a choice, counted from 0.
    pub fn choose(&mut self, index: usize) {
        if index < self.choices().len() {
            self.state.choices.clear();
            self.done(Value::Int(index as i32));
        }
    }

    /// The reader goes on: past the line, or past what a script waits for.
    pub fn go_on(&mut self) {
        self.pressed = true;
        if self.state.wait == Some(Wait::Reader) {
            self.mark_read();
        }
        let ends = |wait: &Wait| {
            matches!(
                wait,
                Wait::Reader
                    | Wait::Key
                    | Wait::Until(_)
                    | Wait::Sound(_)
                    | Wait::Voice(_)
                    | Wait::Music
                    | Wait::Animation(_)
                    | Wait::Picture(_)
                    | Wait::Weather
            )
        };
        if matches!(self.state.wait, Some(Wait::Until(_) | Wait::Weather)) {
            self.state.stage.finish();
        }
        self.finish_if(ends);
    }

    fn mark_read(&mut self) {
        if let Some(line) = &self.state.line {
            let read = &mut self.progress.read;
            let texts = read.entry(line.script.clone()).or_default();
            texts.insert(line.text);
        }
    }

    fn finish_if(&mut self, over: impl Fn(&Wait) -> bool) {
        if self.state.wait.as_ref().is_some_and(over) {
            self.done(Value::ZERO);
        }
    }

    /// Ends the wait with the function's result.
    fn done(&mut self, result: Value) {
        if self.state.wait.take().is_some() {
            self.machine.give(result);
        }
    }

    pub fn skipping(&self) -> bool {
        self.skip != Skip::Off
    }

    /// Lets time pass.
    pub fn update(&mut self, library: &dyn Library, milliseconds: u64) -> Result<()> {
        self.rest += milliseconds.min(1000) * TICKS_PER_SECOND;
        let count = self.rest / 1000;
        self.rest %= 1000;
        for _ in 0..count.min(CATCH_UP) {
            if self.ended || self.state.wait == Some(Wait::Movie) {
                break;
            }
            self.tick(library)?;
        }
        Ok(())
    }

    /// Lets one tick pass and runs the scripts up to their next wait.
    pub fn tick(&mut self, library: &dyn Library) -> Result<()> {
        self.state.now += 1;
        let now = self.state.now;
        self.state.stage.tick(now);
        let skipping = self.skipping();
        let over = match &self.state.wait {
            None => false,
            Some(Wait::Until(tick)) => skipping || now >= *tick,
            Some(Wait::Frame(tick)) => now >= *tick,
            Some(Wait::Key) => skipping,
            Some(Wait::Sound(channel)) => skipping || !self.sounds.contains(channel),
            Some(Wait::Voice(channel)) => skipping || !self.voices.contains(channel),
            Some(Wait::Music) => skipping || !self.music_on,
            Some(Wait::Animation(slot)) => skipping || !self.animated(*slot),
            Some(Wait::Picture(slot)) => skipping || !self.filming(*slot),
            Some(Wait::Weather) => {
                if skipping {
                    self.state.stage.weather = None;
                }
                self.state.stage.weather.is_none()
            }
            Some(Wait::Reader) => skipping && self.may_skip(),
            Some(Wait::Choice | Wait::Movie) => false,
        };
        if over {
            if self.state.wait == Some(Wait::Reader) {
                self.mark_read();
            }
            self.done(Value::ZERO);
        }
        self.run(library)?;
        self.pressed = false;
        Ok(())
    }

    /// Whether the animation of a slot is on its way to an end.
    fn animated(&self, slot: i32) -> bool {
        let bitmap = self.state.stage.scene.bitmaps.get(&slot);
        let playing = bitmap.and_then(|bitmap| bitmap.playing.as_ref());
        playing.is_some_and(|playing| playing.running() && !playing.endless())
    }

    /// Whether the movie in a slot still plays.
    fn filming(&self, slot: i32) -> bool {
        let bitmap = self.state.stage.scene.bitmaps.get(&slot);
        let number = bitmap.and_then(|bitmap| bitmap.movie);
        number.is_some_and(|number| self.movies.contains(&number))
    }

    /// Whether skipping goes past the current line. If not, it ends.
    fn may_skip(&mut self) -> bool {
        let read = match &self.state.line {
            Some(line) => self.progress.has_read(line),
            None => true,
        };
        let may = read || self.skip == Skip::All || self.state.replay != 0;
        if !may {
            self.skip = Skip::Off;
        }
        may
    }

    fn run(&mut self, library: &dyn Library) -> Result<()> {
        let mut budget = BUDGET;
        while self.state.wait.is_none() && !self.ended {
            let position = self.machine.position();
            let functions = library.functions();
            let count = |id| Some(functions.get(&id)?.arguments.len());
            match self.machine.run(library, &count, &mut budget)? {
                Step::Busy => {
                    self.problems
                        .insert(format!("{position} runs on without waiting"));
                    break;
                }
                Step::Ended => self.ended = true,
                Step::Call { id, arguments } => {
                    let done = self.call(library, id, arguments);
                    let done = done.with_context(|| {
                        let function = functions.get(&id);
                        let name = function.map_or("?", |function| &*function.name);
                        format!("{name} ({id}) in {}", self.machine.position())
                    })?;
                    match done {
                        Done::Value(value) => self.machine.give(value),
                        Done::Wait(wait) => self.state.wait = Some(wait),
                        Done::Moved => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Notes something that is left out or not certain.
    fn note(&mut self, what: impl Into<String>) {
        self.problems.insert(what.into());
    }

    fn call(&mut self, library: &dyn Library, id: u16, mut values: Vec<Value>) -> Result<Done> {
        let function = library.functions().get(&id);
        let known = function.and_then(|function| functions::find(&function.name));
        let (Some(function), Some((call, support))) = (function, known) else {
            ensure!(
                self.lenient,
                "a function of unknown meaning, with {values:?}"
            );
            let name = function.map_or("?", |function| &*function.name);
            self.note(format!("unknown function {name} ({id})"));
            return NOTHING;
        };
        // Leading arguments are never left out.
        let rest = function.arguments.iter().skip(values.len());
        values.extend(rest.map_while(|default| *default));
        let name = &function.name;
        match support {
            Support::Known => {}
            Support::Older => {
                self.note(format!(
                    "{name} ({id}) works as in an older engine, unconfirmed"
                ));
            }
            Support::Guessed => {
                self.note(format!(
                    "{name} ({id}) works by what its name says, unconfirmed"
                ));
            }
            Support::Ignored => {
                self.note(format!("{name} ({id}) is left out"));
                return NOTHING;
            }
        }
        let arguments = Arguments {
            values,
            library,
            script: self.machine.script().to_owned(),
        };
        self.perform(library, call, function, &arguments)
    }

    fn perform(
        &mut self,
        library: &dyn Library,
        call: Call,
        function: &Function,
        a: &Arguments,
    ) -> Result<Done> {
        let name = &*function.name;
        let now = self.state.now;
        let skipping = self.skipping();
        // Waits for something that takes a number of ticks.
        let wait = |ticks: u64| match ticks {
            0 => NOTHING,
            _ if skipping => NOTHING,
            _ => Ok(Done::Wait(Wait::Until(now + ticks))),
        };
        let value = |value: i32| Ok(Done::Value(Value::Int(value)));
        let number = |value: f64| Ok(Done::Value(Value::Float(value as f32)));
        let color = |first: usize| [0, 1, 2].map(|i| a.or(first + i, 128).clamp(0, 255));
        match call {
            Call::Load | Call::Enter => {
                let script = a.name(0);
                let Some(program) = library.program(&script)? else {
                    ensure!(self.lenient, "there is no script {script:?}");
                    self.note(format!("there is no script {script:?}"));
                    return NOTHING;
                };
                if call == Call::Load {
                    self.machine.goto(program);
                } else {
                    self.machine.enter(program)?;
                }
                return Ok(Done::Moved);
            }
            Call::Block => {
                self.machine.block(a.int(0))?;
                return Ok(Done::Moved);
            }
            Call::Return => {
                self.ended = !self.machine.leave(library)?;
                return Ok(Done::Moved);
            }
            Call::Run | Call::Print | Call::Mode => {}
            Call::Int => return value(a.int(0)),
            Call::Float => return number(a.value(0).number()),
            Call::Random => {
                let range = a.int(0);
                let random = self.random() >> 33;
                return value((random % range.max(1) as u64) as i32);
            }
            Call::Sin => return number(a.value(0).number().to_radians().sin()),
            Call::Cos => return number(a.value(0).number().to_radians().cos()),
            Call::Tan => return number(a.value(0).number().to_radians().tan()),
            Call::Asin => return number(a.value(0).number().asin().to_degrees()),
            Call::Acos => return number(a.value(0).number().acos().to_degrees()),
            Call::Atan => return number(a.value(0).number().atan().to_degrees()),
            Call::Atan2 => {
                let (y, x) = (a.value(0).number(), a.value(1).number());
                return number(y.atan2(x).to_degrees());
            }
            Call::Pow => return number(a.value(0).number().powf(a.value(1).number())),
            Call::Sqrt => return number(a.value(0).number().max(0.0).sqrt()),
            Call::Time => return value(milliseconds(now)),

            Call::Message => return self.message(a),
            Call::MessageEnd => return Ok(Done::Wait(Wait::Reader)),
            Call::Key => {
                return Ok(Done::Wait(match self.state.demo {
                    Some(after) => Wait::Until(now + after),
                    None => Wait::Key,
                }));
            }
            Call::Demo => {
                let after = a.or(1, TICKS_PER_SECOND as i32).max(0) as u64;
                self.state.demo = (a.int(0) != 0).then_some(after);
                if self.state.demo.is_some() {
                    self.skip = Skip::Off;
                }
            }
            Call::WindowOff => {
                (self.state.line, self.state.speaker) = (None, None);
                self.state.page.clear();
            }
            // The next line opens it, and WR has closed it.
            Call::Window => {}
            Call::NovelPage => self.state.page_over = true,
            Call::Speaker => self.state.speaker = a.text(0),
            Call::Novel => {
                self.state.novel = a.int(0) != 0;
                self.state.page.clear();
            }

            Call::VoiceScene => {
                if a.or(1, -1) > 0 {
                    self.state.voice_scene = a.int(1);
                }
            }
            Call::Voice | Call::VoiceNow => {
                let voice = Voice {
                    scene: self.state.voice_scene,
                    line: a.int(4),
                    who: a.int(0),
                };
                self.speak(voice, a.or(1, 255), a.int(2) != 0, a.channel(3));
            }
            Call::VoiceOf => {
                let scene = a.or(2, -1);
                let own = self.state.voice_scene;
                let voice = Voice {
                    scene: if scene > 0 { scene } else { own },
                    line: a.int(1),
                    who: a.int(0),
                };
                self.speak(voice, a.or(3, 255), a.int(4) != 0, a.channel(5));
            }
            Call::VoiceStop => {
                let (channel, fade) = (a.channel(1), a.ticks(0));
                self.voices.remove(&channel);
                self.requests.push(Request::VoiceStop { channel, fade });
            }
            Call::VoiceWait => return Ok(Done::Wait(Wait::Voice(a.channel(0)))),
            Call::VoiceVolume => self.requests.push(Request::VoiceVolume {
                channel: a.channel(2),
                volume: a.or(0, 255),
                fade: a.ticks(1),
            }),

            Call::Back | Call::BackOnly | Call::Visual | Call::VisualH => {
                return self.back(library, call, name, a);
            }
            Call::Shake => {
                let kind = match a.int(0) {
                    // Numbers of another older engine.
                    15 | 16 => stage::WAVE,
                    7 => stage::JUMP,
                    9..=11 => stage::ANYWHERE,
                    12..=14 => a.int(0) - 12 + stage::TURN,
                    kind => kind,
                };
                if !(stage::WAVE..=stage::TURN_JUMP).contains(&kind) {
                    self.note(format!("shaking of kind {kind} is left out"));
                }
                let usual = if kind == stage::TURN { FULL } else { SWING };
                let shake = Shake {
                    kind,
                    size: a.int(1).clamp(-1024, 1024) as f32,
                    start: now,
                    length: a.ticks(2),
                    direction: a.int(3),
                    speed: if a.int(4) > 0 { a.int(4) } else { usual },
                };
                self.state.stage.shake = (!skipping).then_some(shake);
                if name == "SetShake" || a.or(5, 1) != 0 {
                    return wait(shake.length);
                }
            }
            Call::ShakeStop => self.state.stage.shake = None,
            Call::StopAll => self.state.stage.scene.view.finish(),
            Call::ViewWait => {
                let end = self.state.stage.scene.view.end();
                return wait(end.saturating_sub(now));
            }
            Call::Flash => {
                let (rise, fall) = (a.ticks(0), a.ticks(1));
                self.state.stage.flash = (!skipping).then_some(Flash {
                    color: color(2),
                    start: now,
                    rise,
                    fall,
                });
                return wait(rise + fall);
            }
            Call::Fade => {
                let length = if skipping { 0 } else { a.ticks(0) };
                let [red, green, blue] = color(1).map(|value| value as f32);
                let light = &mut self.state.stage.light;
                light.go([red, green, blue, 128.0], now, length, 0);
                return wait(length);
            }
            Call::Scroll | Call::Zoom => self.look(call, function, a),

            Call::Character | Call::CharacterNow => return self.character(library, call, a),
            Call::CharacterOff | Call::CharacterOffNow => {
                let waits = call == Call::CharacterOff;
                let length = if waits { a.or(2, APPEAR) } else { APPEAR };
                return self.dress(length, waits, |scene| {
                    scene
                        .characters
                        .retain(|character| character.who != a.int(0));
                });
            }
            Call::TimeOfDay => self.state.stage.time = a.int(0),
            Call::Chroma => {
                let chroma = &mut self.state.stage.chroma;
                for role in roles(a.int(1)) {
                    chroma[role] = a.or(0, 255);
                }
            }
            Call::Tone => {
                let curves = Some(a.name(0)).filter(|name| !name.is_empty());
                for role in roles(a.int(1)) {
                    self.state.stage.tones[role] = curves.clone();
                }
            }
            Call::Weather => {
                // Higher bits are options.
                let number = a.int(0) & 0xff;
                let kind = Kind::from_number(number);
                if kind.is_none() {
                    self.note(format!("weather {number} is left out"));
                }
                let strength = strength(a, 1);
                // Without an amount it may as well be the way to have none.
                let kind = kind.filter(|kind| *kind != Kind::Rain || strength.amount > 0);
                self.start_weather(kind, strength, a.int(4) == 1);
            }
            // `(wind, speed, amount)`, and a layer in one engine that has weather there.
            Call::Rain => {
                let count = a.values.len();
                if !(3..=4).contains(&count) || function.types.contains(&4) {
                    self.note(format!("{name} with {count} arguments is left out"));
                    return NOTHING;
                }
                let amount = a.int(2);
                let kind = (amount > 0).then_some(Kind::Rain);
                self.start_weather(kind, strength(a, 0), a.int(3) == 1);
            }
            Call::WeatherChange => {
                if let Some(weather) = &mut self.state.stage.weather {
                    weather.change(strength(a, 0));
                    if a.values.len() > 3 {
                        weather.behind = a.int(3) == 1;
                    }
                }
            }
            Call::WeatherOff => {
                if let Some(weather) = &mut self.state.stage.weather {
                    weather.end();
                    return Ok(Done::Wait(Wait::Weather));
                }
            }
            Call::Calendar => {
                if !skipping {
                    self.state.stage.calendar = Some(Calendar {
                        date: [a.int(0), a.int(1), a.int(2)],
                        start: now,
                        length: CARD,
                    });
                }
                return wait(CARD);
            }

            Call::BitmapLoad => self.load_bitmap(library, a),
            Call::BitmapAnimation => self.load_animation(library, a)?,
            Call::BitmapFree | Call::BitmapAnimationFree => {
                self.state.stage.scene.bitmaps.remove(&a.int(0));
            }
            Call::BitmapPlay => {
                let bitmap = self.state.stage.scene.bitmaps.get_mut(&a.int(0));
                if let Some(playing) = bitmap.and_then(|bitmap| bitmap.playing.as_mut()) {
                    let sprite = a.int(1).max(0) as usize;
                    let rounds = a.or(3, 1).max(0) as u32;
                    let animation = playing.animation.clone();
                    *playing = Playing::new(animation, sprite, rounds, true);
                    if a.or(2, 1) == 0 {
                        playing.pause();
                    }
                }
            }
            Call::BitmapMovie => self.load_movie(library, a),
            Call::BitmapMovieWait => return Ok(Done::Wait(Wait::Picture(a.int(0)))),
            Call::BitmapAnimationWait => return Ok(Done::Wait(Wait::Animation(a.int(0)))),
            Call::BitmapShow
            | Call::BitmapLayer
            | Call::BitmapBlend
            | Call::BitmapLight
            | Call::BitmapAlpha
            | Call::BitmapMove
            | Call::BitmapPart
            | Call::BitmapSize
            | Call::BitmapZoom
            | Call::BitmapMirror
            | Call::BitmapTurn => self.edit_bitmap(call, a),

            Call::Music => self.play_music(a),
            Call::MusicStop => {
                self.state.sounding.music = None;
                self.state.sounding.music_held = false;
                self.music_on = false;
                let fade = a.ticks(0);
                self.state.music_fades = now + fade;
                self.requests.push(Request::MusicStop { fade });
            }
            Call::MusicPause => {
                let held = a.int(0) != 0;
                self.state.sounding.music_held = held;
                self.requests.push(Request::MusicPause(held));
            }
            Call::MusicVolume => {
                let volume = a.or(0, 255);
                if let Some((_, current)) = &mut self.state.sounding.music {
                    *current = volume;
                }
                let fade = a.ticks(1);
                self.state.music_fades = now + fade;
                self.requests.push(Request::MusicVolume { volume, fade });
            }
            Call::MusicVolumeWait => return wait(self.state.music_fades.saturating_sub(now)),
            // Music that repeats has no end to wait for.
            Call::MusicWait => {
                if self.state.sounding.music.is_none() {
                    return Ok(Done::Wait(Wait::Music));
                }
            }
            Call::Sound => {
                if !skipping {
                    self.requests.push(Request::Sound {
                        channel: None,
                        sound: a.int(0),
                        volume: a.or(1, 255),
                        fade: 0,
                        looping: false,
                    });
                }
            }
            Call::SoundOn => {
                let (channel, sound, volume) = (a.int(0), a.int(1), a.or(4, 255));
                let looping = a.or(3, 1) != 0;
                self.state.sounding.loops.remove(&channel);
                if looping {
                    let loops = &mut self.state.sounding.loops;
                    loops.insert(channel, (sound, volume));
                } else if skipping {
                    self.sounds.remove(&channel);
                    self.requests.push(Request::SoundStop { channel, fade: 0 });
                    return NOTHING;
                }
                self.sounds.insert(channel);
                let fade = a.ticks(2);
                self.state.sound_fades.insert(channel, now + fade);
                self.requests.push(Request::Sound {
                    channel: Some(channel),
                    sound,
                    volume,
                    fade,
                    looping,
                });
            }
            Call::SoundStop => {
                let channel = a.int(0);
                self.state.sounding.loops.remove(&channel);
                self.sounds.remove(&channel);
                let fade = a.ticks(1);
                self.state.sound_fades.insert(channel, now + fade);
                self.requests.push(Request::SoundStop { channel, fade });
            }
            Call::SoundVolume => {
                let (channel, volume) = (a.int(0), a.int(1));
                if let Some((_, current)) = self.state.sounding.loops.get_mut(&channel) {
                    *current = volume;
                }
                let fade = a.ticks(2);
                self.state.sound_fades.insert(channel, now + fade);
                self.requests.push(Request::SoundVolume {
                    channel,
                    volume,
                    fade,
                });
            }
            Call::SoundWait => {
                let channel = a.int(0);
                // One that repeats would never end; one that was stopped fades out.
                if self.sounds.contains(&channel) {
                    if !self.state.sounding.loops.contains_key(&channel) {
                        return Ok(Done::Wait(Wait::Sound(channel)));
                    }
                } else {
                    return wait(self.sound_fade(channel));
                }
            }
            Call::SoundVolumeWait => return wait(self.sound_fade(a.int(0))),
            Call::Movie => {
                let movie = a.name(0);
                if !movie.is_empty() && !skipping {
                    self.requests.push(Request::Movie(movie));
                    return Ok(Done::Wait(Wait::Movie));
                }
            }

            Call::Wait => return wait(a.ticks(0)),
            Call::Frame => return Ok(Done::Wait(Wait::Frame(now + 1))),
            Call::TimerStart => self.state.timer = now,
            Call::TimerWait => {
                let end = self.state.timer + ticks(a.int(0));
                return wait(end.saturating_sub(now));
            }
            Call::TimerGet => return value(milliseconds(now - self.state.timer)),
            Call::SkipGet => return value(skipping.into()),
            Call::SkipCheck => {
                if self.skip == Skip::Read {
                    self.skip = Skip::Off;
                }
                return value(self.skipping().into());
            }
            Call::SkipOff => self.skip = Skip::Off,
            Call::Click => return value(self.pressed.into()),

            Call::Title => {
                self.ended = true;
                return Ok(Done::Moved);
            }
            Call::FlagGet => {
                let flag = usize::try_from(a.int(0)).ok();
                let flag = flag.and_then(|index| self.progress.flags.get(index));
                return value(flag.copied().unwrap_or(0));
            }
            Call::FlagSet => {
                let index = usize::try_from(a.int(0)).unwrap_or(usize::MAX);
                let flag = self.progress.flags.get_mut(index);
                *flag.with_context(|| format!("there is no flag {index}"))? = a.int(1);
            }
            Call::Seen | Call::SeenH => {
                let letter = if call == Call::Seen { 'v' } else { 'h' };
                let picture = format!("{letter}{:06}", a.int(0) * 10 + a.int(1));
                if a.or(2, 1) != 0 {
                    self.progress.seen.insert(picture);
                } else {
                    self.progress.seen.remove(&picture);
                }
            }
            Call::ChoiceText => {
                let text = a.text(0).context("a choice without a text")?;
                self.state.choices.push(text);
            }
            Call::Choice => {
                ensure!(!self.state.choices.is_empty(), "nothing to choose from");
                self.skip = Skip::Off;
                return Ok(Done::Wait(Wait::Choice));
            }
            Call::Replay => return value(self.state.replay),

            Call::CharacterMove | Call::LogOut => {}
        }
        NOTHING
    }

    fn random(&mut self) -> u64 {
        let state = &mut self.state.random;
        *state = state
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(0x1405_7b7e_f767_814f);
        *state
    }

    fn start_weather(&mut self, kind: Option<Kind>, strength: Strength, behind: bool) {
        if kind == Some(Kind::Rain) {
            self.note("rain has a look of this crate's own, unconfirmed");
        }
        let random = self.random();
        let weather = |kind| Weather::new(kind, strength, behind, random);
        self.state.stage.weather = kind.map(weather);
    }

    /// Ticks until the volume of a channel is what it should be.
    fn sound_fade(&self, channel: i32) -> u64 {
        let end = self.state.sound_fades.get(&channel).copied();
        end.unwrap_or(0).saturating_sub(self.state.now)
    }

    /// The first voice sounds with the next line, those of other channels at once.
    fn speak(&mut self, voice: Voice, volume: i32, looping: bool, channel: i32) {
        let speech = Speech {
            voice,
            channel,
            volume: if volume < 0 { 255 } else { volume },
            looping,
        };
        if channel == 0 {
            self.state.voice = Some(speech);
        } else {
            self.say(speech);
        }
    }

    fn say(&mut self, speech: Speech) {
        if self.skipping() {
            return;
        }
        // One that repeats is not waited for.
        if speech.looping {
            self.voices.remove(&speech.channel);
        } else {
            self.voices.insert(speech.channel);
        }
        self.requests.push(Request::Voice(speech));
    }

    /// `S (x, y, ticks, way)` and `Z (x, y, width, height, ticks, way)`, in pixels of the
    /// background.
    fn look(&mut self, call: Call, function: &Function, a: &Arguments) {
        let places = if call == Call::Scroll { 2 } else { 4 };
        let name = &function.name;
        let count = a.values.len();
        // Where some arguments are fractions, those are the places.
        let fractions = function.types.iter().take_while(|kind| **kind == 4).count();
        if count < places + 2 || (fractions != 0 && fractions != places) {
            self.note(format!("{name} with {count} arguments is left out"));
            return;
        }
        if count > places + 2 {
            self.note(format!(
                "{name}: arguments after the first {} are not used",
                places + 2
            ));
        }
        let [x, y] = a.numbers(0);
        let [w, h] = if call == Call::Scroll {
            [WIDTH, HEIGHT]
        } else {
            a.numbers(2)
        };
        if w >= 1.0 && h >= 1.0 {
            let length = if self.skipping() { 0 } else { a.ticks(places) };
            let view = &mut self.state.stage.scene.view;
            view.go([x, y, w, h], self.state.now, length, a.int(places + 1));
        }
    }

    fn message(&mut self, a: &Arguments) -> Result<Done> {
        let Some(text) = a.text(0) else {
            bail!("a message without a text");
        };
        let speech = self.state.voice.take();
        let line = Line {
            script: a.script.clone(),
            text,
            speaker: self.state.speaker,
            voice: speech.map(|speech| speech.voice),
        };
        if let Some(speech) = speech {
            self.say(speech);
        }
        self.messages += 1;
        self.log.push(line.clone());
        let old = self.log.len().saturating_sub(LOG);
        self.log.drain(..old);
        if std::mem::take(&mut self.state.page_over) {
            self.state.page.clear();
        }
        if self.state.novel {
            self.state.page.push(line.clone());
        }
        self.state.line = Some(line);
        NOTHING
    }

    /// The way of a picture change, and whether it takes time at all.
    fn way(&mut self, library: &dyn Library, mode: i32, soft: i32) -> Option<Way> {
        match mode {
            1 => Some(Way::Fade),
            11..=14 => Some(Way::Zoom((mode - 11) as u8)),
            16..=19 => Some(Way::Slide((mode - 16) as u8)),
            0x80.. => {
                let name = format!("f0{:03}.bmp", mode & 0x7f);
                if !library.has("grp", &name) {
                    self.note(format!("pattern {name} is missing"));
                    return Some(Way::Fade);
                }
                let bright_first = mode & 0x100 != 0;
                // The older engine has files for this, which also turn dark and bright.
                let speed = match mode & 0x600 {
                    0 => 0,
                    0x400 => 2,
                    _ => 1,
                };
                let rev = if bright_first { "rev_" } else { "" };
                let curves = (speed > 0)
                    .then(|| format!("{rev}accel{speed}.AMP"))
                    .filter(|name| library.has("grp", name));
                if speed > 0 && curves.is_none() {
                    self.note(format!("the speed of picture change {mode} is left out"));
                }
                let edge = soft.min(255) as f32 / 255.0;
                Some(Way::Pattern {
                    name,
                    bright_first: bright_first && curves.is_none(),
                    curves,
                    flip: [mode & 0x800 != 0, mode & 0x1000 != 0],
                    soft: if soft > 0 { edge / (1.0 + edge) } else { SOFT },
                })
            }
            -1 => None,
            _ => {
                self.note(format!("picture change {mode} is made at once"));
                None
            }
        }
    }

    /// `B`, `BC`, `V`, `H` and the ones with a 2:
    /// `(mode, number, version, ticks, softness, x, y, width, height)`, and those with a 2
    /// have a fraction of unknown use and whether to wait.
    fn back(
        &mut self,
        library: &dyn Library,
        call: Call,
        name: &str,
        a: &Arguments,
    ) -> Result<Done> {
        let mode = a.or(0, 1);
        let (number, version) = (a.or(1, -2), a.int(2));
        let length = if self.skipping() {
            0
        } else {
            span(a.or(3, 30))
        };
        let way = self.way(library, mode, a.int(4));
        let length = if way.is_some() { length } else { 0 };
        let now = self.state.now;
        if name.ends_with('2') && a.number(9) != 0.0 {
            self.note(format!(
                "{name}: {} in argument 10 is not used",
                a.number(9)
            ));
        }
        let stage = &mut self.state.stage;
        if number == -1 {
            // Nothing takes the place of the background.
            stage.change(now, way, length, |scene| {
                scene.back = None;
                scene.view = Glide::lens(WHOLE);
                if call != Call::BackOnly {
                    scene.characters.clear();
                }
            });
        } else if number < 0 {
            // Only the change, of what was put on the stage before.
            stage.change(now, way, length, |_| {});
        } else {
            let event = matches!(call, Call::Visual | Call::VisualH);
            let found = if event {
                let letter = if call == Call::Visual { 'v' } else { 'h' };
                event_picture(library, letter, number, version).map(|name| ("grp", name))
            } else {
                background(library, number, version, stage.time).map(|name| ("bak", name))
            };
            if let (true, Some((_, name))) = (event, &found) {
                let stem = name[..name.len() - 4].to_ascii_lowercase();
                self.progress.seen.insert(stem);
            } else if let Some((_, name)) = &found {
                let curves = format!("{}amp", &name[..name.len() - 3]);
                let usual = library.profile().times.get(stage.time.max(0) as usize);
                let usual = usual.copied().flatten().map(str::to_owned);
                let known = [Some(curves), usual].into_iter().flatten();
                stage.tone = { known }.find(|curves| library.has("grp", curves));
            }
            let picture = (found.as_ref())
                .map(|(folder, name)| stage.picture(Role::Back, folder, name.clone()));
            let mut view = a.numbers(5);
            if view[2] < 1.0 || view[3] < 1.0 {
                view = WHOLE;
            }
            stage.change(now, way, length, |scene| {
                scene.back = picture;
                scene.view = Glide::lens(view);
                if call != Call::BackOnly {
                    scene.characters.clear();
                }
            });
            if found.is_none() {
                self.note(format!("{name} picture {number} {version} is missing"));
            }
        }
        let waits = !name.ends_with('2') || a.or(10, 1) != 0;
        Ok(match length {
            0 => Done::Value(Value::ZERO),
            _ if waits => Done::Wait(Wait::Until(now + length)),
            _ => Done::Value(Value::ZERO),
        })
    }

    /// Changes characters with a fade.
    fn dress(
        &mut self,
        length: i32,
        waits: bool,
        edit: impl FnOnce(&mut crate::stage::Scene),
    ) -> Result<Done> {
        let length = if self.skipping() { 0 } else { span(length) };
        let now = self.state.now;
        self.state.stage.change(now, Some(Way::Fade), length, edit);
        if waits && length > 0 {
            return Ok(Done::Wait(Wait::Until(now + length)));
        }
        NOTHING
    }

    /// `C (who, image, place, way in, layer, ticks, scale, light)` and
    /// `CW (who, image, place, layer, scale, light)`.
    fn character(&mut self, library: &dyn Library, call: Call, a: &Arguments) -> Result<Done> {
        let (who, image, place) = (a.int(0), a.int(1), a.int(2));
        let waits = call == Call::Character;
        let (length, scale, light, layer) = if waits {
            (a.or(5, APPEAR), a.or(6, 256), a.or(7, 128), a.int(4))
        } else {
            (APPEAR, a.or(4, 256), a.or(5, 128), a.int(3))
        };
        if waits && a.int(3) > 0 {
            let way = a.int(3);
            self.note(format!(
                "way {way} of a character to come in is drawn as a fade"
            ));
        }
        if image == NOBODY {
            return self.dress(length, waits, |scene| {
                scene.characters.retain(|character| character.who != who);
            });
        }
        let profile = library.profile();
        let letters = profile.characters.iter().find(|(other, _)| *other == who);
        let Some((_, letters)) = letters else {
            self.note(format!("character {who} has no known images"));
            return NOTHING;
        };
        let place = usize::try_from(place).ok();
        let offset = place.and_then(|place| profile.places.get(place));
        if offset.is_none() {
            self.note(format!("place {} of a character is unknown", a.int(2)));
        }
        let name = format!("{letters}{image:06}.tga");
        if !library.has("char", &name) {
            self.note(format!("{name} is missing"));
        }
        let new = Character {
            who,
            picture: self.state.stage.picture(Role::Character, "char", name),
            x: WIDTH / 2.0 + offset.copied().unwrap_or(0) as f32,
            scale: scale.clamp(1, 4096) as f32 / 256.0,
            light: light.clamp(0, 255),
            layer,
            alpha: 255,
        };
        self.dress(length, waits, |scene| {
            let characters = &mut scene.characters;
            // A character keeps its order while it changes.
            match characters.iter_mut().find(|character| character.who == who) {
                Some(old) => *old = new,
                None => characters.push(new),
            }
        })
    }

    /// A picture for a slot with colours of its own: curves, and how much colour of 256.
    fn own_picture(&self, folder: &str, name: &str, curves: String, chroma: i32) -> Picture {
        Picture {
            folder: folder.to_ascii_lowercase(),
            name: name.to_owned(),
            curves: Some(curves)
                .filter(|name| !name.is_empty())
                .into_iter()
                .collect(),
            chroma: (chroma.clamp(0, 255) as f32 / 255.0).min(1.0),
            key: None,
        }
    }

    /// `(slot, name, layer, tone, curves, chroma, folder)`.
    fn load_bitmap(&mut self, library: &dyn Library, a: &Arguments) {
        let (name, layer) = (a.name(1), a.int(2));
        let folder = folder(a.name(6));
        let found = library.has(&folder, &name);
        let own = self.own_picture(&folder, &name, a.name(4), a.or(5, 255));
        let stage = &mut self.state.stage;
        let picture = if name == COPY && !found {
            stage.scene.back.clone()
        } else {
            let picture = match a.or(3, -1) {
                1 => stage.picture(Role::Character, &folder, name.clone()),
                0 => stage.picture(Role::Back, &folder, name.clone()),
                _ => own,
            };
            found.then_some(picture)
        };
        let Some(picture) = picture else {
            stage.scene.bitmaps.remove(&a.int(0));
            self.note(format!("{folder}/{name} is missing"));
            return;
        };
        // An event picture counts as seen this way too.
        let lower = name.to_ascii_lowercase();
        let stem = lower.strip_suffix(".tga").unwrap_or(&lower);
        let digits = stem.get(1..).unwrap_or_default();
        if stem.starts_with(['v', 'h'])
            && digits.len() == 6
            && digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            self.progress.seen.insert(stem.to_owned());
        }
        let bitmap = slot(picture, layer, 1);
        self.state.stage.scene.bitmaps.insert(a.int(0), bitmap);
    }

    /// `(slot, name, layer, curves, chroma, folder)`. It is shown once.
    fn load_animation(&mut self, library: &dyn Library, a: &Arguments) -> Result<()> {
        let (name, layer) = (a.name(1), a.int(2));
        let folder = folder(a.name(5));
        let bitmaps = &mut self.state.stage.scene.bitmaps;
        bitmaps.remove(&a.int(0));
        // One that cannot be read leaves a hole, like a missing image.
        let animation = match library.animation(&folder, &name) {
            Ok(Some(animation)) => animation,
            Ok(None) => {
                self.note(format!("{folder}/{name} is missing"));
                return Ok(());
            }
            Err(error) => {
                self.note(format!("{folder}/{name}: {error:#}"));
                return Ok(());
            }
        };
        let picture = self.own_picture(&folder, &name, a.name(3), a.or(4, 255));
        let bitmap = Bitmap {
            playing: Some(Playing::new(animation, 0, 1, false)),
            ..slot(picture, layer, 0)
        };
        self.state.stage.scene.bitmaps.insert(a.int(0), bitmap);
        Ok(())
    }

    /// `(slot, name, layer)`.
    fn load_movie(&mut self, library: &dyn Library, a: &Arguments) {
        let (name, layer) = (a.name(1), a.int(2));
        self.state.stage.scene.bitmaps.remove(&a.int(0));
        if !library.has_movie(&name) {
            self.note(format!("movie {name} is missing"));
            return;
        }
        self.state.movies += 1;
        let number = self.state.movies;
        self.movies.insert(number);
        let picture = self.own_picture("", &name, String::new(), 255);
        let bitmap = Bitmap {
            movie: Some(number),
            ..slot(picture, layer, 1)
        };
        self.state.stage.scene.bitmaps.insert(a.int(0), bitmap);
    }

    fn edit_bitmap(&mut self, call: Call, a: &Arguments) {
        let slot = a.int(0);
        let Some(bitmap) = self.state.stage.scene.bitmaps.get_mut(&slot) else {
            // Scripts may set up a slot whose image is missing.
            return;
        };
        let alpha = |value: i32| if value < 0 { 255 } else { value.min(255) };
        match call {
            Call::BitmapShow => bitmap.shown = a.int(1) != 0,
            Call::BitmapLayer => bitmap.layer = a.int(1),
            Call::BitmapBlend => {
                (bitmap.blend, bitmap.alpha) = (a.int(1), alpha(a.or(2, -1)));
                if crate::scene::blend(bitmap.blend).is_none() {
                    let blend = bitmap.blend;
                    self.note(format!("blending {blend} of a slot is drawn as opacity"));
                }
            }
            Call::BitmapLight => {
                let red = a.int(1).clamp(0, 255);
                let or = |index| match a.or(index, -1) {
                    value if value < 0 => red,
                    value => value.min(255),
                };
                bitmap.light = [red, or(2), or(3)];
            }
            Call::BitmapAlpha => bitmap.alpha = alpha(a.int(1)),
            Call::BitmapMove => bitmap.at = a.numbers(1),
            Call::BitmapPart => {
                bitmap.at = a.numbers(1);
                bitmap.part = Some(a.numbers(3));
                bitmap.size = Some(a.numbers(5));
            }
            Call::BitmapSize => {
                bitmap.at = a.numbers(1);
                bitmap.size = Some(a.numbers(3));
            }
            // Two older engines have different bits.
            Call::BitmapMirror => {
                bitmap.mirror = [0x11, 0x22].map(|bits| a.int(1) & bits != 0);
            }
            Call::BitmapTurn => {
                bitmap.turn = (a.numbers(1), a.number(3) * 360.0 / FULL as f32);
            }
            _ => {
                let zoom = match a.value(3) {
                    Value::Float(zoom) => zoom,
                    zoom => zoom.int() as f32 / FULL as f32,
                };
                bitmap.zoom = (a.numbers(1), zoom);
            }
        }
    }

    /// `(piece, ticks, repeat, volume)`.
    fn play_music(&mut self, a: &Arguments) {
        // A negative number starts it at full volume.
        let (piece, fade) = (a.int(0), a.int(1).max(0) as u64);
        self.state.sounding.music_held = false;
        self.state.music_fades = self.state.now + fade;
        if piece <= 0 {
            self.state.sounding.music = None;
            self.music_on = false;
            self.requests.push(Request::MusicStop { fade });
            return;
        }
        let (looping, volume) = (a.or(2, 1) != 0, a.or(3, 255));
        let flag = usize::try_from(piece).ok().filter(|piece| *piece < 100);
        if let Some(flag) = flag {
            self.progress.flags[MUSIC_FLAGS + flag] = 1;
        }
        self.state.sounding.music = looping.then_some((piece, volume));
        self.music_on = true;
        self.requests.push(Request::Music {
            piece,
            volume,
            fade,
            looping,
        });
    }
}

/// The folder that a script names, or the usual one.
fn folder(name: String) -> String {
    if name.is_empty() {
        "grp".to_owned()
    } else {
        name
    }
}

/// A slot as it is after loading.
fn slot(picture: Picture, layer: i32, blend: i32) -> Bitmap {
    Bitmap {
        picture,
        playing: None,
        movie: None,
        reel: None,
        layer,
        shown: true,
        blend,
        alpha: 255,
        light: [128; 3],
        at: [0.0; 2],
        size: None,
        part: None,
        zoom: ([0.0; 2], 1.0),
        turn: ([0.0; 2], 0.0),
        mirror: [false; 2],
    }
}

/// Wind, speed and amount of weather.
fn strength(a: &Arguments, first: usize) -> Strength {
    Strength {
        wind: a.int(first),
        speed: a.int(first + 1),
        amount: a.int(first + 2),
    }
}

fn milliseconds(ticks: u64) -> i32 {
    (ticks * 1000 / TICKS_PER_SECOND) as i32
}

/// Backgrounds, characters, or both.
fn roles(which: i32) -> std::ops::Range<usize> {
    match which {
        1 => 0..1,
        2 => 1..2,
        _ => 0..2,
    }
}

/// The background for a time of day, or the closest one that there is.
fn background(library: &dyn Library, number: i32, version: i32, time: i32) -> Option<String> {
    let time = time.clamp(0, 9);
    let times = (0..=time).rev().chain(time + 1..10);
    let named = times.map(|time| format!("B{number:04}{version}{time}.tga"));
    let first = [format!("B{number:04}00.tga")];
    { named.chain(first) }.find(|name| library.has("bak", name))
}

fn event_picture(library: &dyn Library, letter: char, number: i32, version: i32) -> Option<String> {
    let names = [
        format!("{letter}{number:05}{version}.tga"),
        format!("{letter}{number:05}0.tga"),
        format!("{letter}{number:06}.tga"),
    ];
    names.into_iter().find(|name| library.has("grp", name))
}
