// SPDX-License-Identifier: MPL-2.0
//! Does what scripts of the older generation ask for. Times are ticks of a sixtieth of a
//! second; scripts count in thirtieths.

mod export;

use super::{
    HEIGHT, WIDTH,
    bends::{Drowning, MIDDLE, Warp, Waves},
    chips::{Chips, Mover, Person, Sounds, Tile},
    days::{self, Date},
    functions::{self, Call, Support},
    game::Game,
    original,
    program::{Argument, Program},
    stage::{Act, Curtain, Flare, SPRITE, Shaken, Stage, ghost},
    stains::Stains,
    text::{self, Block, FADE, Format, Names},
    vm::{Event, Machine},
};
use crate::{
    animation::Playing,
    engine::{Request, Skip, Speech, Tune, Voice},
    reel::Reel,
    stage::{self, Bitmap, Character, EVEN, Flash, Picture, Shake, TICKS_PER_SECOND, Way},
    weather::{Kind, Strength, Weather},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const FLAGS: usize = original::FLAGS;
/// These flags belong to all stories, though scripts set them like the others.
const SHARED: std::ops::Range<usize> = 50..100;
/// Endings that were seen; the first counts them.
const ENDINGS: usize = 80;
/// Someone wants to be called by the given name.
const CLOSE: usize = 213;

/// The page of text: its place, characters, and lines.
pub const PAGE: [f32; 2] = [48.0, 50.0];
pub const PAGE_FORMAT: Format = Format {
    size: 34.0,
    pitch: [0.0, 18.0],
    width: 680.0,
};
const PAGE_HEIGHT: f32 = 520.0;
/// Pages that can be looked at again.
const PAGES: usize = 256;
/// Ticks in which the picture gets dark under text.
const DIM: u64 = 16;
/// Ticks that the calendar and the clock take to appear, and to go.
pub const TURN: u64 = 16;
/// The last place that the clock is turned to on a Saturday.
const SATURDAY: i32 = 11;
const CLOCK_STOPS: i32 = 19;
/// From the first lesson to the end of school, in minutes.
const CLOCK_TIMES: [i32; 2] = [8 * 60 + 43, 14 * 60 + 50];
const CLOCK_STEP: u64 = 6;
/// The clock on the way to the map.
const TO_MAP: i32 = 19;
const MAP_MUSIC: i32 = 10;
const LAST_SLOT: i32 = 31;
/// Scripts place slots on the screen of an older game.
const ACROSS: f32 = WIDTH / 640.0;
const DOWN: f32 = HEIGHT / 448.0;
/// How far to the side characters come in.
const ASIDE: f32 = 600.0;

/// What all stories share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub flags: Vec<i32>,
    /// Event pictures, by their names without an ending.
    pub seen: BTreeSet<String>,
    pub heard: BTreeSet<i32>,
    /// Texts of each script.
    pub read: BTreeMap<String, BTreeSet<i32>>,
    /// Scenes to see again.
    pub replays: BTreeSet<i32>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            flags: vec![0; FLAGS],
            seen: BTreeSet::new(),
            heard: BTreeSet::new(),
            read: BTreeMap::new(),
            replays: BTreeSet::new(),
        }
    }
}

impl Progress {
    pub fn flag(&self, index: usize) -> i32 {
        self.flags.get(index).copied().unwrap_or(0)
    }

    pub fn endings(&self) -> i32 {
        self.flag(ENDINGS)
    }
}

/// How the reader wants it, as far as scripts notice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    /// Characters per tick; 0 shows pages at once.
    pub text: f32,
    /// Times that changes of the picture take: 0 none, 1 half the usual, 2, 4.
    pub effects: u64,
    /// Ticks after a page in automatic mode.
    pub auto: Option<u64>,
    /// How much of the background is left under text, 0 to 1.
    pub light: f32,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            text: 1.0,
            effects: 2,
            auto: None,
            light: 0.5,
        }
    }
}

/// How a page goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum End {
    /// By itself, unless the text ends with a stop.
    Runs,
    /// After the reader has seen the page.
    Page,
    /// After the reader has seen the line.
    Line,
}

impl End {
    fn from_number(number: i32) -> Self {
        match number {
            1 => Self::Runs,
            3 => Self::Line,
            _ => Self::Page,
        }
    }
}

/// Text on the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Page {
    text: String,
    /// The part between stops that is coming, and since when.
    part: usize,
    since: u64,
    /// The reader does not want to wait for it.
    whole: bool,
    end: End,
}

/// A page that was on the screen.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub text: String,
    pub voices: Vec<Voice>,
}

/// Text at any place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub format: Format,
    pub at: [f32; 2],
    pub shadow: bool,
    /// 0 waits for the text and the reader, 1 for the text, 2 for nothing.
    waits: i32,
    pub text: String,
    since: u64,
    /// The note that this one goes below.
    below: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub text: String,
    /// Original text and the two native flag bytes survive formatting.
    #[serde(default)]
    native: Option<(String, [u8; 2])>,
    /// The script that it leads to.
    script: Option<String>,
}

/// Someone to meet on the map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meeting {
    /// 0 is no one: the way home.
    pub who: i32,
    pub place: i32,
    pub clothes: i32,
    script: String,
}

/// A page of the calendar, since when it shows, and since when it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub date: Date,
    pub start: u64,
    pub closing: Option<u64>,
}

/// The clock on its way, in minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    from: i32,
    to: i32,
    pub start: u64,
}

impl Clock {
    fn turning(&self) -> u64 {
        ((self.to - self.from).max(0) as u64).div_ceil(CLOCK_STEP)
    }

    pub fn length(&self) -> u64 {
        2 * TURN + self.turning()
    }

    /// The time that it shows, and how much of it shows, 0 to 1.
    pub fn look(&self, now: u64) -> (i32, f32) {
        let time = now.saturating_sub(self.start);
        let turned = time.saturating_sub(TURN).min(self.turning());
        let minutes = (self.from + (turned * CLOCK_STEP) as i32).min(self.to.max(self.from));
        let left = self.length().saturating_sub(time);
        (minutes, time.min(left).min(TURN) as f32 / TURN as f32)
    }
}

fn clock_time(stop: i32) -> i32 {
    let [first, last] = CLOCK_TIMES;
    first + (last - first) * stop.clamp(0, CLOCK_STOPS) / CLOCK_STOPS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Wait {
    /// For the page of text, and for the reader.
    Page,
    Key,
    /// Whether the number of the choice goes to a register.
    Choice(Option<u8>),
    /// Until a tick. Skipping cuts it short.
    Until(u64),
    /// Until a tick, whatever the reader does.
    Frame(u64),
    /// For characters on their way: one, or all below 0.
    Actor(i32),
    Movie,
    Sound(i32),
    Voice(i32),
    Music,
    Weather,
    /// For the movie in a slot.
    Film(u64),
    /// For a film of the engine's own format, by its slot.
    Reel(i32),
    /// For the lens on the background.
    Warp,
    /// For a picture out of parts: the view, or its speed.
    View,
    ViewSpeed,
    /// For someone in it: the way, the end of the animation, or of a stretch of it that
    /// had ended so many times.
    Walk(i32),
    Act(i32),
    Stretch(i32, u32),
    /// For a note, and then for the reader if that is wanted.
    Note(i32, bool),
    Calendar,
    Map,
}

/// Everything about a running story but the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Live {
    now: u64,
    timer: u64,
    flags: Vec<i32>,
    wait: Option<Wait>,
    stage: Stage,
    // Script-space sprite records retain palette, archive, raw blend
    // parameters and unscaled coordinates that the renderer does not use.
    #[serde(default)]
    native_slots: BTreeMap<i32, original::Slot>,
    page: Option<Page>,
    /// Whether text shows.
    text_on: bool,
    pages: Vec<Past>,
    /// Voices that belong to the next page.
    voices: Vec<Voice>,
    choices: Vec<Choice>,
    notes: BTreeMap<i32, Note>,
    next_note: i32,
    /// The number of the current text, which is read once the next one comes.
    text_number: Option<i32>,
    /// The scenario of voices, if it is not the script's.
    voice_scene: Option<i32>,
    /// Without a number a voice has the volume of its character.
    voice_volumes: BTreeMap<i32, i32>,
    script_volume: i32,
    demo: Option<u64>,
    map: Vec<Meeting>,
    calendar: Option<Card>,
    clock: Option<Clock>,
    skip_to: Option<Date>,
    replay: bool,
    /// The background's number and set: 0 backgrounds, 1 and 2 event pictures.
    back: Option<(i32, i32)>,
    /// Time of day and effect, of all, backgrounds and characters.
    tone: i32,
    #[serde(default)]
    background_tone: Option<i32>,
    tone_back: Option<i32>,
    tone_characters: Option<i32>,
    rainy: bool,
    /// Curves of characters that come with the background.
    back_curves: Option<String>,
    /// Characters that come and go with the next background.
    coming: Vec<Character>,
    going: Vec<i32>,
    music: Option<(i32, i32, bool)>,
    /// Sound and volume of each channel that repeats.
    loops: BTreeMap<i32, (i32, i32)>,
    music_fades: u64,
    sound_fades: BTreeMap<i32, u64>,
    films: u64,
    /// When the last ring on water is gone; nothing for rings without end.
    #[serde(default)]
    rings: Option<u64>,
}

pub struct Engine {
    machine: Machine,
    program: Arc<Program>,
    state: Live,
    pub progress: Progress,
    pub(super) marks: original::Marks,
    tables: Arc<super::tables::Tables>,
    pub names: Names,
    pub skip: Skip,
    pub pace: Pace,
    /// Goes on past what it cannot do.
    pub lenient: bool,
    requests: Vec<Request>,
    /// What was left out or is not certain.
    pub problems: BTreeSet<String>,
    ended: bool,
    /// The script to go to.
    next_script: Option<String>,
    /// No script runs.
    idle: bool,
    /// What plays, as the host says.
    pub music_on: bool,
    pub voices: BTreeSet<i32>,
    pub sounds: BTreeSet<i32>,
    pub films: BTreeSet<u64>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    machine: Machine,
    state: Live,
    /// Nothing for the usual ones.
    #[serde(default)]
    names: Option<Names>,
}

/// The arguments of a call, worked out.
struct Arguments {
    values: Vec<Value>,
}

enum Value {
    Number(i32),
    Text(String),
    Result(u8),
}

impl Arguments {
    /// Scripts leave a number out as -1.
    fn int(&self, index: usize) -> i32 {
        match self.values.get(index) {
            Some(Value::Number(value)) => *value,
            _ => 0,
        }
    }

    fn or(&self, index: usize, other: i32) -> i32 {
        match self.int(index) {
            -1 => other,
            value => value,
        }
    }

    fn text(&self, index: usize) -> &str {
        match self.values.get(index) {
            Some(Value::Text(text)) => text,
            _ => "",
        }
    }

    fn result(&self, index: usize) -> u8 {
        match self.values.get(index) {
            Some(Value::Result(register)) => *register,
            _ => 0,
        }
    }

    fn color(&self, first: usize) -> [i32; 3] {
        [0, 1, 2].map(|i| self.int(first + i).clamp(0, 255))
    }
}

/// An effect on colours: its curves, and how much colour is left.
fn effect(number: i32) -> (Option<&'static str>, f32) {
    match number {
        1 => (Some("sepia.amp"), 0.0),
        2 => (Some("nega.amp"), 1.0),
        3 => (None, 0.0),
        4 => (Some("blue.amp"), 0.5),
        5 => (Some("red.amp"), 0.5),
        6 => (Some("green.amp"), 0.5),
        7 => (Some("blue2.amp"), 0.5),
        8 => (Some("brown.amp"), 0.5),
        9 => (Some("sepia_half.amp"), 0.5),
        10 => (Some("black.amp"), 1.0),
        11 => (Some("yoritomo.amp"), 1.0),
        _ => (None, 1.0),
    }
}

/// Curves for a time of the day: evening, night, indoors.
fn time_curves(time: i32) -> Option<&'static str> {
    match time % 4 {
        1 => Some("evening.amp"),
        2 => Some("night.amp"),
        3 => Some("indoor.amp"),
        _ => None,
    }
}

fn decode(raw: &[u8]) -> String {
    encoding_rs::SHIFT_JIS.decode(raw).0.into_owned()
}

/// The digits of a script's name are the number of its scenario.
pub(super) fn scenario(script: &str) -> i32 {
    let digits = script.chars().filter_map(|sign| sign.to_digit(10));
    digits.fold(0i32, |number, digit| {
        number.wrapping_mul(10).wrapping_add(digit as i32)
    })
}

fn milliseconds(ticks: u64) -> i32 {
    (ticks * 1000 / TICKS_PER_SECOND) as i32
}

impl Live {
    fn new() -> Self {
        let mut flags = vec![0; FLAGS];
        flags[days::MONTH] = days::FIRST.month;
        flags[days::DAY] = days::FIRST.day;
        flags[days::NEXT] = -1;
        flags[days::USUAL_NAME] = 1;
        Self {
            now: 0,
            timer: 0,
            flags,
            wait: None,
            stage: Stage::default(),
            native_slots: BTreeMap::new(),
            page: None,
            text_on: false,
            pages: Vec::new(),
            voices: Vec::new(),
            choices: Vec::new(),
            notes: BTreeMap::new(),
            next_note: 0,
            text_number: None,
            voice_scene: None,
            voice_volumes: BTreeMap::new(),
            script_volume: 256,
            demo: None,
            map: Vec::new(),
            calendar: None,
            clock: None,
            skip_to: None,
            replay: false,
            back: None,
            tone: 0,
            background_tone: Some(0),
            tone_back: None,
            tone_characters: None,
            rainy: false,
            back_curves: None,
            coming: Vec::new(),
            going: Vec::new(),
            music: None,
            loops: BTreeMap::new(),
            music_fades: 0,
            sound_fades: BTreeMap::new(),
            films: 0,
            rings: Some(0),
        }
    }

    fn date(&self) -> Date {
        Date {
            month: self.flags[days::MONTH],
            day: self.flags[days::DAY],
        }
    }
}

impl Engine {
    /// Starts at the first day, or in one script for a scene to see again.
    pub fn new(game: &Game, replay: Option<&str>, progress: Progress, seed: u64) -> Result<Self> {
        let first = replay.map(str::to_owned).or_else(|| days::FIRST.script(0));
        let first = first.context("the first day")?;
        let program = game.program(&first)?;
        let program = program.with_context(|| format!("there is no script {first}"))?;
        let mut state = Live::new();
        state.replay = replay.is_some();
        let mut engine = Self {
            machine: Machine::new(&program, seed)?,
            program,
            state,
            progress,
            tables: game.tables(),
            marks: original::Marks::default(),
            names: game.profile().default_names(),
            skip: Skip::Off,
            pace: Pace::default(),
            lenient: false,
            requests: Vec::new(),
            problems: BTreeSet::new(),
            ended: false,
            next_script: None,
            idle: false,
            music_on: false,
            voices: BTreeSet::new(),
            sounds: BTreeSet::new(),
            films: BTreeSet::new(),
        };
        engine.progress.flags.resize(FLAGS, 0);
        Ok(engine)
    }

    pub fn save(&self) -> Result<Vec<u8>> {
        ensure!(self.can_save(), "there is nothing to save now");
        let saved = Saved {
            machine: self.machine.clone(),
            state: self.state.clone(),
            names: Some(self.names.clone()),
        };
        Ok(serde_json::to_vec(&saved)?)
    }

    pub fn load(data: &[u8], game: &Game, progress: Progress) -> Result<Self> {
        let Saved {
            machine,
            state,
            names,
        } = serde_json::from_slice(data)?;
        let program = game.program(&machine.script)?;
        let program = program.with_context(|| format!("no script {}", machine.script))?;
        ensure!(
            machine.sound() && state.flags.len() == FLAGS,
            "a damaged story"
        );
        let mut engine = Self::new(game, None, progress, 0)?;
        (engine.machine, engine.program, engine.state) = (machine, program, state);
        engine.names = names.unwrap_or(engine.names);
        engine.sound_again();
        Ok(engine)
    }

    /// Lets music and sounds that go on begin.
    fn sound_again(&mut self) {
        let engine = self;
        if let Some((piece, volume, looping)) = engine.state.music {
            engine.requests.push(Request::Music {
                piece,
                volume,
                fade: 0,
                looping,
            });
        }
        for (channel, (sound, volume)) in &engine.state.loops {
            engine.requests.push(Request::Sound {
                channel: Some(*channel),
                sound: *sound,
                volume: *volume,
                fade: 0,
                looping: true,
            });
        }
    }

    /// Goes on where the original program was saved.
    pub fn restore(save: &original::Save, game: &Game, seed: u64) -> Result<Self> {
        let mut engine = Self::new(game, None, Progress::default(), seed)?;
        let script = save.script.to_ascii_uppercase();
        let name = script.strip_suffix(".SDT").unwrap_or(&script);
        let program = game.program(name)?;
        // After the last script of a part the map needs none.
        let program = match (program, &save.map) {
            (None, Some(_)) => engine.program.clone(),
            (program, _) => program.with_context(|| format!("no script {name}"))?,
        };
        engine.machine = match save.map {
            Some(_) => Machine::new(&program, seed)?,
            None => {
                let (registers, stack) = (save.registers.clone(), save.stack.clone());
                Machine::at(&program, save.at, registers, stack, seed)?
            }
        };
        engine.machine.blocks = Some(save.blocks);
        (engine.program, engine.names) = (program, save.names.clone());
        engine.state.flags.clone_from(&save.flags);
        // From the first tick on something may change.
        engine.state.now = 1;
        engine.restore_stage(save, game)?;
        for (index, volume) in save.voices.iter().enumerate() {
            if *volume != 256 && *volume >= 0 {
                engine.state.voice_volumes.insert(index as i32, *volume);
            }
        }
        engine.state.script_volume = save.voice.clamp(0, 256);
        engine.set_voice_scene(save.voice_scene);
        for [stream, piece, looping, volume] in save.music.iter().copied() {
            if stream < 2 {
                engine.state.music = Some((piece, volume, looping != 0));
            }
        }
        let sounds = save.sounds.iter();
        engine.state.loops = sounds
            .map(|[channel, sound, volume]| (*channel, (*sound, *volume)))
            .collect();
        engine.sound_again();
        engine.state.skip_to = save.skip_to;
        if !save.text.is_empty() {
            engine.state.pages.push(Past {
                text: save.text.clone(),
                voices: Vec::new(),
            });
            let block = text::block(&text::parse(&save.text), &PAGE_FORMAT, 1.0);
            engine.show_text(save.text.clone(), block.parts.len() - 1, End::Page);
            if let Some(page) = &mut engine.state.page {
                page.whole = true;
            }
        }
        if !save.choices.is_empty() {
            let (step, _) = engine.program.step(save.at)?;
            let super::program::Step::Function(number, _) = step else {
                anyhow::bail!("native selection is not at a call")
            };
            let call = functions::by_number(number)
                .context("unknown selection call")?
                .call;
            ensure!(
                matches!(call, Call::SetSelect | Call::SetSelectEx)
                    && save
                        .choices
                        .iter()
                        .all(|(_, target)| target.is_some() == (call == Call::SetSelectEx)),
                "native selection does not match script"
            );
        }
        for (index, (text, script)) in save.choices.iter().enumerate() {
            engine.state.choices.push(Choice {
                text: text::plain(&text::parse(text)),
                native: Some((
                    text.clone(),
                    *save
                        .choice_flags
                        .get(index)
                        .context("missing choice flags")?,
                )),
                script: script.clone(),
            });
        }
        let meetings = save.map.as_ref().unwrap_or(&save.scheduled);
        let meeting = |one: &original::Meeting| Meeting {
            who: one.who,
            place: one.place,
            clothes: one.clothes,
            script: one.script.clone(),
        };
        engine.state.map = meetings.iter().map(meeting).collect();
        if save.map.is_some() {
            engine.open_map()?;
            engine.state.clock = None;
        }
        Ok(engine)
    }

    fn restore_stage(&mut self, save: &original::Save, game: &Game) -> Result<()> {
        let own = |tone: i32| (tone >= 0).then_some(tone);
        // The background has the colours of its own time.
        self.state.tone = save.tone[1].max(0);
        self.state.tone_back = own(save.tone_back);
        self.state.tone_characters = own(save.tone_characters);
        self.state.rainy = save.rainy;
        let [x, y, ..] = save.view;
        self.show_back(
            game,
            &Back {
                number: save.back.max(-1),
                set: save.event.clamp(0, 2),
                at: [x, y],
                change: -1,
                time: 0,
                soft: 128,
                keep: false,
            },
        )?;
        if save.zoomed {
            self.view(save.view, 0, 0);
        }
        for one in &save.characters {
            let x = self.place(game, one.who, one.place);
            let looks = [one.layer, one.light, one.alpha];
            let new = self.character(game, one.who, one.pose, x, looks);
            self.state.stage.scene.characters.push(new);
        }
        self.state.tone = save.tone[0].max(0);
        let [red, green, blue] = save.fade.map(|value| value.clamp(0, 255) as f32);
        self.state.stage.light = stage::Glide::at([red, green, blue, 0.0]);
        if let Some([direction, size, kind]) = save.shake {
            self.shake([kind, size, 0, direction], 256);
        }
        if let Some(strength) = save.noise {
            self.state.stage.grain = stage::Glide::at([strength.clamp(0, 256) as f32; 4]);
        }
        if let Some([kind, strength @ ..]) = save.weather {
            self.fall(kind, strength);
        }
        if let Some([kind, strength]) = save.waves {
            self.wave(strength, 0, kind);
        }
        for one in &save.slots {
            self.restore_slot(one, game);
        }
        Ok(())
    }

    fn restore_slot(&mut self, one: &original::Slot, game: &Game) {
        let [x, y] = [one.at[0] as f32 * ACROSS, one.at[1] as f32 * DOWN];
        let folder = match (one.film, one.folder.is_empty()) {
            (true, _) => "mov",
            (_, true) => "grp",
            _ => &one.folder,
        };
        let picture = plain_picture(folder, &one.name);
        let mut new = match one.film {
            true => {
                let Some(new) = self.reel(game, &one.name, one.layer, one.key, one.rounds) else {
                    return;
                };
                new
            }
            false => slot(picture, one.layer),
        };
        new.picture.key = key(one.key);
        match one.tone {
            _ if one.film => {}
            0 | 1 => self.tint(&mut new.picture, one.tone == 1),
            _ if one.name == "back" => {
                let Some(back) = self.state.stage.scene.back.clone() else {
                    return;
                };
                new.picture = back;
            }
            _ => own_tint(&mut new.picture, &one.curves, one.chroma),
        }
        new.shown = one.shown;
        (new.blend, new.alpha, _) = blending(one.blend[0], one.blend[1]);
        new.mirror = [one.mirror & 0x10 != 0, one.mirror & 0x20 != 0];
        new.light = one.light;
        new.at = [x, y];
        // Sizes that nothing changed are those of the picture in its own pixels, and are
        // taken for script pixels when a save is read. This goes the way of the original.
        let [left, top, w, h] = one.part;
        let scale = |value: [i32; 2]| [value[0] as f32 * ACROSS, value[1] as f32 * DOWN];
        let ([left, top], [w, h]) = (scale([left, top]), scale([w, h]));
        new.part = Some([left, top, w, h]);
        new.size = Some(scale(one.size));
        let [cx, cy, zoom] = one.zoom;
        if zoom != 0 {
            new.zoom = (scale([cx, cy]), (1.0 + zoom as f32 / 256.0).max(0.0));
        }
        self.state.native_slots.insert(one.number, one.clone());
        self.state.stage.slots.insert(one.number, new);
    }

    fn set_voice_scene(&mut self, [last, all]: [i32; 2]) {
        let own = scenario(&self.machine.script);
        self.state.voice_scene = match (last, all) {
            (_, all @ 0..) => Some(all),
            (last @ 0.., _) => Some(own / 100 * 100 + last),
            _ => self.state.voice_scene,
        };
    }

    /// Calls the main character by other names.
    pub fn set_names(&mut self, names: Names, usual: bool) {
        self.names = names;
        self.state.flags[days::USUAL_NAME] = usual.into();
    }

    /// Only where the reader has something to do.
    pub fn can_save(&self) -> bool {
        let waits = matches!(
            self.state.wait,
            Some(Wait::Page | Wait::Choice(_) | Wait::Map)
        );
        waits && !self.ended && !self.state.replay
    }

    pub fn now(&self) -> u64 {
        self.state.now
    }

    pub fn stage(&self) -> &Stage {
        &self.state.stage
    }

    pub fn wait(&self) -> Option<&Wait> {
        self.state.wait.as_ref()
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn replay(&self) -> bool {
        self.state.replay
    }

    pub fn date(&self) -> Date {
        self.state.date()
    }

    pub fn position(&self) -> String {
        self.machine.position()
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn choices(&self) -> &[Choice] {
        match self.state.wait {
            Some(Wait::Choice(_)) => &self.state.choices,
            _ => &[],
        }
    }

    /// People on the map, once it is there.
    pub fn meetings(&self) -> &[Meeting] {
        match self.state.wait {
            Some(Wait::Map) => &self.state.map,
            _ => &[],
        }
    }

    pub fn calendar(&self) -> Option<&Card> {
        self.state.calendar.as_ref()
    }

    pub fn clock(&self) -> Option<&Clock> {
        self.state.clock.as_ref()
    }

    pub fn pages(&self) -> &[Past] {
        &self.state.pages
    }

    pub fn notes(&self) -> impl Iterator<Item = &Note> {
        self.state.notes.values()
    }

    fn note(&mut self, problem: String) {
        self.problems.insert(problem);
    }

    /// Whether the current text was read before.
    fn read(&self) -> bool {
        // A scene that can be seen again was seen.
        if self.state.replay {
            return true;
        }
        let Some(block) = self.state.text_number else {
            return false;
        };
        let script = &self.machine.script;
        if self
            .progress
            .read
            .get(script)
            .is_some_and(|read| read.contains(&block))
        {
            return true;
        }
        // One native row can serve several scripts on the same day.
        let id = scenario(script);
        (0..512).contains(&block)
            && self.tables.scripts.contains(&id)
            && self
                .progress
                .read
                .iter()
                .any(|(name, blocks)| blocks.contains(&block) && scenario(name) == id)
    }

    /// Whether skipping would do something now.
    pub fn can_skip(&self, unread: bool) -> bool {
        unread || self.read()
    }

    pub fn skipping(&self) -> bool {
        match self.skip {
            Skip::Off => false,
            Skip::Read => self.read(),
            Skip::All => true,
        }
    }

    /// Ticks for a change of the picture. -1 and -2 are the usual ones.
    fn span(&self, time: i32) -> u64 {
        if self.skipping() {
            return 0;
        }
        self.pace.effects * usual(time)
    }

    /// Ticks for what does not depend on settings.
    fn fixed(&self, time: i32) -> u64 {
        if self.skipping() { 0 } else { usual(time) * 2 }
    }

    // Text.

    /// The page of text as it is laid out.
    pub fn page(&self) -> Option<Block> {
        let page = self.state.page.as_ref().filter(|_| self.state.text_on)?;
        Some(text::block(&text::parse(&page.text), &PAGE_FORMAT, 1.0))
    }

    /// How much there is of a character of the page, 0 to 1.
    pub fn opacity(&self, placed: &text::Placed) -> f32 {
        let Some(page) = &self.state.page else {
            return 0.0;
        };
        let there = page.whole || self.pace.text <= 0.0 || self.skipping();
        match placed.part.cmp(&page.part) {
            std::cmp::Ordering::Less => 1.0,
            std::cmp::Ordering::Greater => 0.0,
            _ if there => 1.0,
            _ => {
                let time = (self.state.now - page.since) as f32;
                ((time - placed.time / self.pace.text) / FADE).clamp(0.0, 1.0)
            }
        }
    }

    /// Where the reader has to go on: the place, and whether the page is over.
    pub fn mark(&self) -> Option<([f32; 2], bool)> {
        let page = self.state.page.as_ref()?;
        let block = self.page()?;
        if self.state.wait != Some(Wait::Page) || !self.typed(page, &block) {
            return None;
        }
        let last = page.part + 1 >= block.parts.len();
        let end = block.ends.get(page.part).copied()?;
        Some((end, last && page.end == End::Page))
    }

    /// Whether the current part of a page is there.
    fn typed(&self, page: &Page, block: &Block) -> bool {
        let Some(units) = block.parts.get(page.part) else {
            return true;
        };
        let there = page.whole || self.pace.text <= 0.0 || self.skipping();
        there || (self.state.now - page.since) as f32 >= units / self.pace.text + FADE / 2.0
    }

    fn fill(&self, raw: &str) -> String {
        text::fill(raw, &self.names, self.state.flags[CLOSE] != 0)
    }

    fn show_text(&mut self, text: String, part: usize, end: End) {
        self.state.page = Some(Page {
            text,
            part,
            since: self.state.now,
            whole: false,
            end,
        });
        self.state.text_on = true;
        let now = self.state.now;
        let length = if self.skipping() { 0 } else { DIM };
        let light = self.pace.light.clamp(0.0, 1.0);
        self.state.stage.dim.go([light; 4], now, length, 0);
    }

    fn new_page(&mut self, raw: &str, end: End) -> Result<()> {
        let text = self.fill(raw);
        let voices = std::mem::take(&mut self.state.voices);
        self.state.pages.push(Past {
            text: text.clone(),
            voices,
        });
        let over = self.state.pages.len().saturating_sub(PAGES);
        self.state.pages.drain(..over);
        self.show_text(text, 0, end);
        self.state.wait = Some(Wait::Page);
        Ok(())
    }

    fn more_text(&mut self, raw: &str, end: End) -> Result<()> {
        let Some(page) = &self.state.page else {
            return self.new_page(raw, end);
        };
        let old = text::block(&text::parse(&page.text), &PAGE_FORMAT, 1.0);
        let text = format!("{}\\k{}", page.text, self.fill(raw));
        let new = text::block(&text::parse(&text), &PAGE_FORMAT, 1.0);
        if new.height > PAGE_HEIGHT {
            return self.new_page(raw, end);
        }
        let mut voices = std::mem::take(&mut self.state.voices);
        if let Some(past) = self.state.pages.last_mut() {
            past.text.clone_from(&text);
            past.voices.append(&mut voices);
        }
        self.show_text(text, old.parts.len(), end);
        self.state.wait = Some(Wait::Page);
        Ok(())
    }

    fn hide_text(&mut self) {
        self.state.text_on = false;
        self.state.stage.dim = stage::Glide::at([1.0; 4]);
    }

    /// Texts before this one were read.
    fn count(&mut self, number: i32) {
        self.count_last();
        self.state.text_number = Some(number);
    }

    /// The text that was there last was read.
    fn count_last(&mut self) {
        if let Some(old) = self.state.text_number.take() {
            let read = &mut self.progress.read;
            let read = read.entry(self.machine.script.clone()).or_default();
            if read.insert(old) {
                self.marks.read(&self.tables, &self.machine.script, [old]);
            }
        }
    }

    /// The reader goes on: to the rest of the text, or past it.
    pub fn go_on(&mut self) {
        let now = self.state.now;
        match self.state.wait.clone() {
            Some(Wait::Page) => {
                let Some((mut page, block)) = self.state.page.clone().zip(self.page()) else {
                    self.state.wait = None;
                    return;
                };
                if !self.typed(&page, &block) {
                    page.whole = true;
                } else if page.part + 1 < block.parts.len() {
                    (page.part, page.since, page.whole) = (page.part + 1, now, false);
                } else {
                    self.state.wait = None;
                }
                self.state.page = Some(page);
            }
            Some(Wait::Key) => self.state.wait = None,
            Some(Wait::Note(number, true)) if self.noted(number) => self.state.wait = None,
            Some(Wait::Calendar) => {
                if let Some(card) = &mut self.state.calendar {
                    card.closing.get_or_insert(now.max(card.start + TURN));
                }
            }
            _ => {}
        }
    }

    /// Whether a note is there as a whole.
    fn noted(&self, number: i32) -> bool {
        let Some(note) = self.state.notes.get(&number) else {
            return true;
        };
        let (block, _) = self.note_block(note);
        let units: f32 = block.parts.iter().sum();
        let instant = self.skipping() || self.pace.text <= 0.0;
        instant || (self.state.now - note.since) as f32 >= units / self.pace.text + FADE / 2.0
    }

    /// A note as it is laid out, and how many units of its text are there.
    pub fn note_block(&self, note: &Note) -> (Block, f32) {
        let block = text::block(&text::parse(&note.text), &note.format, 1.0);
        let time = (self.state.now - note.since) as f32;
        let instant = self.skipping() || self.pace.text <= 0.0;
        (
            block,
            if instant {
                f32::MAX
            } else {
                time * self.pace.text
            },
        )
    }

    // The reader's decisions.

    pub fn choose(&mut self, index: usize) {
        let Some(Wait::Choice(register)) = self.state.wait else {
            return;
        };
        let Some(choice) = self.state.choices.get(index).cloned() else {
            return;
        };
        if let Some(register) = register {
            self.machine.set(register, index as i32);
        }
        self.state.wait = None;
        self.state.choices.clear();
        self.hide_text();
        self.skip = Skip::Off;
        self.state.page = None;
        self.next_script = choice.script;
    }

    /// Goes to a place on the map.
    pub fn visit(&mut self, index: usize) {
        if self.state.wait != Some(Wait::Map) {
            return;
        }
        let Some(meeting) = self.state.map.get(index).cloned() else {
            return;
        };
        self.state.map.clear();
        self.state.wait = None;
        self.state.flags[days::OVER] = 1;
        if meeting.script.is_empty() {
            self.state.flags[days::NEXT] = days::NIGHT;
            self.idle = true;
        } else {
            self.next_script = Some(meeting.script);
        }
    }

    /// A movie over the whole screen is over.
    pub fn movie_done(&mut self) {
        self.state.wait.take_if(|wait| matches!(wait, Wait::Movie));
        self.requests.push(Request::MusicStop { fade: 0 });
        self.state.music = None;
    }

    // Time.

    /// Lets time pass, in milliseconds.
    pub fn update(&mut self, game: &Game, passed: u64) -> Result<()> {
        // After a pause of the host the story does not rush on.
        self.state.timer += passed.min(250) * TICKS_PER_SECOND;
        // The first tick runs at once, so that something shows.
        if self.state.now == 0 {
            self.state.timer = self.state.timer.max(1000);
        }
        while self.state.timer >= 1000 && !self.ended {
            self.state.timer -= 1000;
            self.tick(game)?;
        }
        Ok(())
    }

    fn tick(&mut self, game: &Game) -> Result<()> {
        self.state.now += 1;
        let now = self.state.now;
        self.state.stage.tick(now);
        self.step_sounds();
        if self.skipping() {
            self.state.stage.finish();
        }
        if self
            .state
            .clock
            .is_some_and(|clock| now >= clock.start + clock.length())
        {
            self.state.clock = None;
        }
        self.advance();
        // A few scripts in a tick at most, should they lead nowhere.
        for _ in 0..16 {
            if self.ended || self.state.wait.is_some() {
                return Ok(());
            }
            if let Some(script) = self.next_script.take() {
                self.enter(game, &script)?;
            }
            if self.idle {
                self.next_part(game)?;
                continue;
            }
            match self.machine.run(&self.program)? {
                Event::End => self.idle = true,
                Event::Frames(frames) => {
                    let frames = if self.skipping() { 1 } else { frames.max(1) };
                    self.state.wait = Some(Wait::Frame(now + frames));
                }
                Event::Load(name) => {
                    let name = decode(&name);
                    self.next_script = Some(name.trim_end_matches(".sdt").to_owned());
                }
                Event::Call(number, arguments, place) => {
                    let call = self.call(game, number, &arguments);
                    let place = format!("{} at {place:#x}", self.machine.script);
                    let yields = call.with_context(|| {
                        let name = functions::by_number(number).map_or("?", |f| f.name);
                        format!("{name} ({number}), {place}")
                    })?;
                    if yields && self.state.wait.is_none() {
                        self.state.wait = Some(Wait::Frame(now + 1));
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends the wait if what it was for has happened.
    fn advance(&mut self) {
        let now = self.state.now;
        let skipping = self.skipping();
        let demo = self.state.demo;
        let over = match &self.state.wait {
            None => return,
            Some(Wait::Page) => return self.advance_page(),
            Some(Wait::Key) => skipping || demo.is_some(),
            Some(Wait::Until(end)) => skipping || now >= *end,
            Some(Wait::Frame(end)) => now >= *end,
            Some(Wait::Actor(who)) => !self.state.stage.acting(*who),
            Some(Wait::Sound(channel)) => skipping || !self.sounds.contains(channel),
            Some(Wait::Voice(channel)) => skipping || !self.voices.contains(channel),
            Some(Wait::Music) => skipping || !self.music_on,
            Some(Wait::Weather) => skipping || self.state.stage.weather.is_none(),
            Some(Wait::Film(number)) => skipping || !self.films.contains(number),
            Some(Wait::Reel(slot)) => {
                let slot = self.state.stage.slots.get(slot);
                let reel = slot.and_then(|slot| slot.reel.as_ref());
                skipping || !reel.is_some_and(Reel::ends)
            }
            Some(Wait::Warp) => {
                let warp = self.state.stage.warp;
                skipping || warp.is_none_or(|warp| warp.times == 0)
            }
            Some(Wait::View) => {
                let chips = self.state.stage.chips.as_ref();
                skipping || !chips.is_some_and(|chips| chips.view.moving())
            }
            Some(Wait::ViewSpeed) => {
                let chips = self.state.stage.chips.as_ref();
                skipping || !chips.is_some_and(|chips| chips.view.changing_speed())
            }
            Some(Wait::Walk(who)) => {
                let moving = |one: &Person| one.way.moving();
                skipping || !self.someone(*who).is_some_and(moving)
            }
            Some(Wait::Act(who)) => {
                let playing = self.someone(*who).and_then(|one| one.slot.playing.as_ref());
                skipping || !playing.is_some_and(Playing::running)
            }
            Some(Wait::Stretch(who, turns)) => {
                let playing = self.someone(*who).and_then(|one| one.slot.playing.as_ref());
                let waits = |playing: &Playing| playing.running() && playing.turns() == *turns;
                skipping || !playing.is_some_and(waits)
            }
            Some(Wait::Note(number, key)) => {
                self.noted(*number) && (!key || skipping || demo.is_some())
            }
            Some(Wait::Calendar) => {
                let card = self.state.calendar;
                let gone = |card: Card| card.closing.is_some_and(|closing| now >= closing + TURN);
                skipping || card.is_none_or(gone)
            }
            Some(Wait::Choice(_) | Wait::Movie | Wait::Map) => false,
        };
        if over {
            if self.state.wait == Some(Wait::Calendar) {
                self.state.calendar = None;
            }
            self.state.wait = None;
        }
    }

    fn advance_page(&mut self) {
        let Some((page, block)) = self.state.page.clone().zip(self.page()) else {
            self.state.wait = None;
            return;
        };
        if !self.typed(&page, &block) {
            return;
        }
        let last = page.part + 1 >= block.parts.len();
        let runs = last && page.end == End::Runs;
        if self.skipping() || runs && !text::ends_with_stop(&text::parse(&page.text)) {
            // Skipping takes all parts at once.
            if let Some(page) = &mut self.state.page {
                page.part = block.parts.len() - 1;
            }
            self.state.wait = None;
            return;
        }
        let units = block.parts.get(page.part).copied().unwrap_or(0.0);
        let typed = match page.whole || self.pace.text <= 0.0 {
            true => 0.0,
            false => units / self.pace.text,
        };
        let since = (self.state.now - page.since).saturating_sub(typed as u64);
        let delay = match (self.state.demo, self.pace.auto) {
            (Some(after), _) => after,
            (None, Some(after)) if self.voices.is_empty() => after,
            _ => return,
        };
        if since >= delay {
            self.go_on();
        }
    }

    /// Goes to another script.
    fn enter(&mut self, game: &Game, name: &str) -> Result<()> {
        self.count_last();
        let script = name.to_ascii_uppercase();
        let name = script.strip_suffix(".SDT").unwrap_or(&script);
        let Some(program) = game.program(name)? else {
            ensure!(self.lenient, "there is no script {name:?}");
            self.note(format!("there is no script {name:?}"));
            self.idle = true;
            return Ok(());
        };
        self.machine = Machine::new(&program, self.machine.random)?;
        (self.program, self.idle) = (program, false);
        self.state.slots_end();
        self.state.voice_scene = None;
        Ok(())
    }

    /// No script runs: the day goes on.
    fn next_part(&mut self, game: &Game) -> Result<()> {
        self.count_last();
        if self.state.replay {
            self.ended = true;
            return Ok(());
        }
        let (date, part) = (self.state.date(), self.state.flags[days::PART]);
        // Where a script does not say that its part is over, the original runs it again,
        // without end. Here the day goes on.
        let next = self.state.flags[days::NEXT];
        let turn = days::after(date, part, next, self.state.skip_to);
        if turn.new_day {
            self.state.map.clear();
            self.state.skip_to = None;
            self.state.flags[days::CLOCK] = 0;
            let quiet = std::mem::take(&mut self.state.flags[days::QUIET]) != 0;
            if !quiet {
                self.state.calendar = Some(Card {
                    date: turn.date,
                    start: self.state.now,
                    closing: None,
                });
                self.state.wait = Some(Wait::Calendar);
                self.hide_text();
            }
        }
        let flags = &mut self.state.flags;
        flags[days::MONTH] = turn.date.month;
        flags[days::DAY] = turn.date.day;
        flags[days::PART] = turn.part;
        if turn.part == days::MAP {
            // The part is over once the reader has gone somewhere.
            return self.open_map();
        }
        (flags[days::OVER], flags[days::NEXT]) = (0, -1);
        let script = turn.date.script(turn.part).unwrap_or_default();
        if game.program(&script)?.is_some() {
            return self.enter(game, &script);
        }
        // Not every part of a day has a script. After the last of all the story is over.
        let Date { month, day } = turn.date.next();
        let next = format!("EV_{month:02}{day:02}");
        let later = |name: &String| name.starts_with("EV_") && **name >= *next;
        if !game.scripts().iter().any(later) && turn.part >= days::NIGHT {
            self.ended = true;
        }
        Ok(())
    }

    fn open_map(&mut self) -> Result<()> {
        let home = Meeting {
            who: 0,
            place: 0,
            clothes: 0,
            script: String::new(),
        };
        if !self.state.map.iter().any(|meeting| meeting.place == 0) {
            self.state.map.push(home);
        }
        self.hide_text();
        self.turn_clock(TO_MAP);
        self.play_music(MAP_MUSIC, 30, true, 255);
        self.state.wait = Some(Wait::Map);
        self.skip = Skip::Off;
        Ok(())
    }

    /// Turns the clock to a stop. Gives the ticks that it takes.
    fn turn_clock(&mut self, stop: i32) -> u64 {
        let saturday = self.state.date().weekday() == 6;
        let last = if saturday { SATURDAY } else { CLOCK_STOPS };
        let stop = stop.clamp(0, last);
        let old = std::mem::replace(&mut self.state.flags[days::CLOCK], stop);
        if self.skipping() || old == stop {
            return 0;
        }
        let clock = Clock {
            from: clock_time(old),
            to: clock_time(stop),
            start: self.state.now,
        };
        self.state.clock = Some(clock);
        clock.length()
    }

    // Functions.

    fn arguments(&self, arguments: &[Argument]) -> Result<Arguments> {
        let value = |argument: &Argument| {
            Ok(match argument {
                Argument::Number(source) => Value::Number(self.machine.number(*source)),
                Argument::Formula(text) => Value::Number(self.machine.formula(text)?),
                Argument::Text(raw) => Value::Text(decode(raw)),
                Argument::Result(register) => Value::Result(*register),
            })
        };
        let values: Result<_> = arguments.iter().map(value).collect();
        Ok(Arguments { values: values? })
    }

    /// Whether the rest waits for the next frame.
    fn call(&mut self, game: &Game, number: u16, arguments: &[Argument]) -> Result<bool> {
        let function = functions::by_number(number).context("an unknown function")?;
        let a = self.arguments(arguments)?;
        match function.support {
            Support::Known => {}
            Support::Older => self.note(format!("{} is not quite the original's", function.name)),
            Support::Guessed => self.note(format!("{} is a guess", function.name)),
            Support::Ignored => {
                self.note(format!("{} is left out", function.name));
                return Ok(function.yields);
            }
        }
        self.perform(game, function.call, &a)?;
        Ok(function.yields)
    }

    fn until(&mut self, ticks: u64) {
        if ticks > 0 {
            self.state.wait = Some(Wait::Until(self.state.now + ticks));
        }
    }

    fn perform(&mut self, game: &Game, call: Call, a: &Arguments) -> Result<()> {
        let now = self.state.now;
        match call {
            // Pictures.
            Call::B | Call::BT | Call::BR => self.back(game, a, 0, false, a.int(3))?,
            Call::BC | Call::BCT | Call::BF => self.back(game, a, 0, true, a.int(3))?,
            Call::V | Call::VT => self.event_picture(game, a, 1)?,
            Call::H | Call::HT => self.event_picture(game, a, 2)?,
            Call::BD => {
                self.state.back = None;
                self.state.stage.change(now, None, 0, |scene| {
                    scene.back = None;
                    scene.bitmaps.clear();
                });
                self.state.stage.chips = None;
            }
            Call::SetBack | Call::SetCg | Call::SetBack2 | Call::SetCg2 => {
                let placed = matches!(call, Call::SetBack2 | Call::SetCg2);
                let picture = Back {
                    number: a.int(0),
                    set: matches!(call, Call::SetCg | Call::SetCg2).into(),
                    at: if placed { [a.int(1), a.int(2)] } else { [0; 2] },
                    change: a.int(if placed { 3 } else { 1 }),
                    // The source looks for the time in a place that these do not have.
                    time: if call == Call::SetBack2 {
                        a.or(6, -2)
                    } else {
                        -2
                    },
                    soft: 128,
                    keep: false,
                };
                self.show_back(game, &picture)?;
            }
            Call::VHFlag => {
                let set = if a.int(0) == 0 { 'v' } else { 'h' };
                let name = format!("{set}{:06}", a.int(1));
                self.marks.picture(&name);
                self.progress.seen.insert(name);
            }
            Call::GetBack => {}
            Call::SetBackPos => self.view([a.int(0), a.int(1), 800, 600], 0, 0),
            Call::SetBackPosZ => self.view([a.int(0), a.int(1), a.int(2), a.int(3)], 0, 0),
            Call::S | Call::SetBackScroll => {
                self.view([a.int(0), a.int(1), 800, 600], a.int(2), a.int(3));
            }
            Call::Z | Call::SetBackScrollZ => {
                let part = [a.int(0), a.int(1), a.int(2), a.int(3)];
                self.view(part, a.int(4), a.int(5));
            }
            Call::FI => self.fade([128; 3], -1, true),
            Call::FIF => self.fade([128; 3], a.int(0), true),
            Call::FO => self.fade([0; 3], -1, true),
            Call::FOF => self.fade([0; 3], a.int(0), true),
            Call::FB => self.fade(a.color(0), a.int(3), true),
            Call::SetBackFadeIn => self.fade([128; 3], a.int(0), a.or(1, 0) == 0),
            Call::SetBackFadeOut => self.fade([0; 3], a.int(0), a.or(1, 0) == 0),
            Call::SetBackFadeRGB => self.fade(a.color(0), a.int(3), a.or(4, 0) == 0),
            Call::PFI => self.drape(game, a, false, true),
            Call::PFO => self.drape(game, a, false, false),
            Call::PWI => self.drape(game, a, true, true),
            Call::PWO => self.drape(game, a, true, false),
            Call::Q => self.shake([0, 1, 2, 3].map(|index| a.int(index)), 256),
            Call::SetShake => {
                self.shake([0, 1, 2, 3].map(|index| a.int(index)), a.or(4, 256));
            }
            Call::StopShake => self.state.stage.shake = None,
            Call::F | Call::SetFlash => {
                let (rise, fall) = (self.span(a.int(3)), self.span(a.int(4)));
                self.state.stage.flash = (rise + fall > 0).then_some(Flash {
                    color: a.color(0),
                    start: now,
                    rise,
                    fall,
                });
                self.until(rise + fall);
            }
            Call::SetNoise => {
                let strength = if a.int(0) != 0 { a.or(1, 32) } else { 0 };
                let length = self.span(a.or(2, 30));
                let strength = [strength.clamp(0, 256) as f32; 4];
                self.state.stage.grain.go(strength, now, length, 0);
                self.until(length);
            }
            Call::LF | Call::SetLensFrea => {
                let length = self.fixed(a.int(2));
                self.state.stage.flare = (length > 0).then_some(Flare {
                    right: a.int(0) > 0,
                    back: a.int(1) > 0,
                    start: now,
                    length,
                });
            }

            Call::WE => {
                let time = a.int(1);
                self.wave(
                    a.int(0),
                    if time < 1 { 0 } else { self.fixed(time) },
                    a.or(2, 0),
                );
            }
            // The original puts its own numbers in the place of all that are not 0.
            Call::SetWavEffect => {
                let own = |index: usize, own: i32| if a.int(index) == 0 { 0 } else { own };
                self.wave(own(0, 128), self.fixed(own(1, 30)), 0);
            }
            Call::WER | Call::ResetWavEffect => self.state.stage.waves = None,
            Call::SetWarp => {
                let (length, times) = (self.fixed(a.or(2, 60)), a.or(3, 1).max(0) as u64);
                if a.or(7, 256) < 256 {
                    self.note("a lens leaves no traces".to_owned());
                }
                self.state.stage.warp = (length > 0).then_some(Warp {
                    round: a.or(0, 0) == 1,
                    level: a.or(1, 128),
                    at: [a.or(5, MIDDLE[0] as i32), a.or(6, MIDDLE[1] as i32)]
                        .map(|value| value as f32),
                    start: now,
                    length,
                    times,
                    back: a.or(4, 1) < 0,
                });
                self.state.wait = Some(Wait::Warp);
            }
            // It ends once it has gone so many ways more.
            Call::ResetWarp => {
                if let Some(warp) = &mut self.state.stage.warp {
                    let gone = (now - warp.start) / warp.length.max(1);
                    warp.times = gone + a.or(0, 1).max(1) as u64;
                    self.state.wait = Some(Wait::Warp);
                }
            }
            // The original counts rings but never draws them.
            Call::SetRipple => {
                let size = a.int(2).clamp(4, 255) as u64;
                let end = now + size.div_ceil((size - 1) / 64 + 1);
                self.state.rings = self.state.rings.map(|rings| rings.max(end));
            }
            Call::SetRippleSet => self.state.rings = (a.int(1) == 0).then_some(0),
            Call::WaitRipple => {
                let end = self.state.rings.unwrap_or(0);
                self.until(end.saturating_sub(now));
            }
            Call::SetRippleLost => {
                let seed = self.machine.next_random() as u16;
                self.state.stage.drowning = Some(Drowning { start: now, seed });
                self.until(Drowning::LENGTH);
            }

            // Pictures out of parts.
            Call::ShowChipBack => {
                let (kind, time) = (a.or(0, 0), a.or(1, -2));
                let way = self.way(game, kind, 128);
                let length = self.change_time(way.as_ref(), time);
                self.show(way, length, |_| ());
            }
            Call::PoseChipBack | Call::PlayChipBack => {
                if let Some(chips) = &mut self.state.stage.chips {
                    chips.held = call == Call::PoseChipBack;
                }
            }
            Call::SetChipBack => {
                let view = [a.int(1) as f32, a.int(2) as f32];
                self.hide_text();
                self.state.back = None;
                let chips = Chips::new(a.int(0), view);
                self.state.native_slots.clear();
                self.state.stage.begin_chips(now, chips);
            }
            Call::SetChipParts => self.set_tile(game, a),
            Call::SetChipScroll | Call::SetChipScroll2 | Call::SetChipScrollSpeed => {
                let relative = call == Call::SetChipScroll2;
                let speeds = call == Call::SetChipScrollSpeed;
                let length = self.fixed(a.int(2));
                let numbers = [a.int(0) as f32, a.int(1) as f32];
                if let Some(chips) = &mut self.state.stage.chips {
                    move_by(&mut chips.view, numbers, length, a.int(3), relative, speeds);
                }
            }
            Call::WaitChipScroll => self.state.wait = Some(Wait::View),
            Call::WaitChipScrollSpeed => self.state.wait = Some(Wait::ViewSpeed),
            // Files are read when they are needed.
            Call::SetChipCharCash | Call::ResetChipCharCash => {}
            Call::SetChipChar => self.set_person(game, a),
            Call::SetChipCharAni => {
                if let Some(slot) = self.person_slot(game, a.int(0), a.int(1), a.int(2))
                    && let Some(one) = self.someone_mut(a.int(0))
                {
                    let (blend, alpha, light) = (one.slot.blend, one.slot.alpha, one.slot.light);
                    one.slot = Bitmap {
                        blend,
                        alpha,
                        light,
                        ..slot
                    };
                }
            }
            Call::ResetChipChar => {
                if let Some(chips) = &mut self.state.stage.chips {
                    chips.people.retain(|one| one.number != a.int(0));
                }
            }
            Call::SetChipCharParam => {
                let (blend, alpha, plain) = blending(a.int(1), a.or(2, 0));
                if let Some(one) = self.someone_mut(a.int(0)) {
                    (one.slot.blend, one.slot.alpha) = (blend, alpha);
                }
                if plain {
                    self.note(format!("blending {} of a figure is left out", a.int(1)));
                }
            }
            Call::SetChipCharBright => {
                if let Some(one) = self.someone_mut(a.int(0)) {
                    one.slot.light = a.color(1);
                }
            }
            Call::SetChipCharMove | Call::SetChipCharMove2 | Call::SetChipCharMoveSpeed => {
                let relative = call == Call::SetChipCharMove2;
                let speeds = call == Call::SetChipCharMoveSpeed;
                let length = self.fixed(a.int(3));
                let numbers = [a.int(1) as f32, a.int(2) as f32];
                if let Some(one) = self.someone_mut(a.int(0)) {
                    move_by(&mut one.way, numbers, length, 0, relative, speeds);
                }
            }
            Call::GetChipCharMove | Call::GetChipCharMoveSpeed => {
                let way = self.someone(a.int(0)).map(|one| one.way);
                let numbers = way.map(|way| match call {
                    Call::GetChipCharMove => way.at,
                    _ => way.speed,
                });
                // Without that person the registers stay as they are.
                for (index, value) in numbers.into_iter().flatten().enumerate() {
                    self.machine.set(a.result(index + 1), value as i32);
                }
            }
            Call::CopyChipCharPos => {
                let to = self.someone(a.int(1)).map(|one| one.way.at);
                if let Some((one, to)) = self.someone_mut(a.int(0)).zip(to) {
                    one.way.go(to, 0, 0);
                }
            }
            Call::SetChipCharRev => {
                if let Some(one) = self.someone_mut(a.int(0)) {
                    one.mirrored = a.int(1) != 0;
                }
            }
            Call::ThroughChipCharAni
            | Call::WaitChipCharRepeat
            | Call::WaitChipCharAni
            | Call::WaitChipCharAniLoop => {
                let who = a.int(0);
                let usual = i32::from(call != Call::WaitChipCharRepeat);
                let leaves = call == Call::ThroughChipCharAni || a.or(1, usual) != 0;
                let waits = call != Call::WaitChipCharRepeat;
                if let Some(playing) = self.someone_mut(who).and_then(Person::playing) {
                    if leaves {
                        playing.leave();
                    }
                    // Something without end would never be over.
                    if waits && call != Call::ThroughChipCharAni {
                        playing.last_round();
                    }
                    let turns = playing.turns();
                    self.state.wait = match call {
                        Call::ThroughChipCharAni => None,
                        Call::WaitChipCharRepeat => Some(Wait::Stretch(who, turns)),
                        _ => Some(Wait::Act(who)),
                    };
                }
            }
            Call::WaitChipCharMove => self.state.wait = Some(Wait::Walk(a.int(0))),
            Call::SetSoundEvent => {
                let sounds: Vec<_> = (2..6).map(|index| a.int(index)).collect();
                let count = sounds.iter().position(|sound| *sound == -1);
                let sounds = sounds[..count.unwrap_or(sounds.len())].to_vec();
                if let Some(one) = self.someone_mut(a.int(0)) {
                    one.any = a.or(6, 0) != 0;
                    one.events.entry(a.int(1) as u16).or_default().sounds = sounds;
                }
            }
            Call::SetSoundEventVolume => {
                let volume = a.or(3, 255);
                if let Some(one) = self.someone_mut(a.int(0)) {
                    let event: &mut Sounds = one.events.entry(a.int(1) as u16).or_default();
                    match usize::try_from(a.int(2)) {
                        Ok(index) => {
                            if let Some(own) = event.volumes.get_mut(index) {
                                *own = volume;
                            }
                        }
                        Err(_) => event.volumes = [volume; 4],
                    }
                }
            }
            Call::SetPotaPota => {
                let length = a.or(2, 128).max(0) as u64;
                let random = self.machine.next_random();
                self.state.stage.stains = Some(Stains::new(a.or(0, 2), now, length, random));
                self.state.wait = Some(Wait::Frame(now + length));
            }

            // Colours.
            Call::SetTimeMode | Call::T => {
                self.state.tone = tone(a);
                (self.state.tone_back, self.state.tone_characters) = (None, None);
            }
            Call::SetTimeBack => self.state.tone_back = Some(tone(a)),
            Call::SetTimeChar => self.state.tone_characters = Some(tone(a)),
            Call::SetWeatherMode => self.state.rainy = a.or(0, 0) != 0,

            // Characters.
            Call::C | Call::SetChar => self.show_character(game, a, call == Call::C),
            Call::CW => {
                let who = a.int(0);
                let place = self.place(game, who, a.int(2));
                let looks = [a.or(3, 0), a.or(4, 128), a.or(5, 256)];
                let new = self.character(game, who, a.int(1), place, looks);
                self.state.coming.push(new);
            }
            Call::CR | Call::ResetChar => {
                let (who, way) = (a.int(0), a.or(1, 0));
                if way == 3 {
                    self.state.going.push(who);
                } else {
                    let to = match way {
                        1 => Some(-ASIDE),
                        2 => Some(ASIDE),
                        _ => None,
                    };
                    let length = if way < 0 { 0 } else { self.span(a.int(2)) };
                    self.send_away(who, to, length);
                    if call == Call::CR {
                        self.await_actor(who);
                    }
                }
            }
            Call::CRW => self.state.going.push(a.int(0)),
            Call::CP | Call::SetCharPose => {
                let way = if call == Call::CP { a.or(2, 0) } else { 0 };
                let length = if way < 0 { 0 } else { self.span(-1) };
                self.pose(game, a.int(0), a.int(1), length);
                if call == Call::CP {
                    self.await_actor(a.int(0));
                }
            }
            Call::CL | Call::SetCharLocate => {
                let time = if call == Call::CL { a.int(2) } else { -1 };
                let place = self.place(game, a.int(0), a.int(1));
                let length = self.span(time);
                self.act(a.int(0), [Some(place), None, None], length, true);
                if call == Call::CL {
                    self.await_actor(a.int(0));
                }
            }
            Call::CY | Call::SetCharLayer => {
                let characters = &mut self.state.stage.scene.characters;
                let who = characters.iter_mut().find(|one| one.who == a.int(0));
                if let Some(who) = who {
                    who.layer = a.int(1);
                }
            }
            Call::CB => {
                let light = a.int(1).clamp(0, 255) as f32;
                self.act(
                    a.int(0),
                    [None, None, Some(light)],
                    self.span(a.int(2)),
                    false,
                );
                self.await_actor(a.int(0));
            }
            Call::CA => {
                let alpha = a.int(1).clamp(0, 255) as f32;
                self.act(
                    a.int(0),
                    [None, Some(alpha), None],
                    self.span(a.int(2)),
                    false,
                );
                self.await_actor(a.int(0));
            }
            Call::WaitChar => self.await_actor(a.int(0)),

            // Text.
            Call::SetMessage | Call::AddMessage => {
                if call == Call::SetMessage {
                    self.count(a.int(2));
                    self.new_page(a.text(1), End::Page)?;
                } else {
                    self.more_text(a.text(1), End::Page)?;
                }
            }
            Call::SetMessageEx => {
                self.count(a.int(4));
                self.new_page(a.text(2), End::from_number(a.int(3)))?;
            }
            Call::SetChipMessage => {
                self.count(a.int(1));
                self.new_page(a.text(0), End::Runs)?;
                self.state.wait = None;
            }
            Call::SetMessage2 => {
                self.count(a.int(2));
                self.new_page(a.text(0), End::from_number(a.int(1)))?;
            }
            Call::AddMessage2 => self.more_text(a.text(0), End::from_number(a.int(1)))?,
            Call::ResetMessage => {
                self.hide_text();
                self.state.page = None;
            }
            Call::SetBlock => self.count(a.int(0)),
            Call::K | Call::WaitKey => {
                self.state.wait = Some(match self.state.demo {
                    Some(after) => Wait::Until(now + after),
                    None => Wait::Key,
                });
            }
            Call::KW | Call::SetMessageWait => {}
            Call::SetDemoFlag => {
                let after = self.fixed_always(a.or(1, 30));
                self.state.demo = (a.int(0) != 0).then_some(after);
            }
            Call::SetTextFormat => self.format_note(a),
            Call::SetTextSync => {
                let below = a.int(1);
                if let Some(note) = self.state.notes.get_mut(&a.int(0)) {
                    note.below = Some(below).filter(|below| *below >= 0);
                }
            }
            Call::SetText => self.write_note(a.int(0), a.text(1)),
            Call::SetTextEx => {
                let number = self.state.next_note;
                self.state.next_note += 1;
                self.write_note(number, a.text(0));
            }
            Call::WaitText => self.state.wait = Some(Wait::Note(a.int(0), false)),
            Call::ResetText => {
                if let Some(note) = self.state.notes.get_mut(&a.int(0)) {
                    note.text.clear();
                }
            }
            Call::ResetTextAll => {
                self.state.notes.clear();
                self.state.next_note = 0;
            }

            // Choices and scripts.
            Call::SetSelectMes | Call::SetSelectMesEx => {
                let leads = call == Call::SetSelectMesEx;
                let raw = self.fill(a.text(0));
                let text = text::plain(&text::parse(&raw));
                let flag = if leads { 2 } else { 1 };
                let pair = [a.int(flag) as u8, a.or(flag + 1, 0) as u8];
                self.state.choices.push(Choice {
                    text,
                    native: Some((raw, pair)),
                    script: leads.then(|| a.text(1).to_owned()),
                });
            }
            Call::SetSelect | Call::SetSelectEx => {
                ensure!(!self.state.choices.is_empty(), "a choice of nothing");
                let register = (call == Call::SetSelect).then(|| a.result(0));
                self.state.wait = Some(Wait::Choice(register));
                self.skip = Skip::Off;
            }
            Call::LoadScript => self.next_script = Some(a.text(0).to_owned()),
            Call::LoadScriptNum => self.next_script = Some(format!("{:05}", a.int(0))),
            Call::GameEnd | Call::SetTitle => {
                self.count_last();
                self.ended = true;
            }
            Call::SetReplayNo => {
                self.marks.replay(a.int(0));
                self.progress.replays.insert(a.int(0));
            }
            Call::SetFlag => self.set_flag(a.int(0), a.int(1)),
            Call::GetFlag => {
                let value = match usize::try_from(a.int(0)) {
                    Ok(index) if SHARED.contains(&index) => self.progress.flag(index),
                    Ok(index) => self.state.flags.get(index).copied().unwrap_or(0),
                    Err(_) => 0,
                };
                self.machine.set(a.result(1), value);
            }
            Call::SetGameFlag => self.share_flag(a.int(0), a.int(1)),
            Call::GetGameFlag => {
                let index = usize::try_from(a.int(0)).unwrap_or(FLAGS);
                self.machine.set(a.result(1), self.progress.flag(index));
            }
            Call::Mov2 => self.machine.set(a.result(0), a.int(1)),
            Call::Abs => self.machine.set(a.result(0), a.int(1).wrapping_abs()),
            Call::Sin | Call::Cos => {
                let turn = f64::from(a.int(1).rem_euclid(3600)) / 10.0;
                let (sin, cos) = turn.to_radians().sin_cos();
                let part = if call == Call::Sin { sin } else { cos };
                let value = part * f64::from(a.or(2, 4096));
                self.machine.set(a.result(0), value as i32);
            }
            Call::GetTime => self.machine.set(a.result(0), milliseconds(now)),
            Call::WaitTime => {
                let left = i64::from(a.int(0)) - i64::from(milliseconds(now));
                let ticks = (left.max(0) as u64 * TICKS_PER_SECOND).div_ceil(1000);
                if ticks > 0 {
                    self.state.wait = Some(Wait::Frame(now + ticks));
                }
            }
            Call::WaitFrame => self.until(self.fixed(a.int(0))),
            Call::GetSystemTime => {
                let clock = std::time::SystemTime::now();
                let time = clock
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                let [year, month, day] = calendar_date((time.as_secs() / 86_400) as i64);
                let hour = (time.as_secs() / 3600 % 24) as i32;
                for (index, value) in [hour, day, month, year].into_iter().enumerate() {
                    self.machine.set(a.result(index), value);
                }
            }

            // Days.
            Call::ViewClock => {
                let ticks = self.turn_clock(a.int(0));
                self.until(ticks);
            }
            Call::ViewCalender => {
                let own = self.state.skip_to.unwrap_or_else(|| self.state.date());
                let date = Date {
                    month: a.or(0, own.month),
                    day: a.or(1, own.day),
                };
                self.state.calendar = Some(Card {
                    date,
                    start: now,
                    closing: None,
                });
                self.state.wait = Some(Wait::Calendar);
                self.hide_text();
            }
            Call::SkipDate => {
                self.state.skip_to = (a.int(0) > 0).then_some(Date {
                    month: a.int(0),
                    day: a.int(1),
                });
            }
            Call::SetMapEvent => self.state.map.push(Meeting {
                who: a.int(0),
                place: a.int(1),
                clothes: a.or(2, 0),
                script: a.text(3).to_owned(),
            }),

            // Sound.
            Call::M => self.play_music(a.int(0), a.or(1, 0), a.or(2, 1) != 0, a.or(3, 255)),
            Call::PlayBgm => self.play_music(a.int(0), a.int(1), true, 255),
            Call::PlayBgmEx => {
                let (looping, volume) = (a.or(3, 1) != 0, a.or(4, 255));
                match a.int(0) {
                    stream @ 1..=2 => {
                        // AVG_PlayMusic on the two auxiliary streams does
                        // not pass through AVG_PlayBGM's music-room unlock.
                        let tune = Tune::Play {
                            piece: a.int(1),
                            volume,
                            fade: self.fixed_always(a.or(2, 0)),
                            looping,
                        };
                        self.requests.push(Request::Stream(stream as u32, tune));
                    }
                    _ => self.play_music(a.int(1), a.int(2), looping, volume),
                }
            }
            Call::MS | Call::StopBgm => self.stop_music(a.or(0, 0)),
            Call::StopBgmEx => match a.int(0) {
                stream @ 1..=2 => {
                    let fade = self.fixed_always(a.or(1, 0));
                    let tune = Tune::Stop { fade };
                    self.requests.push(Request::Stream(stream as u32, tune));
                }
                _ => self.stop_music(a.or(1, 0)),
            },
            Call::MV | Call::SetVolumeBgm => self.music_volume(a.int(0), a.or(1, 0)),
            Call::SetVolumeBgmEx => match a.int(0) {
                stream @ 1..=2 => {
                    let tune = Tune::Volume {
                        volume: a.int(1),
                        fade: self.fixed_always(a.or(2, 0)),
                    };
                    self.requests.push(Request::Stream(stream as u32, tune));
                }
                _ => self.music_volume(a.int(1), a.or(2, 0)),
            },
            Call::MP => self.requests.push(Request::MusicPause(a.int(0) != 0)),
            Call::MW => self.until(self.state.music_fades.saturating_sub(now)),
            Call::MLW => {
                self.music_on |= self.state.music.is_some();
                self.state.wait = Some(Wait::Music);
            }
            Call::SE | Call::PlaySe => {
                let volume = if call == Call::SE { a.or(1, 255) } else { 255 };
                self.requests.push(Request::Sound {
                    channel: None,
                    sound: a.int(0),
                    volume,
                    fade: 0,
                    looping: false,
                });
            }
            Call::SEP | Call::PlaySeEx => {
                let (channel, sound) = (a.int(0), a.int(1));
                let (looping, volume) = (a.or(3, 1) != 0, a.or(4, 255));
                self.state.loops.remove(&channel);
                if looping {
                    self.state.loops.insert(channel, (sound, volume));
                } else {
                    self.sounds.insert(channel);
                }
                self.requests.push(Request::Sound {
                    channel: Some(channel),
                    sound,
                    volume,
                    fade: self.fixed_always(a.or(2, 0)),
                    looping,
                });
            }
            Call::SES | Call::StopSeEx => {
                let channel = a.int(0);
                self.state.loops.remove(&channel);
                self.sounds.remove(&channel);
                let fade = self.fixed_always(a.or(1, 0));
                self.requests.push(Request::SoundStop { channel, fade });
            }
            Call::SEV | Call::SetVolumeSe => {
                let (channel, volume) = (a.int(0), a.int(1));
                let fade = self.fixed_always(a.or(2, 0));
                self.state.sound_fades.insert(channel, now + fade);
                if let Some((_, own)) = self.state.loops.get_mut(&channel) {
                    *own = volume;
                }
                self.requests.push(Request::SoundVolume {
                    channel,
                    volume,
                    fade,
                });
            }
            Call::SEW => {
                let repeats = self.state.loops.contains_key(&a.int(0));
                self.state.wait = (!repeats).then_some(Wait::Sound(a.int(0)));
            }
            Call::SEVW => {
                let end = self.state.sound_fades.get(&a.int(0)).copied();
                self.until(end.unwrap_or(0).saturating_sub(now));
            }

            // Voices.
            Call::VV | Call::VA | Call::VB | Call::VC => {
                let line = a.int(3);
                self.speak(
                    game,
                    None,
                    a.int(0),
                    line,
                    a.or(1, 256),
                    a.or(2, 0),
                    a.or(4, 0),
                );
            }
            Call::VX => {
                let scene = Some(a.int(1)).filter(|scene| *scene >= 0);
                let (line, volume) = (a.int(2), a.or(3, 255));
                self.speak(game, scene, a.int(0), line, volume, a.or(4, 0), a.or(5, 0));
            }
            Call::SV | Call::SVEX => {
                let [scene, who, extra, volume, looping, channel] = match call {
                    Call::SV => [3, 6, 0, 1, 2, 4].map(|index| match index {
                        6 => -1,
                        index => a.int(index),
                    }),
                    _ => [0, 1, 2, 3, 4, 5].map(|index| a.int(index)),
                };
                let own = self.state.voice_volumes.get(&who).copied();
                let voice = Voice {
                    scene,
                    line: extra,
                    who: -1 - who,
                };
                let volume = if volume < 0 {
                    own.unwrap_or(256)
                } else {
                    volume
                };
                self.say(voice, volume, looping > 0, channel.max(0));
            }
            Call::VW => {
                self.state.wait = Some(Wait::Voice(a.or(0, 0)));
            }
            Call::VS => {
                let channel = a.or(1, 0);
                self.voices.remove(&channel);
                let fade = self.fixed_always(a.or(0, 0));
                self.requests.push(Request::VoiceStop { channel, fade });
            }
            Call::VI => {
                self.set_voice_scene([a.int(1), a.int(2)]);
            }
            Call::SetVolumeVoiceChar => {
                self.state.voice_volumes.insert(a.int(0), a.int(1));
            }
            Call::SetVolumeVoiceScript => self.state.script_volume = a.int(0).clamp(0, 256),

            // Weather.
            Call::R => {}
            Call::SetWeather => self.fall(a.int(0), [a.int(1), a.int(2), a.int(3)]),
            Call::RC | Call::ChangeWeather => {
                let [wind, speed, amount] = [a.int(0), a.int(1), a.int(2)];
                if let Some(weather) = &mut self.state.stage.weather {
                    weather.change(Strength {
                        wind,
                        speed,
                        amount,
                    });
                }
            }
            Call::RR | Call::ResetWeather | Call::StopSakura => {
                if let Some(weather) = &mut self.state.stage.weather {
                    weather.end();
                    self.state.wait = Some(Wait::Weather);
                }
            }
            Call::SetSakura => self.fall(1, [1, 10, a.int(0)]),

            // Slots.
            Call::SetBmp | Call::SetBmpEx => self.set_slot(call == Call::SetBmp, a),
            Call::ResetBmp | Call::ResetBmpAnime => {
                self.state.stage.slots.remove(&own_slot(a.int(0)));
                self.state.native_slots.remove(&own_slot(a.int(0)));
            }
            Call::ResetBmpAll => self.state.slots_end(),
            Call::SetBmpAnime => self.set_reel(game, a),
            Call::WaitBmpAnime => self.state.wait = Some(Wait::Reel(own_slot(a.int(0)))),
            Call::SetAvi => {
                self.state.films += 1;
                let number = self.state.films;
                self.films.insert(number);
                let mut slot = slot(plain_picture("mov", a.text(4)), 56);
                slot.movie = Some(number);
                slot.size = Some([a.int(2) as f32, a.int(3) as f32]);
                self.state.native_slots.remove(&a.int(1));
                self.state.stage.slots.insert(a.int(1), slot);
            }
            Call::ResetAvi => {
                self.state
                    .stage
                    .slots
                    .retain(|_, slot| slot.movie.is_none());
            }
            Call::WaitAvi => {
                let mut films = self.state.stage.slots.values();
                let film = films.find_map(|slot| slot.movie);
                self.state.wait = film.map(Wait::Film);
            }
            Call::SetBmpDisp
            | Call::SetBmpLayer
            | Call::SetBmpParam
            | Call::SetBmpRevParam
            | Call::SetBmpBright
            | Call::SetBmpMove
            | Call::SetBmpPos
            | Call::SetBmpZoom
            | Call::SetBmpZoom2 => self.change_slot(call, a),

            // Movies.
            Call::SetMovie => self.play_movie(game, a.int(0), 0),
            Call::SetOpening => self.play_movie(game, 0, 0),
            Call::SetEnding => {
                let ending = if a.int(1) == 1 || a.int(0) == 10 {
                    0
                } else {
                    a.int(0)
                };
                self.play_movie(game, 1, ending);
            }

            // Nothing in the source, or nothing for the reader.
            Call::W
            | Call::WR
            | Call::SetWindow
            | Call::ResetWindow
            | Call::SetBackCScope
            | Call::WaitBackCScope
            | Call::LockBackCScope
            | Call::SetBmp4Bmp
            | Call::SetAviFull
            | Call::WaitAviFull
            | Call::SetSceneNo
            | Call::SetEndingNo
            | Call::SetDemoFadeFlag
            | Call::VIB
            | Call::DebugBox => {}
            other => self.note(format!("{other:?} has no effect")),
        }
        Ok(())
    }

    fn set_flag(&mut self, index: i32, value: i32) {
        match usize::try_from(index) {
            Ok(index) if SHARED.contains(&index) => {
                self.share_flag(index as i32, value);
                let seen =
                    (ENDINGS + 1..ENDINGS + 14).filter(|flag| self.progress.flag(*flag) != 0);
                let seen = seen
                    .filter(|flag| !matches!(flag, 82 | 87 | 91 | 92))
                    .count();
                self.marks.flags |= self.progress.flags[ENDINGS] != seen as i32;
                self.progress.flags[ENDINGS] = seen as i32;
            }
            Ok(index) if index < FLAGS => self.state.flags[index] = value,
            _ => self.note(format!("there is no flag {index}")),
        }
    }

    fn share_flag(&mut self, index: i32, value: i32) {
        let place = usize::try_from(index).ok();
        match place.and_then(|place| self.progress.flags.get_mut(place)) {
            Some(flag) => {
                self.marks.flags |= *flag != value;
                *flag = value;
                if original::MUSIC.contains(&(index as usize))
                    && let Some(piece) = self
                        .tables
                        .music
                        .get(index as usize - original::MUSIC.start)
                {
                    if value == 1 {
                        self.progress.heard.insert(*piece);
                    } else {
                        self.progress.heard.remove(piece);
                    }
                }
            }
            None => self.note(format!("there is no shared flag {index}")),
        }
    }

    /// Ticks for sound, which skipping does not shorten.
    fn fixed_always(&self, time: i32) -> u64 {
        time.max(0) as u64 * 2
    }

    // Pictures.

    fn back(&mut self, game: &Game, a: &Arguments, set: i32, keep: bool, time: i32) -> Result<()> {
        let picture = Back {
            number: number(a.int(1), a.int(2)),
            set,
            at: [a.or(4, 0), a.or(5, 0)],
            change: a.int(0),
            time,
            soft: if a.values.len() > 6 {
                a.or(6, 128)
            } else {
                128
            },
            keep,
        };
        // Short forms have a place only if they have room for it.
        let picture = match a.values.len() {
            7.. => picture,
            4 => Back {
                at: [0; 2],
                time: -2,
                ..picture
            },
            _ => Back {
                at: [0; 2],
                ..picture
            },
        };
        self.show_back(game, &picture)
    }

    fn event_picture(&mut self, game: &Game, a: &Arguments, set: i32) -> Result<()> {
        let picture = Back {
            number: number(a.int(1), a.int(2)),
            set,
            at: [a.or(5, 0), a.or(6, 0)],
            change: a.int(0),
            time: a.int(3),
            soft: a.or(7, 128),
            keep: a.or(4, 0) != 0,
        };
        self.show_back(game, &picture)
    }

    /// The picture of a background, with its curves, and its sprite.
    fn back_picture(&mut self, game: &Game, number: i32, set: i32) -> (Picture, Option<Bitmap>) {
        let tone = self.state.tone_back.unwrap_or(self.state.tone);
        let (curves, chroma) = effect(tone / 4);
        let mut curves: Vec<_> = curves.map(str::to_owned).into_iter().collect();
        let (folder, name) = match set {
            0 => {
                let rain = i32::from(self.state.rainy);
                let file = |time: i32, rain: i32| {
                    let (scene, version) = (number / 10, number % 10);
                    format!("b{scene:03}{time}{rain}{version}")
                };
                let mut stem = file(tone % 4, rain);
                // A look that is not there is made from the one of a fine day.
                if !game.has("bak", &format!("{stem}.bmp"))
                    && game.has("bak", &(file(0, 0) + ".bmp"))
                {
                    self.note(format!("there is no background {stem}"));
                    stem = file(0, 0);
                    curves.extend(time_curves(tone).map(str::to_owned));
                }
                let own = format!("{stem}.amp");
                self.state.back_curves = game.has("bak", &own).then_some(own);
                ("bak", format!("{stem}.bmp"))
            }
            set => {
                let letter = if set == 1 { 'v' } else { 'h' };
                let stem = format!("{letter}{number:06}");
                self.marks.picture(&stem);
                self.progress.seen.insert(stem.clone());
                self.state.back_curves = None;
                ("grp", format!("{stem}.tga"))
            }
        };
        let sprite = name.rsplit_once('.').map(|(stem, _)| format!("{stem}.ani"));
        let picture = Picture {
            folder: folder.to_owned(),
            name,
            curves,
            chroma,
            key: None,
        };
        let animation = sprite.and_then(|name| match game.animation("grp", &name) {
            Ok(animation) => animation,
            Err(error) => {
                self.note(format!("grp/{name}: {error:#}"));
                None
            }
        });
        let sprite = animation.map(|animation| {
            let picture = Picture {
                folder: "grp".to_owned(),
                ..picture.clone()
            };
            let mut sprite = slot(picture, 5);
            sprite.playing = Some(Playing::new(animation, 0, 0, true));
            sprite.at = [WIDTH / 2.0, HEIGHT / 2.0];
            sprite
        });
        (picture, sprite)
    }

    fn show_back(&mut self, game: &Game, new: &Back) -> Result<()> {
        let mut number = new.number;
        let old = self.state.back;
        if number < -1 {
            let Some((old, _)) = old else {
                return Ok(());
            };
            number = old;
        }
        if new.change < 0 && old == Some((number, new.set)) {
            return Ok(());
        }
        self.hide_text();
        if new.set == 0 && number >= 0 {
            number = self.blossoms(game, number);
        }
        self.state.background_tone = Some(self.state.tone);
        self.state.back = (number >= 0).then_some((number, new.set));
        let picture = (number >= 0).then(|| self.back_picture(game, number, new.set));
        let (back, sprite) = match picture {
            Some((picture, sprite)) => (Some(picture), sprite),
            None => (None, None),
        };
        let coming = std::mem::take(&mut self.state.coming);
        let going = std::mem::take(&mut self.state.going);
        let way = self.way(game, new.change, new.soft);
        let length = self.change_time(way.as_ref(), new.time);
        let part = [new.at[0], new.at[1], 800, 600].map(|value| value as f32);
        self.state.stage.acts.clear();
        let keep = new.keep;
        self.show(way, length, |scene| {
            scene.back = back;
            scene.view = stage::Glide::lens(part);
            scene.bitmaps.clear();
            scene.bitmaps.extend(sprite.map(|sprite| (SPRITE, sprite)));
            let stays = |one: &Character| keep && one.who >= 0 && !going.contains(&one.who);
            scene.characters.retain(stays);
            for one in coming {
                scene.characters.retain(|other| other.who != one.who);
                scene.characters.push(one);
            }
        });
        self.state.stage.chips = None;
        Ok(())
    }

    /// Ticks for a change of the picture.
    fn change_time(&self, way: Option<&Way>, time: i32) -> u64 {
        let twice = match way {
            Some(Way::Black) => true,
            Some(Way::Lines) => time == -2,
            _ => false,
        };
        self.span(time) * if twice { 2 } else { 1 }
    }

    /// Changes the scene, and waits for that.
    fn show(&mut self, way: Option<Way>, length: u64, edit: impl FnOnce(&mut stage::Scene)) {
        let now = self.state.now;
        let stage = &mut self.state.stage;
        stage.change(now, way.clone(), length, edit);
        // Fading through black also ends an earlier fade.
        if way == Some(Way::Black) {
            stage.light = stage::Glide::at(EVEN);
            stage.curtain = None;
        }
        if way.is_some() {
            self.until(length);
        }
    }

    /// Cherry trees look different from day to day, and let petals fall.
    fn blossoms(&mut self, game: &Game, number: i32) -> i32 {
        let (scene, version) = (number / 10, number % 10);
        let groups = game.profile().cherries.iter();
        let mut group = groups
            .filter(|(first, last, bare)| (*first..=*last).contains(&scene) || scene == *bare);
        let scene = match group.next() {
            Some((first, _, bare)) => match self.state.date().blossom() {
                Some(look) => first + look,
                None => *bare,
            },
            None => scene,
        };
        let falls = game
            .profile()
            .cherries
            .iter()
            .any(|(first, ..)| *first == scene);
        let falling = self.state.stage.weather.is_some();
        if falls && !falling {
            self.fall(1, [1, 10, 32]);
        } else if !falls && let Some(weather) = &mut self.state.stage.weather {
            weather.end();
        }
        scene * 10 + version
    }

    /// How a number changes the picture; nothing changes it at once.
    fn way(&mut self, game: &Game, number: i32, soft: i32) -> Option<Way> {
        let soft = soft.clamp(1, 256) as f32 / 256.0;
        Some(match number {
            ..0 => return None,
            0 => Way::Black,
            1 => Way::Fade,
            2..=10 => Way::Wipe(number as u8 - 2, soft),
            11..=14 => Way::Zoom(number as u8 - 11),
            15 => Way::Page,
            16..=19 => Way::Slide(number as u8 - 16),
            20 => Way::Lines,
            21 => Way::Specks,
            22 => Way::Rings,
            23 => Way::Close,
            24 => Way::Roll,
            0x80.. => {
                let name = format!("f0{:03}.bmp", number & 0x7f);
                let back = number & 0x100 != 0;
                let curves = match (number & 0x600, back) {
                    (0x200, false) => Some("accel1.amp"),
                    (0x400, false) => Some("accel2.amp"),
                    (0x200, true) => Some("rev_accel1.amp"),
                    (0x400, true) => Some("rev_accel2.amp"),
                    _ => None,
                };
                let curves = curves.filter(|name| game.has("grp", name));
                Way::Pattern {
                    name,
                    // Curves for the way back turn the pattern as well.
                    bright_first: back && curves.is_none(),
                    flip: [number & 0x800 != 0, number & 0x1000 != 0],
                    curves: curves.map(str::to_owned),
                    soft,
                }
            }
            _ => {
                self.note(format!("a change of kind {number} is shown as a fade"));
                Way::Fade
            }
        })
    }

    fn view(&mut self, part: [i32; 4], time: i32, ease: i32) {
        let length = if time == 0 { 0 } else { self.fixed(time) };
        let part = part.map(|value| value as f32);
        let view = &mut self.state.stage.scene.view;
        view.go(part, self.state.now, length, ease % 3);
        self.until(length);
    }

    fn fade(&mut self, color: [i32; 3], time: i32, waits: bool) {
        let length = self.span(time);
        let [red, green, blue] = color.map(|value| value as f32);
        let stage = &mut self.state.stage;
        stage
            .light
            .go([red, green, blue, 0.0], self.state.now, length, 0);
        if color != [0; 3] {
            stage.curtain = None;
        }
        if waits {
            self.until(length);
        }
    }

    fn drape(&mut self, game: &Game, a: &Arguments, white: bool, opens: bool) {
        let name = format!("f{:04}.bmp", a.int(0));
        let there = game.has("grp", &name);
        let pattern = Way::Pattern {
            name: name.clone(),
            bright_first: a.or(2, 0) != 0,
            flip: [false; 2],
            curves: None,
            soft: 0.5,
        };
        if !there {
            self.note(format!("there is no pattern {name}"));
        }
        if a.or(3, 0) != 0 {
            self.note("a pattern that turns stands still".to_owned());
        }
        let length = self.span(a.int(1));
        let start = self.state.now;
        let stage = &mut self.state.stage;
        stage.light = stage::Glide::at(EVEN);
        stage.curtain = (!opens || length > 0).then_some(Curtain {
            pattern,
            white,
            opens,
            start,
            length,
        });
        self.until(length);
    }

    fn shake(&mut self, [kind, size, time, direction]: [i32; 4], speed: i32) {
        if self.skipping() {
            return;
        }
        let (kind, part) = match kind {
            0 => (stage::WAVE, Shaken::Picture),
            1 => (stage::JUMP, Shaken::Picture),
            2 => (stage::PULSE, Shaken::Picture),
            3 => (stage::WAVE, Shaken::Text),
            4 => (stage::JUMP, Shaken::Text),
            6 => (stage::WAVE, Shaken::Both),
            7 => (stage::JUMP, Shaken::Both),
            9 => (stage::ANYWHERE, Shaken::Picture),
            10 => (stage::ANYWHERE, Shaken::Text),
            11 => (stage::ANYWHERE, Shaken::Both),
            kind @ 12..=14 => (stage::TURN + kind - 12, Shaken::Picture),
            kind => {
                self.note(format!("shaking of kind {kind} is left out"));
                return;
            }
        };
        let length = self.fixed(time.max(0));
        let shake = Shake {
            kind,
            size: size.clamp(-1024, 1024) as f32,
            start: self.state.now,
            length,
            direction: direction.max(0),
            speed: speed.max(1),
        };
        self.state.stage.shake = Some((shake, part));
        if kind == stage::WAVE && part != Shaken::Text && length > 0 {
            self.hide_text();
        }
        self.until(length);
    }

    fn fall(&mut self, kind: i32, [wind, speed, amount]: [i32; 3]) {
        if kind != 1 {
            self.note(format!("weather of kind {kind} is not drawn"));
            return;
        }
        let strength = Strength {
            wind,
            speed,
            amount,
        };
        let random = self.machine.next_random();
        let weather = Weather::new(Kind::Petals, strength, false, random);
        self.state.stage.weather = Some(weather.on([WIDTH, HEIGHT]));
    }

    fn wave(&mut self, strength: i32, length: u64, kind: i32) {
        let now = self.state.now;
        let strength = [strength.clamp(0, 255) as f32; 4];
        let old = self.state.stage.waves.filter(|_| length > 0);
        let mut waves = old.unwrap_or(Waves {
            water: false,
            strength: stage::Glide::at([0.0; 4]),
            start: now,
        });
        waves.water = kind == 1;
        waves.strength.go(strength, now, length, 0);
        self.state.stage.waves = Some(waves);
        self.until(length);
    }

    // Pictures out of parts.

    fn someone(&self, number: i32) -> Option<&Person> {
        let chips = self.state.stage.chips.as_ref()?;
        chips.people.iter().find(|one| one.number == number)
    }

    fn someone_mut(&mut self, number: i32) -> Option<&mut Person> {
        self.state.stage.chips.as_mut()?.person(number)
    }

    /// What people in the picture are heard doing.
    fn step_sounds(&mut self) {
        let noises = std::mem::take(&mut self.state.stage.noises);
        if self.skipping() {
            return;
        }
        for (sound, volume, side) in noises {
            self.requests.push(Request::Noise {
                sound,
                volume,
                side: (side * 100.0) as i32,
            });
        }
    }

    fn set_tile(&mut self, game: &Game, a: &Arguments) {
        let Some(number) = self.state.stage.chips.as_ref().map(|chips| chips.number) else {
            return;
        };
        let tone = self.state.tone_back.unwrap_or(self.state.tone);
        let stem = |tone: i32| format!("tb{number:02}{tone}{:02}", a.int(0));
        let find = |stem: String| {
            let names = ["ani", "bmp"].map(|ending| format!("{stem}.{ending}"));
            names.into_iter().find(|name| game.has("grp", name))
        };
        let own = find(stem(tone));
        let mut curves = Vec::new();
        let name = own.or_else(|| {
            curves.extend(time_curves(tone).map(str::to_owned));
            find(stem(0))
        });
        let Some(name) = name else {
            self.note(format!("there is no part {}", stem(tone)));
            return;
        };
        let mut picture = plain_picture("grp", &name);
        picture.curves = curves;
        picture.key = key(a.int(8));
        let size = [a.int(3).max(0) as f32, a.int(4).max(0) as f32];
        let mut slot = slot(picture, 0);
        slot.at = [a.int(1) as f32, a.int(2) as f32];
        if name.ends_with(".ani") {
            slot.playing = self.animation(game, &name, 0);
            if slot.playing.is_none() {
                return;
            }
        } else {
            slot.part = Some([0.0, 0.0, size[0], size[1]]);
        }
        let plain;
        (slot.blend, slot.alpha, plain) = blending(a.or(11, 0), a.or(12, 0));
        if plain {
            self.note(format!("blending {} of a part is left out", a.int(11)));
        }
        let step = a.int(5).max(0);
        let tile = Tile {
            slot,
            size,
            step: step as f32,
            times: if step > 0 {
                a.int(6)
            } else {
                a.int(6).clamp(0, 1)
            },
            depth: a.int(7) as f32,
            layer: a.int(9),
        };
        let chips = self.state.stage.chips.as_mut();
        if chips.is_some_and(|chips| !chips.put(tile)) {
            self.note("a picture has too many parts".to_owned());
        }
    }

    /// An animation that runs so often; 0 is without end.
    fn animation(&mut self, game: &Game, name: &str, rounds: i32) -> Option<Playing> {
        match game.animation("grp", name) {
            Ok(Some(animation)) => Some(Playing::new(animation, 0, rounds.max(0) as u32, true)),
            Ok(None) => {
                self.note(format!("there is no animation {name}"));
                None
            }
            Err(error) => {
                self.note(format!("grp/{name}: {error:#}"));
                None
            }
        }
    }

    fn person_slot(&mut self, game: &Game, who: i32, pose: i32, rounds: i32) -> Option<Bitmap> {
        let chips = self.state.stage.chips.as_ref()?;
        let tone = self.state.tone_characters.unwrap_or(self.state.tone);
        let back = self.state.tone_back.unwrap_or(self.state.tone);
        let own = format!("tb{:02}{back}.amp", chips.number);
        let mut picture = plain_picture("grp", &format!("tc{who:02}0{pose:04}.ani"));
        if self.state.tone_characters.is_none() && game.has("grp", &own) {
            picture.curves.push(own);
        } else {
            picture.curves.extend(time_curves(tone).map(str::to_owned));
        }
        let name = picture.name.clone();
        let mut slot = slot(picture, 0);
        slot.playing = Some(self.animation(game, &name, rounds)?);
        Some(slot)
    }

    fn set_person(&mut self, game: &Game, a: &Arguments) {
        let who = a.int(0);
        let Some(slot) = self.person_slot(game, who, a.int(1), a.int(4)) else {
            return;
        };
        let person = Person::new(who, slot, [a.int(2) as f32, a.int(3) as f32], a.int(5));
        let chips = self.state.stage.chips.as_mut();
        if chips.is_some_and(|chips| !chips.come(person)) {
            self.note("a picture has too many people".to_owned());
        }
    }

    // Characters.

    /// The middle of a character at a place, or where the character is.
    fn place(&self, game: &Game, who: i32, place: i32) -> f32 {
        let characters = &self.state.stage.scene.characters;
        let there = characters.iter().find(|one| one.who == who);
        let going = self.state.stage.acts.iter().find(|act| act.who == who);
        if let (..0, Some(there)) = (place, there) {
            return going.map_or(there.x, |act| act.to[0]);
        }
        let place = usize::try_from(place).unwrap_or(1);
        let offset = game.profile().places.get(place).copied().unwrap_or(0);
        WIDTH / 2.0 + offset as f32
    }

    /// `looks` are layer, brightness and opacity.
    fn character(
        &self,
        game: &Game,
        who: i32,
        pose: i32,
        x: f32,
        [layer, light, alpha]: [i32; 3],
    ) -> Character {
        let tone = self.state.tone_characters.unwrap_or(self.state.tone);
        let own = self.state.back_curves.clone();
        let own = own.filter(|_| self.state.tone_characters.is_none());
        let first = own.or_else(|| time_curves(tone).map(str::to_owned));
        let rain = self.state.rainy.then(|| "rain.amp".to_owned());
        let (last, chroma) = effect(tone / 4);
        let mut curves: Vec<_> = first.into_iter().chain(rain).collect();
        curves.extend(last.map(str::to_owned));
        // The curves of a background lie next to it.
        let folder = "char".to_owned();
        for name in &mut curves {
            if game.has("bak", name) {
                *name = format!("bak/{name}");
            }
        }
        Character {
            who,
            picture: Picture {
                folder,
                name: format!("c{who:03}{pose:05}.tga"),
                curves,
                chroma,
                key: None,
            },
            x,
            scale: 1.0,
            light: light.clamp(0, 255),
            layer,
            alpha: alpha.clamp(0, 255),
        }
    }

    fn show_character(&mut self, game: &Game, a: &Arguments, waits: bool) {
        let who = a.int(0);
        let way = match a.int(3) {
            -1 => 0,
            -2 => -1,
            way => way,
        };
        let place = if waits { a.int(2) } else { a.or(2, 1) };
        let x = self.place(game, who, place);
        let looks = [a.or(4, 0), a.or(5, 128), a.or(6, 256)];
        let new = self.character(game, who, a.int(1), x, looks);
        if way == 3 {
            self.state.coming.push(new);
            return;
        }
        let length = if way < 0 { 0 } else { self.span(a.int(7)) };
        let characters = &mut self.state.stage.scene.characters;
        let there = characters.iter().any(|one| one.who == who);
        let to = [x, new.alpha as f32, new.light as f32];
        if there {
            self.replace(new, length);
            self.act(who, to.map(Some), length, true);
        } else {
            let from = match way {
                1 => [x - ASIDE, to[1], to[2]],
                2 => [x + ASIDE, to[1], to[2]],
                _ => [x, 0.0, to[2]],
            };
            characters.push(new);
            if length > 0 {
                self.start(Act {
                    who,
                    start: self.state.now,
                    length,
                    from,
                    to,
                    quick: matches!(way, 1 | 2),
                    leaves: false,
                });
            }
        }
        if waits {
            self.await_actor(who);
        }
    }

    /// Puts another picture in the place of a character, which fades in over the old one.
    fn replace(&mut self, new: Character, length: u64) {
        let who = new.who;
        let characters = &mut self.state.stage.scene.characters;
        characters.retain(|one| one.who != ghost(who));
        let Some(at) = characters.iter().position(|one| one.who == who) else {
            return;
        };
        let mut old = std::mem::replace(&mut characters[at], new);
        if length == 0 {
            return;
        }
        let light = old.light as f32;
        let (x, alpha) = (old.x, old.alpha as f32);
        old.who = ghost(who);
        characters.insert(at, old);
        let start = self.state.now;
        // The old one stays below until the new one is there.
        self.start(Act {
            who: ghost(who),
            start,
            length,
            from: [x, alpha, light],
            to: [x, alpha, light],
            quick: false,
            leaves: true,
        });
        let to = [x, alpha, light];
        self.start(Act {
            who,
            start,
            length,
            from: [x, 0.0, light],
            to,
            quick: false,
            leaves: false,
        });
    }

    fn pose(&mut self, game: &Game, who: i32, pose: i32, length: u64) {
        let characters = &self.state.stage.scene.characters;
        let Some(old) = characters.iter().find(|one| one.who == who).cloned() else {
            return;
        };
        let looks = [old.layer, old.light, old.alpha];
        let new = self.character(game, who, pose, old.x, looks);
        self.replace(new, length);
    }

    fn start(&mut self, act: Act) {
        self.state.stage.acts.retain(|other| other.who != act.who);
        self.state.stage.acts.push(act);
        // It begins where it comes from.
        let act = self.state.stage.acts.last().expect("just put there");
        let characters = &mut self.state.stage.scene.characters;
        if let Some(one) = characters.iter_mut().find(|one| one.who == act.who) {
            (one.x, one.alpha, one.light) = (act.from[0], act.from[1] as i32, act.from[2] as i32);
        }
    }

    /// Changes place, opacity and brightness of a character, as far as they are given.
    fn act(&mut self, who: i32, to: [Option<f32>; 3], length: u64, quick: bool) {
        let characters = &mut self.state.stage.scene.characters;
        let Some(one) = characters.iter_mut().find(|one| one.who == who) else {
            return;
        };
        let from = [one.x, one.alpha as f32, one.light as f32];
        let to = std::array::from_fn(|i| to[i].unwrap_or(from[i]));
        if length == 0 {
            (one.x, one.alpha, one.light) = (to[0], to[1] as i32, to[2] as i32);
            self.state.stage.acts.retain(|act| act.who != who);
            return;
        }
        self.start(Act {
            who,
            start: self.state.now,
            length,
            from,
            to,
            quick,
            leaves: false,
        });
    }

    fn send_away(&mut self, who: i32, aside: Option<f32>, length: u64) {
        let characters = &mut self.state.stage.scene.characters;
        characters.retain(|one| one.who != ghost(who) && (length > 0 || one.who != who));
        let Some(one) = characters.iter().find(|one| one.who == who) else {
            self.state.stage.acts.retain(|act| act.who != who);
            return;
        };
        let from = [one.x, one.alpha as f32, one.light as f32];
        let to = match aside {
            Some(aside) => [from[0] + aside, from[1], from[2]],
            None => [from[0], 0.0, from[2]],
        };
        self.start(Act {
            who,
            start: self.state.now,
            length,
            from,
            to,
            quick: false,
            leaves: true,
        });
    }

    fn await_actor(&mut self, who: i32) {
        if self.state.stage.acting(who) {
            self.state.wait = Some(Wait::Actor(who));
        }
    }

    // Notes.

    fn format_note(&mut self, a: &Arguments) {
        let format = Format {
            size: a.or(1, 20).clamp(4, 200) as f32,
            pitch: [a.or(6, 0) as f32, a.or(7, 0) as f32],
            width: a.or(4, WIDTH as i32).max(1) as f32,
        };
        let note = Note {
            format,
            at: [a.or(2, 0) as f32, a.or(3, 0) as f32],
            shadow: a.or(8, 0) != 0,
            waits: a.or(10, 0),
            text: String::new(),
            since: self.state.now,
            below: None,
        };
        self.state.notes.insert(a.int(0), note);
        if a.int(0) == 0 {
            self.state.next_note = 0;
        }
    }

    fn write_note(&mut self, number: i32, raw: &str) {
        let text = self.fill(raw);
        // The next notes look like the first one.
        let usual = self.state.notes.get(&0).cloned();
        let now = self.state.now;
        let new = |usual: Option<Note>| {
            usual.map(|note| Note {
                below: Some(number - 1),
                ..note
            })
        };
        let note = self.state.notes.remove(&number).or_else(|| new(usual));
        let Some(mut note) = note else {
            self.problems.insert("text without a format".to_owned());
            return;
        };
        (note.text, note.since) = (text, now);
        if let Some(other) = note.below.and_then(|below| self.state.notes.get(&below)) {
            let (block, _) = self.note_block(other);
            note.at = [other.at[0], other.at[1] + block.height];
        }
        let waits = note.waits;
        self.state.notes.insert(number, note);
        if waits < 2 {
            self.state.wait = Some(Wait::Note(number, waits == 0));
        }
    }

    // Slots.

    fn set_slot(&mut self, own: bool, a: &Arguments) {
        let (name, layer) = (a.text(2), a.int(3));
        let pack = a.text(if own { 8 } else { 6 });
        let folder = if pack.is_empty() { "grp" } else { pack };
        let mut picture = plain_picture(folder, name);
        match a.int(1) {
            // The number of a colour in a picture's own table.
            0 if a.int(4) >= 0 => self.note("a slot shows all of its 256 colours".to_owned()),
            _ => picture.key = key(a.int(4)),
        }
        if own {
            own_tint(&mut picture, a.text(5), a.or(6, 256));
        } else {
            self.tint(&mut picture, a.or(5, 1) == 1);
        }
        if name == "back" {
            let Some(back) = self.state.stage.scene.back.clone() else {
                return;
            };
            picture = back;
        }
        let mut new = slot(picture, layer);
        if own {
            new.light = [a.or(7, 128).clamp(0, 255); 3];
        }
        let number = a.int(0);
        // DISP.H: BMP_256P=0, BMP_TRUE=3 for a 32-bit display.
        let bitmap = original::Slot {
            number,
            name: name.into(),
            folder: folder.into(),
            film: false,
            tone: if own { -1 } else { a.or(5, 1) },
            curves: if own { a.text(5).into() } else { String::new() },
            chroma: if own { a.or(6, 256) } else { 256 },
            brightness: new.light[0] as u8,
            depth: if a.int(1) == 0 { 0 } else { 3 },
            shown: true,
            blend: [0, 0],
            mirror: 0,
            light: [128; 3],
            rounds: 0,
            layer,
            key: a.int(4),
            at: [0; 2],
            size: [0; 2],
            part: [0; 4],
            zoom: [0; 3],
        };
        self.state.native_slots.insert(number, bitmap);
        self.state.stage.slots.insert(number, new);
    }

    /// Gives a slot the colours of characters or of the background.
    fn tint(&self, picture: &mut Picture, characters: bool) {
        let tone = match characters {
            true => self.state.tone_characters.unwrap_or(self.state.tone),
            false => self.state.tone_back.unwrap_or(self.state.tone),
        };
        if characters {
            picture.curves.extend(time_curves(tone).map(str::to_owned));
        }
        let (curves, chroma) = effect(tone / 4);
        picture.curves.extend(curves.map(str::to_owned));
        picture.chroma = chroma;
    }

    fn set_reel(&mut self, game: &Game, a: &Arguments) {
        let new = self.reel(game, a.text(1), a.or(2, 0), a.or(3, -1), a.or(4, 1));
        if let Some(new) = new {
            self.state.native_slots.remove(&own_slot(a.int(0)));
            self.state.stage.slots.insert(own_slot(a.int(0)), new);
        }
    }

    /// A slot with a film that runs so often.
    fn reel(
        &mut self,
        game: &Game,
        name: &str,
        layer: i32,
        clear: i32,
        rounds: i32,
    ) -> Option<Bitmap> {
        let film = match game.film(name) {
            Ok(Some(film)) => film,
            Ok(None) => {
                self.note(format!("there is no film {name}"));
                return None;
            }
            Err(error) => {
                self.note(format!("mov/{name}: {error:#}"));
                return None;
            }
        };
        let mut picture = plain_picture("mov", name);
        picture.key = key(clear);
        let mut new = slot(picture, layer);
        new.reel = Some(Reel::new(&film, rounds.max(0) as u32));
        Some(new)
    }

    fn change_slot(&mut self, call: Call, a: &Arguments) {
        let across = |index: usize| a.int(index) as f32 * ACROSS;
        let down = |index: usize| a.int(index) as f32 * DOWN;
        let mut plain = false;
        let Some(slot) = self.state.stage.slots.get_mut(&a.int(0)) else {
            return;
        };
        match call {
            Call::SetBmpDisp => slot.shown = a.int(1) != 0,
            Call::SetBmpLayer => slot.layer = a.int(1),
            Call::SetBmpParam => {
                (slot.blend, slot.alpha, plain) = blending(a.int(1), a.or(2, 0));
            }
            Call::SetBmpRevParam => {
                slot.mirror = [a.int(1) & 0x10 != 0, a.int(1) & 0x20 != 0];
            }
            Call::SetBmpBright => {
                let first = a.int(1).clamp(0, 255);
                slot.light = [first, a.or(2, first), a.or(3, first)];
            }
            Call::SetBmpMove => slot.at = [across(1), down(2)],
            Call::SetBmpPos => {
                slot.at = [across(1), down(2)];
                slot.part = Some([across(3), down(4), across(5), down(6)]);
                slot.size = None;
            }
            Call::SetBmpZoom => {
                slot.at = [across(1), down(2)];
                slot.size = Some([across(3), down(4)]);
            }
            _ => {
                let zoom = 1.0 + a.int(3) as f32 / 256.0;
                slot.zoom = ([across(1), down(2)], zoom.max(0.0));
            }
        }
        if let Some(native) = self.state.native_slots.get_mut(&a.int(0)) {
            match call {
                Call::SetBmpDisp => native.shown = slot.shown,
                Call::SetBmpLayer => native.layer = slot.layer,
                Call::SetBmpParam => native.blend = [a.int(1), a.or(2, 0)],
                Call::SetBmpRevParam => native.mirror = a.int(1),
                Call::SetBmpBright => native.light = slot.light,
                Call::SetBmpMove => native.at = [a.int(1), a.int(2)],
                Call::SetBmpPos => {
                    native.at = [a.int(1), a.int(2)];
                    native.part = [a.int(3), a.int(4), a.int(5), a.int(6)];
                    native.size = [a.int(5), a.int(6)];
                }
                Call::SetBmpZoom => {
                    native.at = [a.int(1), a.int(2)];
                    native.size = [a.int(3), a.int(4)];
                }
                Call::SetBmpZoom2 => native.zoom = [a.int(1), a.int(2), a.int(3)],
                _ => {}
            }
        }
        if plain {
            self.note(format!("blending {} of a slot is left out", a.int(1)));
        }
    }

    // Sound.

    fn play_music(&mut self, piece: i32, fade: i32, looping: bool, volume: i32) {
        if piece < 0 {
            return self.stop_music(fade);
        }
        self.progress.heard.insert(piece);
        if let Some((flag, _)) = original::MUSIC
            .zip(&self.tables.music)
            .find(|(_, number)| **number == piece)
        {
            self.marks.flags |= self.progress.flag(flag) != 1;
            self.progress.flags[flag] = 1;
        }
        if self.state.music.is_some_and(|(old, ..)| old == piece) {
            return;
        }
        self.state.music = Some((piece, volume, looping));
        self.music_on = true;
        let fade = self.fixed_always(fade);
        self.requests.push(Request::Music {
            piece,
            volume,
            fade,
            looping,
        });
    }

    fn stop_music(&mut self, fade: i32) {
        self.state.music = None;
        let fade = self.fixed_always(fade);
        self.state.music_fades = self.state.now + fade;
        self.requests.push(Request::MusicStop { fade });
    }

    fn music_volume(&mut self, volume: i32, fade: i32) {
        if let Some((_, own, _)) = &mut self.state.music {
            *own = volume;
        }
        let fade = self.fixed_always(fade);
        self.state.music_fades = self.state.now + fade;
        self.requests.push(Request::MusicVolume { volume, fade });
    }

    #[allow(clippy::too_many_arguments)]
    fn speak(
        &mut self,
        game: &Game,
        scene: Option<i32>,
        who: i32,
        line: i32,
        volume: i32,
        looping: i32,
        channel: i32,
    ) {
        let profile = game.profile();
        let (others, first) = profile.others;
        let side = who >= first && !profile.own.contains(&who);
        let own = self.state.voice_scene;
        let scene = scene.or(own);
        let voice = Voice {
            scene: scene.unwrap_or_else(|| scenario(&self.machine.script)),
            line,
            who: if side { others } else { who },
        };
        self.state.voices.push(voice);
        self.say(voice, volume, looping != 0, channel);
    }

    fn say(&mut self, voice: Voice, volume: i32, looping: bool, channel: i32) {
        // While text is skipped nobody speaks.
        if self.skipping() {
            return;
        }
        let volume = (volume.clamp(0, 256) * self.state.script_volume / 256).min(255);
        if !looping {
            self.voices.insert(channel);
        }
        self.requests.push(Request::Voice(Speech {
            voice,
            channel,
            volume,
            looping,
        }));
    }

    fn play_movie(&mut self, game: &Game, kind: i32, ending: i32) {
        // Each has its music in a piece of its own.
        let (name, piece) = match kind {
            0 => ("TH2_OP_".to_owned(), Some(0)),
            1 => (format!("TH2_ED_{ending:02}_"), Some(50)),
            2 => ("TH2_TR_".to_owned(), Some(99)),
            _ => ("Leaf_".to_owned(), None),
        };
        if game.movie(&name).is_some() {
            self.state.music = None;
            if let Some(piece) = piece {
                self.play_music(piece, 0, false, 255);
            }
        }
        self.hide_text();
        self.requests.push(Request::Movie(name));
        self.state.wait = Some(Wait::Movie);
    }
}

impl Live {
    /// Slots are the script's own.
    fn slots_end(&mut self) {
        self.stage.slots.clear();
        self.native_slots.clear();
    }
}

/// A background to show.
struct Back {
    number: i32,
    set: i32,
    at: [i32; 2],
    change: i32,
    time: i32,
    soft: i32,
    keep: bool,
}

/// The whole number of a picture, from its number and version.
fn number(scene: i32, version: i32) -> i32 {
    match scene {
        -1 => -1,
        ..0 => -2,
        scene => scene.saturating_mul(10).saturating_add(version.max(0)),
    }
}

fn tone(a: &Arguments) -> i32 {
    a.or(0, 0).clamp(0, 3) + a.or(1, 0).max(0) * 4
}

/// Script time in ticks of half the usual speed.
fn usual(time: i32) -> u64 {
    match time {
        -1 => 15,
        -2 => 30,
        time => time.max(0) as u64,
    }
}

fn plain_picture(folder: &str, name: &str) -> Picture {
    Picture {
        folder: folder.to_owned(),
        name: name.to_owned(),
        curves: Vec::new(),
        chroma: 1.0,
        key: None,
    }
}

/// Gives a picture curves of its own, and so much colour of 256.
fn own_tint(picture: &mut Picture, curves: &str, chroma: i32) {
    if !curves.is_empty() && !curves.eq_ignore_ascii_case("null") {
        picture.curves.push(curves.to_owned());
        picture.chroma = chroma.clamp(0, 256) as f32 / 256.0;
    }
}

/// A colour that is not there, unless the number says something else.
fn key(number: i32) -> Option<[u8; 3]> {
    let [red, green, blue, _] = u32::try_from(number).ok()?.to_le_bytes();
    Some([blue, green, red])
}

/// Below 0 is the last slot.
fn own_slot(number: i32) -> i32 {
    if number < 0 { LAST_SLOT } else { number }
}

/// How the numbers of a drawing blend: as a slot has it, its opacity, and whether that is
/// not all of it.
fn blending(number: i32, strength: i32) -> (i32, i32, bool) {
    match number {
        0 => (1, 255, false),
        1 => (3, 255, false),
        3 => (9, 255, false),
        5 => (6, 255, false),
        11 | 13 => (1, strength.clamp(0, 256) * 255 / 256, false),
        _ => (1, 255, true),
    }
}

/// Speeds are hundredths of a pixel in a tick.
fn move_by(
    way: &mut Mover,
    numbers: [f32; 2],
    length: u64,
    ease: i32,
    relative: bool,
    speeds: bool,
) {
    if speeds {
        return way.speed_up(numbers.map(|speed| speed / 100.0), length);
    }
    let to = match relative {
        true => [way.at[0] + numbers[0], way.at[1] + numbers[1]],
        false => numbers,
    };
    way.go(to, length, ease);
}

fn slot(picture: Picture, layer: i32) -> Bitmap {
    Bitmap {
        picture,
        playing: None,
        movie: None,
        reel: None,
        layer,
        shown: true,
        blend: 1,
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

/// Year, month and day, from the days since 1970.
fn calendar_date(days: i64) -> [i32; 3] {
    // Years begin in March here, so that a leap day is the last one.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let first = (153 * month + 2) / 5;
    let (month, turn) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + turn;
    [year as i32, month as i32, (day - first + 1) as i32]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_counted() {
        assert_eq!(calendar_date(0), [1970, 1, 1]);
        assert_eq!(calendar_date(11_016), [2000, 2, 29]);
        assert_eq!(calendar_date(20_811), [2026, 12, 24]);
    }

    #[test]
    fn the_clock_turns() {
        let clock = Clock {
            from: clock_time(0),
            to: clock_time(CLOCK_STOPS),
            start: 100,
        };
        assert_eq!(clock.look(100), (8 * 60 + 43, 0.0));
        assert_eq!(clock.look(100 + TURN + 1), (8 * 60 + 49, 1.0));
        let end = 100 + clock.length();
        assert_eq!(clock.look(end - TURN), (14 * 60 + 50, 1.0));
        assert_eq!(clock.look(end).1, 0.0);
    }
}
