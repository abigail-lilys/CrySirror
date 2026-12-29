// SPDX-License-Identifier: MPL-2.0
//! Turns a running [`Machine`] into things to draw and play, on an 800x600 screen.
//!
//! Image placement follows the reference. The text box, menus, clock and gallery are
//! this crate's own: the original ones are driven by `system.scr` and `startup.scr`,
//! which are not decoded. [`crate::effects`] draws effects and transitions.

use crate::{
    bytes::Cursor,
    effects,
    machine::{Background, Event, Machine, Progress, Scene, Scripts, Stop},
    profile::{Effect, Placement, Profile, Transition, find},
    prt::Image,
    resources::Game,
    waf::Sound,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

pub const WIDTH: f32 = 800.0;
pub const HEIGHT: f32 = 600.0;
pub const SLOTS: usize = 20;
/// Script delays, pans and transitions count in these. Both references read pans and
/// long delays as sixtieths of a second.
const TICKS_PER_SECOND: u64 = 60;
const BUDGET: usize = 20_000;
/// Size of all text.
pub const FONT: f32 = 24.0;
/// How many times larger large pages are.
const LARGE: usize = 2;
const LINE: f32 = 32.0;
const COLUMNS: usize = 56;
/// Lines in the text box; of longer pages it shows the end.
const LINES: usize = 4;
const BOX: [f32; 4] = [40.0, 440.0, 720.0, 148.0];
const WHITE: [u8; 4] = [255; 4];
const ACTIVE: [u8; 4] = [255, 220, 120, 255];
const SLOT: &[u8; 8] = b"KIDSLOT\x01";
const SYSTEM: &[u8; 8] = b"KIDCONF\x01";
const SYSTEM_FILE: &str = "system.kid";

/// Images as scripts name them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Asset {
    Background(String),
    Character(String),
    /// Made by the player itself.
    Effect(Effect),
    System(&'static str),
    MapLeader(u8, u8),
}

/// Sound as the player asks for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Track number.
    Music(i32),
    Sound(String),
    Voice(String),
}

pub trait Library: Scripts {
    fn image(&self, asset: &Asset) -> Result<Image>;

    /// Nothing when it is not known which file is meant.
    fn sound(&self, _: &Source) -> Result<Option<Sound>> {
        Ok(None)
    }

    /// The file of a movie, or nothing when the game lacks it.
    fn movie(&self, _: &str) -> Result<Option<String>> {
        Ok(None)
    }
}

impl Library for Game {
    fn image(&self, asset: &Asset) -> Result<Image> {
        match asset {
            Asset::Background(name) => self.background(name),
            Asset::Character(name) => self.character(name),
            Asset::Effect(effect) => Ok(effects::texture(*effect)),
            Asset::System(name) => self.picture(3, name),
            Asset::MapLeader(row, index) => crate::map::leader(*row, *index),
        }
    }

    fn sound(&self, source: &Source) -> Result<Option<Sound>> {
        match source {
            Source::Music(track) => self.track(*track).map(|name| self.music(&name)),
            Source::Sound(name) => Some(Game::sound(self, name)),
            Source::Voice(name) => Some(self.voice(name)),
        }
        .transpose()
    }

    fn movie(&self, name: &str) -> Result<Option<String>> {
        Game::movie(self, name)
    }
}

/// Where saves are kept.
pub trait Store {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, name: &str, data: &[u8]) -> Result<()>;
}

/// Rectangles are `x, y, width, height`.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Fill {
        rect: [f32; 4],
        color: [u8; 4],
    },
    /// `source` is in image pixels.
    Image {
        asset: Asset,
        source: [f32; 4],
        target: [f32; 4],
    },
    /// One line on a grid: ASCII takes half of `size`, everything else all of it.
    Text {
        at: [f32; 2],
        size: f32,
        color: [u8; 4],
        text: String,
    },
}

/// Drawn as one picture and then blended with `opacity`.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub opacity: f32,
    pub draws: Vec<Draw>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Repeats. The same track again only changes the volume.
    Music {
        track: i32,
        gain: f32,
    },
    StopMusic,
    /// A repeating sound goes on until the next one or [`Request::StopSound`].
    Sound {
        name: String,
        gain: f32,
        looping: bool,
    },
    StopSound,
    Voice {
        name: String,
        gain: f32,
    },
    StopVoice,
    /// Call [`Player::movie_done`] afterwards.
    Movie(String),
    MovieClose,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Confirm,
    Cancel,
    Up,
    Down,
    Left,
    Right,
    Point([f32; 2]),
    Click([f32; 2]),
    Log,
    Auto,
    Skip,
    HideBox,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Characters per second; 0 shows pages at once.
    pub text_speed: u8,
    /// Tenths of a second after a complete page.
    pub auto_delay: u8,
    pub skip_unread: bool,
    /// Music, sound, voice, each 0 to 10.
    pub volume: [u8; 3],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            text_speed: 40,
            auto_delay: 15,
            skip_unread: false,
            volume: [10; 3],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Title,
    Game,
    Menu,
    Log(usize),
    Save,
    Load,
    Config,
    Gallery(usize),
    /// Index in the sorted list of seen images.
    Picture(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Append(usize),
    New,
    Open(Screen),
    Back,
    Quit,
    Title,
    Slot(usize),
    Option(usize),
    Setting(usize),
    Picture(usize),
}

struct Entry {
    rect: [f32; 4],
    text: String,
    action: Action,
}

enum Wait {
    Run,
    /// `pause` is how long a pause inside the page lasts; without it the reader goes on.
    Text {
        since: u64,
        whole: bool,
        pause: Option<u64>,
    },
    Choice,
    Until(u64),
    Movie,
}

/// The change from one picture to the next.
struct Fade {
    old: Vec<Draw>,
    transition: Transition,
    start: u64,
    length: u64,
}

struct Running {
    number: i32,
    effect: Effect,
    start: u64,
}

struct Pan {
    from: [f32; 4],
    start: u64,
    end: u64,
}

pub struct Player<L> {
    pub machine: Machine,
    pub library: L,
    pub config: Config,
    pub auto: bool,
    pub skip: bool,
    /// Set by the host while a voice is audible; automatic mode waits for it.
    pub voice_playing: bool,
    store: Arc<dyn Store + Send + Sync>,
    screen: Screen,
    /// Where [`Action::Back`] leads.
    back: Vec<Screen>,
    selected: usize,
    box_off: bool,
    now: u64,
    wait: Wait,
    pan: Option<Pan>,
    fade: Option<Fade>,
    running: Vec<Running>,
    score: Option<[i32; 2]>,
    /// Surface changes that the picture has not applied yet.
    surface_ops: Vec<crate::surface::SurfaceOp>,
    slots: Vec<Option<String>>,
    images: BTreeMap<Asset, Arc<Image>>,
    requests: Vec<Request>,
    seed: u64,
}

fn inside(rect: [f32; 4], [x, y]: [f32; 2]) -> bool {
    x >= rect[0] && y >= rect[1] && x < rect[0] + rect[2] && y < rect[1] + rect[3]
}

/// Width in half cells.
pub(crate) fn cells(character: char) -> usize {
    // Half-width kana also take half a cell.
    if character.is_ascii() || matches!(character, '\u{ff61}'..='\u{ff9f}') {
        1
    } else {
        2
    }
}

/// Breaks text into lines of `columns` half cells; words of ASCII stay together.
pub fn wrap(text: &str, columns: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut width = 0;
        for character in paragraph.chars() {
            if width + cells(character) > columns {
                let tail = match line.rfind(' ') {
                    Some(at) if character.is_ascii_graphic() => line.split_off(at + 1),
                    _ => String::new(),
                };
                lines.push(std::mem::replace(&mut line, tail));
                width = line.chars().map(cells).sum();
                if character == ' ' && line.is_empty() {
                    continue;
                }
            }
            width += cells(character);
            line.push(character);
        }
        lines.push(line);
    }
    lines
}

fn slot_name(slot: usize) -> String {
    format!("save{slot:02}.kid")
}

/// The first line of a slot, and the machine state behind it.
fn read_slot(data: &[u8]) -> Result<(String, &[u8])> {
    ensure!(data.starts_with(SLOT), "not a KID save slot");
    let mut input = Cursor::new(data, SLOT.len());
    let length = usize::from(input.u16()?);
    let label = String::from_utf8(input.take(length)?.to_vec())?;
    Ok((label, &data[input.at..]))
}

fn text(at: [f32; 2], color: [u8; 4], text: impl Into<String>) -> Draw {
    Draw::Text {
        at,
        size: FONT,
        color,
        text: text.into(),
    }
}

impl<L: Library> Player<L> {
    pub fn new(
        profile: &'static Profile,
        library: L,
        store: Box<dyn Store + Send + Sync>,
        seed: u64,
    ) -> Result<Self> {
        let mut machine = Machine::new(profile, &library, seed)?;
        let store: Arc<dyn Store + Send + Sync> = store.into();
        machine.native_store = Some(store.clone());
        let mut config = Config::default();
        if let Some(data) = store.read(SYSTEM_FILE)? {
            ensure!(data.starts_with(SYSTEM), "not KID settings");
            let raw = data.get(8..14).context("KID settings are cut off")?;
            config = Config {
                text_speed: raw[0],
                auto_delay: raw[1],
                skip_unread: raw[2] != 0,
                volume: [raw[3].min(10), raw[4].min(10), raw[5].min(10)],
            };
            machine.set_progress(Progress::load(&data[14..])?);
        }
        let mut player = Self {
            machine,
            library,
            config,
            auto: false,
            skip: false,
            voice_playing: false,
            store,
            screen: Screen::Title,
            back: Vec::new(),
            selected: 0,
            box_off: false,
            now: 0,
            wait: Wait::Run,
            pan: None,
            fade: None,
            running: Vec::new(),
            score: None,
            surface_ops: Vec::new(),
            slots: Vec::new(),
            images: BTreeMap::new(),
            requests: Vec::new(),
            seed,
        };
        player.read_slots()?;
        Ok(player)
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// An image that the current layers use.
    pub fn image(&self, asset: &Asset) -> Option<&Arc<Image>> {
        self.images.get(asset)
    }

    /// Whether the scenario used up its turn and wants the next one at once.
    pub fn busy(&self) -> bool {
        self.screen == Screen::Game && matches!(self.wait, Wait::Run)
    }

    pub fn movie_done(&mut self) {
        if matches!(self.wait, Wait::Movie) {
            self.wait = Wait::Run;
        }
    }

    fn read_slots(&mut self) -> Result<()> {
        self.slots.clear();
        for slot in 0..SLOTS {
            let data = self.store.read(&slot_name(slot))?;
            // A damaged slot must not hide the others.
            let label = data
                .map(|data| read_slot(&data).map_or("(読み込めません)".into(), |(label, _)| label));
            self.slots.push(label);
        }
        Ok(())
    }

    /// Writes settings and what was read and seen.
    pub fn save_system(&self) -> Result<()> {
        let config = &self.config;
        let mut data = SYSTEM.to_vec();
        data.extend([
            config.text_speed,
            config.auto_delay,
            config.skip_unread.into(),
        ]);
        data.extend(config.volume);
        data.extend(self.machine.progress.save());
        self.store.write(SYSTEM_FILE, &data)
    }

    pub fn can_save(&self) -> bool {
        matches!(self.wait, Wait::Text { pause: None, .. } | Wait::Choice)
    }

    pub fn save(&mut self, slot: usize) -> Result<()> {
        ensure!(slot < SLOTS && self.can_save(), "cannot save here");
        let page = &self.machine.scene().page.text;
        let label: String = page
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(24)
            .collect();
        let mut data = SLOT.to_vec();
        data.extend((label.len() as u16).to_le_bytes());
        data.extend(label.as_bytes());
        data.extend(self.machine.save());
        self.store.write(&slot_name(slot), &data)?;
        self.slots[slot] = Some(label);
        self.save_system()
    }

    pub fn load(&mut self, slot: usize) -> Result<()> {
        let data = self
            .store
            .read(&slot_name(slot))?
            .context("the save slot is empty")?;
        self.machine.load(read_slot(&data)?.1, &self.library)?;
        self.enter_game();
        let whole = Wait::Text {
            since: self.now,
            whole: true,
            pause: None,
        };
        self.wait = if self.machine.choice().is_some() {
            Wait::Choice
        } else {
            whole
        };
        self.play_events();
        Ok(())
    }

    fn enter_game(&mut self) {
        self.requests
            .extend([Request::StopMusic, Request::StopSound, Request::StopVoice]);
        self.back.clear();
        self.go(Screen::Game);
        (self.auto, self.skip, self.box_off) = (false, false, false);
        (self.fade, self.pan, self.wait) = (None, None, Wait::Run);
        self.running.clear();
    }

    fn start(&mut self, append: Option<usize>) -> Result<()> {
        // A different sequence for every new game of one session.
        self.seed = self
            .seed
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(self.now | 1);
        let start = match append {
            Some(i) => self
                .library
                .append_entries()
                .get(i)
                .context("KID append entry")?
                .as_str(),
            None => self.machine.profile.start,
        };
        let new = Machine::starting(self.machine.profile, start, &self.library, self.seed)?;
        let old = std::mem::replace(&mut self.machine, new);
        self.machine.native_store = Some(self.store.clone());
        self.machine.set_progress(old.progress);
        (self.machine.encoding, self.machine.lenient) = (old.encoding, old.lenient);
        self.enter_game();
        Ok(())
    }

    fn go(&mut self, screen: Screen) {
        (self.screen, self.selected) = (screen, 0);
    }

    fn open(&mut self, screen: Screen) {
        self.back.push(self.screen);
        self.go(screen);
    }

    fn close(&mut self) -> Result<()> {
        if self.screen == Screen::Config {
            self.save_system()?;
        }
        let screen = self.back.pop().unwrap_or(Screen::Title);
        self.go(screen);
        Ok(())
    }

    fn gain(&self, kind: usize) -> f32 {
        f32::from(self.config.volume[kind]) / 10.0
    }

    fn play_events(&mut self) {
        for event in self.machine.take_events() {
            let scaled =
                |volume: i32, kind: usize| volume.clamp(0, 100) as f32 / 100.0 * self.gain(kind);
            self.requests.push(match event {
                Event::Effect(number) => {
                    self.running.retain(|running| running.number != number);
                    let look = find(self.machine.profile.effects, number);
                    self.running.extend(look.map(|effect| Running {
                        number,
                        effect,
                        start: self.now,
                    }));
                    continue;
                }
                Event::EffectStop => {
                    let left = &self.machine.scene().effects;
                    // Short ones end by themselves.
                    self.running.retain(|running| {
                        running.effect.length().is_some() || left.contains(&running.number)
                    });
                    continue;
                }
                Event::Music { track, volume } => Request::Music {
                    track,
                    gain: scaled(volume, 0),
                },
                Event::MusicStop => Request::StopMusic,
                Event::Sound { looping: false, .. } if self.skip => continue,
                Event::Sound {
                    name,
                    volume,
                    looping,
                } => Request::Sound {
                    name,
                    gain: scaled(volume, 1),
                    looping,
                },
                Event::SoundStop => Request::StopSound,
                Event::VoiceStop => Request::StopVoice,
                Event::Voice(_) if self.skip => continue,
                Event::Voice(name) => Request::Voice {
                    name,
                    gain: self.gain(2),
                },
                // Unlocks belong to the original wallpaper menu.
                Event::MovieClose => Request::MovieClose,
                Event::Score(scores) => {
                    self.score = Some(scores);
                    continue;
                }
                Event::Wallpaper(_) => continue,
                Event::Surface(op) => {
                    self.surface_ops.push(op);
                    continue;
                }
            });
        }
    }

    fn skipping(&self) -> bool {
        self.skip && !matches!(self.wait, Wait::Choice)
    }

    /// Advances to `now` (milliseconds from any start) after handling input.
    pub fn update(&mut self, now: u64, inputs: &[Input]) -> Result<()> {
        let ticks = |now: u64| now * TICKS_PER_SECOND / 1000;
        let passed = ticks(now.max(self.now)) - ticks(self.now);
        self.now = self.now.max(now);
        self.machine.now = self.now;
        for input in inputs {
            self.input(*input)?;
        }
        if self.screen == Screen::Game {
            // After a long gap the other threads do not catch up.
            for _ in 0..passed.min(TICKS_PER_SECOND) {
                if !self.machine.needs_tick() || matches!(self.wait, Wait::Movie) {
                    break;
                }
                if self.machine.tick(&self.library)? {
                    (self.wait, self.fade, self.pan) = (Wait::Run, None, None);
                }
            }
            self.play_events();
            self.advance()?;
        }
        self.load_images()
    }

    fn input(&mut self, input: Input) -> Result<()> {
        let entries = self.entries();
        let hit = |point| entries.iter().position(|entry| inside(entry.rect, point));
        let mut chosen = None;
        match input {
            Input::Point(point) => {
                if let Some(index) = hit(point) {
                    self.selected = index;
                }
                return Ok(());
            }
            Input::Click(point) if !entries.is_empty() => {
                chosen = hit(point);
                if chosen.is_none() {
                    return Ok(());
                }
            }
            Input::Confirm if !entries.is_empty() => {
                chosen = Some(self.selected.min(entries.len() - 1))
            }
            Input::Up | Input::Left if !entries.is_empty() => {
                self.selected = self.selected.checked_sub(1).unwrap_or(entries.len() - 1);
                return Ok(());
            }
            Input::Down | Input::Right if !entries.is_empty() => {
                self.selected = (self.selected + 1) % entries.len();
                return Ok(());
            }
            _ => {}
        }
        if let Some(entry) = chosen.and_then(|index| entries.get(index)) {
            self.selected = chosen.unwrap_or_default();
            return self.act(entry.action);
        }
        match (self.screen, input) {
            (Screen::Title, _) => {}
            (Screen::Game, Input::Cancel) => self.open(Screen::Menu),
            (Screen::Game, Input::Up | Input::Log) => self.open(Screen::Log(0)),
            (Screen::Game, Input::Auto) => self.auto = !self.auto,
            (Screen::Game, Input::Skip) => self.skip = !self.skip,
            (Screen::Game, Input::HideBox) => self.box_off = !self.box_off,
            (Screen::Game, Input::Confirm | Input::Click(_) | Input::Down) => {
                if std::mem::take(&mut self.box_off) || std::mem::take(&mut self.skip) {
                    return Ok(());
                }
                self.next();
            }
            (Screen::Log(at), Input::Up) => {
                self.screen = Screen::Log((at + 1).min(self.machine.log.len().saturating_sub(1)));
            }
            (Screen::Log(0), Input::Down) => self.close()?,
            (Screen::Log(at), Input::Down) => self.screen = Screen::Log(at - 1),
            (Screen::Picture(_), Input::Confirm | Input::Click(_)) | (_, Input::Cancel) => {
                self.close()?
            }
            _ => {}
        }
        Ok(())
    }

    /// The reader goes on: first the rest of the page, then the next one.
    fn next(&mut self) {
        let done = self.page_done();
        if let Wait::Text { whole, .. } = &mut self.wait {
            if done {
                self.go_on();
            } else {
                *whole = true;
            }
        } else {
            self.machine.pressed = true;
        }
    }

    fn go_on(&mut self) {
        if matches!(self.wait, Wait::Text { pause: None, .. }) {
            self.machine.mark_read();
            self.requests.push(Request::StopVoice);
        }
        self.wait = Wait::Run;
    }

    fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::New => self.start(None)?,
            Action::Append(i) => self.start(Some(i))?,
            Action::Open(screen) => self.open(screen),
            Action::Back => self.close()?,
            Action::Quit => {
                self.save_system()?;
                self.requests.push(Request::Quit);
            }
            Action::Title => self.leave()?,
            Action::Slot(slot) if self.screen == Screen::Save => self.save(slot)?,
            Action::Slot(slot) => {
                if self.slots.get(slot).is_some_and(Option::is_some) {
                    self.load(slot)?;
                }
            }
            Action::Option(option) => {
                self.machine.choose(option)?;
                (self.wait, self.selected) = (Wait::Run, 0);
            }
            Action::Setting(index) => self.change(index),
            Action::Picture(index) => self.open(Screen::Picture(index)),
        }
        Ok(())
    }

    fn leave(&mut self) -> Result<()> {
        self.enter_game();
        self.go(Screen::Title);
        self.save_system()
    }

    fn change(&mut self, index: usize) {
        let step = |value: u8, choices: &[u8]| {
            let at = choices.iter().position(|choice| *choice == value);
            choices[at.map_or(0, |at| (at + 1) % choices.len())]
        };
        let config = &mut self.config;
        match index {
            0 => config.text_speed = step(config.text_speed, &[10, 20, 40, 80, 0]),
            1 => config.auto_delay = step(config.auto_delay, &[5, 10, 15, 20, 30]),
            2 => config.skip_unread = !config.skip_unread,
            _ => {
                let volume = &mut config.volume[(index - 3).min(2)];
                *volume = if *volume == 0 { 10 } else { *volume - 1 };
                if let (3, Some((track, volume))) = (index, self.machine.scene().music) {
                    let gain = volume.clamp(0, 100) as f32 / 100.0 * self.gain(0);
                    self.requests.push(Request::Music { track, gain });
                }
            }
        }
    }

    /// How many characters of the page are visible.
    fn shown(&self) -> usize {
        match self.wait {
            Wait::Text {
                since,
                whole: false,
                ..
            } if self.config.text_speed > 0 => {
                let new = (self.now - since) * u64::from(self.config.text_speed) / 1000;
                self.machine.shown_before() + new as usize
            }
            _ => usize::MAX,
        }
    }

    fn page_done(&self) -> bool {
        self.shown() >= self.machine.scene().page.text.chars().count()
    }

    /// When the last character appears.
    fn page_end(&self, since: u64) -> u64 {
        let count = self.machine.scene().page.text.chars().count();
        let new = count.saturating_sub(self.machine.shown_before()) as u64;
        let speed = u64::from(self.config.text_speed);
        since + (new * 1000).checked_div(speed).unwrap_or(0)
    }

    fn advance(&mut self) -> Result<()> {
        let skipping = self.skipping();
        match self.wait {
            Wait::Until(end) if self.now >= end || skipping => {
                (self.wait, self.fade, self.pan) = (Wait::Run, None, None);
            }
            Wait::Text { .. } if skipping => self.go_on(),
            Wait::Text {
                since,
                pause: Some(length),
                ..
            } if self.now >= self.page_end(since) + length => self.go_on(),
            Wait::Text {
                since, pause: None, ..
            } if self.auto && self.page_done() && !self.voice_playing => {
                let delay = u64::from(self.config.auto_delay) * 100;
                if self.now >= self.page_end(since) + delay {
                    self.go_on();
                }
            }
            _ => {}
        }
        let now = self.now;
        let over = |running: &Running| {
            let length = running.effect.length();
            length.is_some_and(|length| now >= running.start + length)
        };
        self.running.retain(|running| !over(running));
        // Scripts may loop without ever taking time.
        for _ in 0..1000 {
            if !matches!(self.wait, Wait::Run) {
                break;
            }
            self.score = None;
            let before = self.machine.scene().clone();
            let picture = self.scene_draws(&before);
            let mut stop = self.machine.run(&self.library, BUDGET);
            if let Some(slot) = self.machine.restore_slot.take() {
                self.machine.restore_checkpoint(slot, &self.library)?;
                self.enter_game();
                stop = Ok(Stop::Text);
            }
            // Skipping stops at the first page that was not read before.
            let unread = matches!(stop, Ok(Stop::Text)) && !self.machine.page_was_read();
            self.skip &= self.config.skip_unread || !unread;
            self.play_events();
            let skip = self.skip;
            let until =
                |ticks: i32| self.now + u64::try_from(ticks).unwrap_or(0) * 1000 / TICKS_PER_SECOND;
            match stop? {
                Stop::Text => {
                    if self.machine.profile == &crate::profile::NEVER7 {
                        self.machine.checkpoint = Some(self.machine.save());
                    }
                    self.wait = Wait::Text {
                        since: self.now,
                        whole: false,
                        pause: None,
                    }
                }
                Stop::Pause(_) if skip => {}
                Stop::Pause(ticks) => {
                    self.wait = Wait::Text {
                        since: self.now,
                        whole: false,
                        pause: Some(until(ticks) - self.now),
                    }
                }
                Stop::Choice => {
                    (self.wait, self.skip, self.selected) = (Wait::Choice, false, 0);
                }
                Stop::Scene { transition, ticks } => {
                    let length = match ticks {
                        Some(ticks) => until(ticks) - self.now,
                        None => effects::transition_ms(transition),
                    };
                    (self.fade, self.pan) = (None, None);
                    if !skip && length > 0 {
                        self.fade = Some(Fade {
                            old: picture,
                            transition,
                            start: self.now,
                            length,
                        });
                        self.wait = Wait::Until(self.now + length);
                    }
                }
                Stop::Pan { from, ticks } => {
                    let end = until(ticks);
                    if !skip && end > self.now {
                        let from = self.view(&before.background, from)?;
                        self.pan = Some(Pan {
                            from,
                            start: self.now,
                            end,
                        });
                        self.wait = Wait::Until(end);
                    }
                }
                Stop::Delay(ticks) if !skip => self.wait = Wait::Until(until(ticks)),
                Stop::Delay(_) => {}
                Stop::Movie(name) => {
                    self.requests.push(Request::Movie(name));
                    self.wait = Wait::Movie;
                }
                Stop::End => self.leave()?,
                Stop::Budget => break,
            }
            if self.screen != Screen::Game {
                break;
            }
        }
        Ok(())
    }

    fn view(&mut self, background: &Background, view: Option<[i32; 4]>) -> Result<[f32; 4]> {
        if let Some(view) = view {
            return Ok(view.map(|v| v as f32));
        }
        let Background::Image { file, .. } = background else {
            return Ok([0.0, 0.0, WIDTH, HEIGHT]);
        };
        let image = self.fetch(&Asset::Background(file.clone()))?;
        Ok([0.0, 0.0, image.width as f32, image.height as f32])
    }

    fn fetch(&mut self, asset: &Asset) -> Result<Arc<Image>> {
        if let Some(image) = self.images.get(asset) {
            return Ok(image.clone());
        }
        let image = Arc::new(self.library.image(asset)?);
        self.images.insert(asset.clone(), image.clone());
        Ok(image)
    }

    /// Loads what the layers need and drops the rest.
    fn load_images(&mut self) -> Result<()> {
        let mut wanted = Vec::new();
        if self.machine.credits_loaded() {
            wanted.push(Asset::System("roll"));
        }
        if self.score.is_some() {
            wanted.push(Asset::System("score"));
        }
        let scene = self.machine.scene();
        if let Background::Image { file, .. } = &scene.background {
            wanted.push(Asset::Background(file.clone()));
        }
        wanted.extend(
            scene
                .characters
                .values()
                .map(|c| Asset::Character(c.file.clone())),
        );
        let faded = self.fade.iter().flat_map(|fade| &fade.old);
        wanted.extend(faded.filter_map(|draw| match draw {
            Draw::Image { asset, .. } => Some(asset.clone()),
            _ => None,
        }));
        for running in &self.running {
            match running.effect {
                Effect::Map => {
                    wanted.extend([Asset::System("map_coment"), Asset::System("map_cur")]);
                    for (row, index) in crate::map::rows(self.machine.memory()) {
                        if row != 0 || index != 19 {
                            wanted.push(Asset::MapLeader(row, index));
                        }
                    }
                }
                Effect::MapRoute => wanted.push(Asset::System("map_root")),
                _ => {}
            }
        }
        let effects = self.running.iter().map(|running| running.effect);
        wanted.extend(
            effects
                .filter(|effect| effect.has_texture())
                .map(Asset::Effect),
        );
        let seen = |index: usize| {
            self.machine
                .progress
                .images
                .iter()
                .nth(index)
                .cloned()
                .map(Asset::Background)
        };
        match self.screen {
            Screen::Gallery(page) => wanted.extend((page * 9..page * 9 + 9).filter_map(seen)),
            Screen::Picture(index) => wanted.extend(seen(index)),
            _ => {}
        }
        self.images.retain(|asset, _| wanted.contains(asset));
        wanted
            .iter()
            .try_for_each(|asset| self.fetch(asset).map(drop))
    }

    fn scene_draws(&self, scene: &Scene) -> Vec<Draw> {
        let full = [0.0, 0.0, WIDTH, HEIGHT];
        let mut out = Vec::new();
        match &scene.background {
            Background::Fill(color) => {
                let [r, g, b] = find(self.machine.profile.colors, *color).unwrap_or_default();
                let color = [r, g, b, 255];
                out.push(Draw::Fill { rect: full, color });
            }
            Background::Image { file, view } => {
                let asset = Asset::Background(file.clone());
                if let Some(image) = self.images.get(&asset) {
                    let whole = [0.0, 0.0, image.width as f32, image.height as f32];
                    let mut source = view.map_or(whole, |view| view.map(|v| v as f32));
                    if let Some(pan) = &self.pan {
                        let part = (self.now - pan.start) as f32 / (pan.end - pan.start) as f32;
                        for (to, from) in source.iter_mut().zip(pan.from) {
                            *to = from + (*to - from) * part.min(1.0);
                        }
                    }
                    out.push(Draw::Image {
                        asset,
                        source,
                        target: full,
                    });
                }
            }
        }
        // Back to front: slots without a place in the order come first.
        let place = |slot: i32| {
            let front = scene.order.iter().position(|other| *other == slot);
            (front.map_or(0, |at| scene.order.len() - at), slot)
        };
        let mut characters: Vec<_> = scene.characters.iter().collect();
        characters.sort_by_key(|(slot, _)| place(**slot));
        for (_, character) in characters {
            let asset = Asset::Character(character.file.clone());
            let Some(image) = self.images.get(&asset) else {
                continue;
            };
            let (width, height) = (image.width as f32, image.height as f32);
            let position = character.position as f32;
            let x = match self.machine.profile.placement {
                Placement::Stored { origin, scale } => {
                    let base = image.base_width.max(1) as f32;
                    WIDTH * image.offset[0] as f32 / base + (position - origin) * scale
                }
                Placement::Centre { first, step } => first + step * position - width / 2.0,
            };
            let target = [x, HEIGHT - height, width, height];
            out.push(Draw::Image {
                asset,
                source: [0.0, 0.0, width, height],
                target,
            });
        }
        out
    }

    fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut list = |x: f32, y: f32, width: f32, items: Vec<(String, Action)>| {
            for (i, (text, action)) in items.into_iter().enumerate() {
                out.push(Entry {
                    rect: [x, y + i as f32 * 36.0, width, 34.0],
                    text,
                    action,
                });
            }
        };
        let back = ("戻る".to_owned(), Action::Back);
        match self.screen {
            Screen::Title => {
                let mut choices = vec![
                    ("はじめから".into(), Action::New),
                    ("つづきから".into(), Action::Open(Screen::Load)),
                    ("アルバム".into(), Action::Open(Screen::Gallery(0))),
                    ("設定".into(), Action::Open(Screen::Config)),
                ];
                for (index, entry) in self.library.append_entries().iter().enumerate() {
                    let name = entry
                        .rsplit('/')
                        .next()
                        .unwrap_or(entry)
                        .trim_end_matches(".snr");
                    choices.push((name.to_owned(), Action::Append(index)));
                }
                choices.push(("終了".into(), Action::Quit));
                list(300., 330., 200., choices);
            }
            Screen::Menu => {
                let mut items = vec![back];
                if self.can_save() {
                    items.push(("セーブ".into(), Action::Open(Screen::Save)));
                }
                items.extend([
                    ("ロード".into(), Action::Open(Screen::Load)),
                    ("履歴".into(), Action::Open(Screen::Log(0))),
                    ("設定".into(), Action::Open(Screen::Config)),
                    ("タイトルへ".into(), Action::Title),
                ]);
                list(300.0, 180.0, 200.0, items);
            }
            Screen::Save | Screen::Load => {
                for (i, slot) in self.slots.iter().enumerate() {
                    let rect = [
                        40.0 + (i / 10) as f32 * 365.0,
                        100.0 + (i % 10) as f32 * 42.0,
                        355.0,
                        38.0,
                    ];
                    // Longer labels would run into the next column.
                    let label = wrap(slot.as_deref().unwrap_or("----"), 25).swap_remove(0);
                    out.push(Entry {
                        rect,
                        text: format!("{:02} {label}", i + 1),
                        action: Action::Slot(i),
                    });
                }
                out.push(Entry {
                    rect: [340.0, 540.0, 120.0, 34.0],
                    text: back.0,
                    action: back.1,
                });
            }
            Screen::Config => {
                let c = &self.config;
                let speed = if c.text_speed == 0 {
                    "瞬間".into()
                } else {
                    c.text_speed.to_string()
                };
                let unread = if c.skip_unread {
                    "すべて"
                } else {
                    "既読のみ"
                };
                let rows = [
                    format!("文字速度  {speed}"),
                    format!("オート待ち  {:.1}秒", f32::from(c.auto_delay) / 10.0),
                    format!("スキップ  {unread}"),
                    format!("BGM音量  {}", c.volume[0]),
                    format!("効果音量  {}", c.volume[1]),
                    format!("音声音量  {}", c.volume[2]),
                ];
                let rows = rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, text)| (text, Action::Setting(i)));
                list(240.0, 150.0, 320.0, rows.chain([back]).collect());
            }
            Screen::Gallery(page) => {
                let count = self.machine.progress.images.len();
                for (i, index) in (page * 9..count.min(page * 9 + 9)).enumerate() {
                    let rect = [
                        100.0 + (i % 3) as f32 * 205.0,
                        80.0 + (i / 3) as f32 * 150.0,
                        190.0,
                        142.0,
                    ];
                    out.push(Entry {
                        rect,
                        text: String::new(),
                        action: Action::Picture(index),
                    });
                }
                if count > 0 {
                    let last = (count - 1) / 9;
                    let next = Screen::Gallery(if page >= last { 0 } else { page + 1 });
                    let text = format!("{}/{}", page + 1, last + 1);
                    out.push(Entry {
                        rect: [240.0, 540.0, 120.0, 34.0],
                        text,
                        action: Action::Open(next),
                    });
                }
                out.push(Entry {
                    rect: [440.0, 540.0, 120.0, 34.0],
                    text: back.0,
                    action: back.1,
                });
            }
            Screen::Game if matches!(self.wait, Wait::Choice) => {
                let options = self
                    .machine
                    .choice()
                    .into_iter()
                    .flat_map(|choice| &choice.options);
                let shown = options.enumerate().filter(|(_, option)| option.1);
                let items = shown
                    .map(|(i, (text, _))| (text.clone(), Action::Option(i)))
                    .collect();
                list(100.0, 150.0, 600.0, items);
            }
            Screen::Game | Screen::Log(_) | Screen::Picture(_) => {}
        }
        out
    }

    fn text_box(&self) -> Vec<Draw> {
        let scene = self.machine.scene();
        let mut out = Vec::new();
        if let Some([hour, minute]) = scene.clock {
            out.push(text([700.0, 16.0], WHITE, format!("{hour:02}:{minute:02}")));
        }
        if scene.box_hidden || self.box_off || scene.page.text.is_empty() {
            return out;
        }
        let tints = self.machine.profile.tints;
        let [r, g, b] = find(tints, scene.perspective)
            .or(tints.first().map(|tint| tint.1))
            .unwrap_or_default();
        let color = [r, g, b, 190];
        let rect = if self.machine.profile == &crate::profile::NEVER7 && scene.perspective != 0 {
            [40., 40., 720., 520.]
        } else {
            BOX
        };
        out.push(Draw::Fill { rect, color });
        let mut left = self.shown();
        let mut lines = Vec::new();
        let scale = if scene.page.large { LARGE } else { 1 };
        for line in wrap(&scene.page.text, COLUMNS / scale) {
            lines.push(line.chars().take(left).collect::<String>());
            // The line break counts too.
            left = left.saturating_sub(line.chars().count() + 1);
        }
        let begun = lines.iter().rposition(|line| !line.is_empty());
        let first = begun.map_or(0, |last| (last + 1).saturating_sub(LINES / scale));
        let (size, line) = (FONT * scale as f32, LINE * scale as f32);
        for (i, text) in lines
            .into_iter()
            .skip(first)
            .take(LINES / scale)
            .enumerate()
        {
            out.push(Draw::Text {
                at: [rect[0] + 24.0, rect[1] + 10.0 + i as f32 * line],
                size,
                color: self.machine.dialogue_color(),
                text,
            });
        }
        if self.auto || self.skip {
            let label = if self.skip { "SKIP" } else { "AUTO" };
            out.push(text([BOX[0], BOX[1] - 30.0], ACTIVE, label));
        }
        out
    }

    fn map_layers(&self, scene: &mut Vec<Layer>, route: bool, time: u64) {
        let ticks = time.saturating_mul(60) / 1000;
        let phase = (ticks / if route { 2 } else { 1 } + 5) % 52;
        let alpha = ((phase.min(52 - phase) * 10) as f32 / 255.).min(1.);
        let mut put = |asset: Asset, x: f32, y: f32, cell: Option<u8>, opacity: f32| {
            let Some(image) = self.image(&asset) else {
                return;
            };
            let source = if let Some(id) = cell {
                [0., 25. * f32::from(id), 320., 25.]
            } else {
                [0., 0., image.width as f32, image.height as f32]
            };
            scene.push(Layer {
                opacity,
                draws: vec![Draw::Image {
                    asset,
                    source,
                    target: [x, y, source[2], source[3]],
                }],
            });
        };
        if route {
            put(Asset::System("map_root"), 441., 261., None, alpha);
        } else {
            for (row, index) in crate::map::rows(self.machine.memory()) {
                if row != 0 || index != 19 {
                    put(Asset::MapLeader(row, index), 0., 0., None, 1.);
                }
                put(
                    Asset::System("map_coment"),
                    64.,
                    144. + 56. * f32::from(row),
                    Some(index),
                    ((55. + 20. * ticks as f32) / 255.).min(1.),
                );
                let at = 584 + usize::from(row) * 4;
                let vars = self.machine.memory();
                put(
                    Asset::System("map_cur"),
                    vars[at] as f32,
                    vars[at + 1] as f32,
                    None,
                    alpha,
                );
            }
        }
    }

    /// What to show now, back to front.
    pub fn layers(&self) -> Vec<Layer> {
        let mut layers = Vec::new();
        let mut push = |opacity: f32, draws: Vec<Draw>| {
            if !draws.is_empty() {
                layers.push(Layer { opacity, draws });
            }
        };
        let full = [0.0, 0.0, WIDTH, HEIGHT];
        let playing = matches!(self.screen, Screen::Game)
            || !self.back.is_empty() && self.back[0] == Screen::Game;
        if playing {
            let picture = self.scene_draws(self.machine.scene());
            let mut scene = match &self.fade {
                Some(fade) => {
                    let part = (self.now - fade.start) as f32 / fade.length as f32;
                    effects::blend(fade.transition, &fade.old, picture, part.min(1.0))
                }
                None => vec![Layer {
                    opacity: 1.0,
                    draws: picture,
                }],
            };
            for running in &self.running {
                let offset = effects::shake(running.effect, self.now - running.start);
                scene
                    .iter_mut()
                    .for_each(|layer| effects::shift(&mut layer.draws, offset));
            }
            for running in &self.running {
                let direction = match running.effect {
                    Effect::PinkBars { direction } => {
                        let value = self.machine.memory().get(direction as usize);
                        value.copied().unwrap_or(0)
                    }
                    _ => 0,
                };
                let time = self.now - running.start;
                match running.effect {
                    Effect::Map | Effect::MapRoute => {
                        self.map_layers(&mut scene, running.effect == Effect::MapRoute, time)
                    }
                    _ => scene.extend(effects::overlay(running.effect, time, direction)),
                }
            }
            scene
                .into_iter()
                .for_each(|layer| push(layer.opacity, layer.draws));
            if self.machine.credits_loaded() {
                for sprite in self
                    .machine
                    .sprites(false)
                    .into_iter()
                    .filter(|sprite| sprite.surface == 24)
                {
                    let opacity = if sprite.flags & crate::surface::flag::BLEND != 0 {
                        sprite.parameter.clamp(0, 256) as f32 / 256.
                    } else {
                        1.
                    };
                    let source = sprite.source.map(|n| n as f32);
                    if source[2] > 0. && source[3] > 0. {
                        push(
                            opacity,
                            vec![Draw::Image {
                                asset: Asset::System("roll"),
                                source,
                                target: [
                                    sprite.at[0] as f32,
                                    sprite.at[1] as f32,
                                    source[2],
                                    source[3],
                                ],
                            }],
                        );
                    }
                }
            }
            if let Some([a, b]) = self.score {
                let cell = |value| match value {
                    15 => 0.,
                    30 => 150.,
                    _ => 300.,
                };
                let mut draws = Vec::new();
                for (src, x, w) in [
                    (cell(a), 210., 150.),
                    (450., 370., 60.),
                    (cell(b), 440., 150.),
                ] {
                    draws.push(Draw::Image {
                        asset: Asset::System("score"),
                        source: [src, 0., w, 100.],
                        target: [x, 250., w, 100.],
                    });
                }
                push(1., draws);
            }
            push(1.0, self.text_box());
        } else {
            push(
                1.0,
                vec![Draw::Fill {
                    rect: full,
                    color: [16, 24, 40, 255],
                }],
            );
        }
        let mut draws = Vec::new();
        if playing && self.screen != Screen::Game {
            draws.push(Draw::Fill {
                rect: full,
                color: [0, 0, 0, 170],
            });
        }
        if let Screen::Log(skip) = self.screen {
            let mut y = HEIGHT - 60.0;
            for page in self.machine.log.iter().rev().skip(skip) {
                let lines = wrap(&page.text, COLUMNS);
                y -= lines.len() as f32 * LINE;
                if y < 20.0 {
                    break;
                }
                for (i, line) in lines.into_iter().enumerate() {
                    draws.push(text([64.0, y + i as f32 * LINE], WHITE, line));
                }
                y -= 14.0;
            }
        }
        let picture = |asset: &Asset, target: [f32; 4]| {
            let image = self.images.get(asset)?;
            // Tall images show their top.
            let (width, height) = (image.width as f32, image.height as f32);
            let source = [0.0, 0.0, width, height.min(width * HEIGHT / WIDTH)];
            Some(Draw::Image {
                asset: asset.clone(),
                source,
                target,
            })
        };
        let seen = |index: usize| {
            self.machine
                .progress
                .images
                .iter()
                .nth(index)
                .cloned()
                .map(Asset::Background)
        };
        if let Screen::Picture(index) = self.screen {
            draws.extend(seen(index).and_then(|asset| picture(&asset, full)));
        }
        for (i, entry) in self.entries().into_iter().enumerate() {
            let [x, y, width, height] = entry.rect;
            let active = i == self.selected;
            let color = if active {
                [80, 96, 128, 220]
            } else {
                [0, 0, 0, 150]
            };
            draws.push(Draw::Fill {
                rect: entry.rect,
                color,
            });
            if let Action::Picture(index) = entry.action {
                let inner = [x + 3.0, y + 3.0, width - 6.0, height - 6.0];
                draws.extend(seen(index).and_then(|asset| picture(&asset, inner)));
            } else {
                draws.push(text(
                    [x + 8.0, y + 4.0],
                    if active { ACTIVE } else { WHITE },
                    entry.text,
                ));
            }
        }
        push(1.0, draws);
        layers
    }
}
