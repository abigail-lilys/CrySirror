// SPDX-License-Identifier: MPL-2.0
//! The game as the reader uses it: title, text, choices, saving, settings and the
//! collections. The screens are this crate's own; the original ones are drawn by the
//! game's program.

use crate::{
    engine::{Engine, Line, Progress, Request, Skip, Speech, Voice, Wait},
    font,
    host::{Found, Kind, Sounding, Story},
    image::Image,
    layout::{self, Block, PITCH},
    resources::Game,
    scene::{self, Asset, Glyph, Layer, Letter, Paint, Sizes},
    stage::{HEIGHT, WHOLE, WIDTH, progress},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const SLOTS: usize = 24;
/// The slot for saving with one key.
const QUICK: usize = 0;
/// Lets a save slot tell its format, which changes with what a running story holds.
const SLOT_FORMAT: &str = "crysirror-leaf-2";
/// The same for settings and progress.
const FORMAT: &str = "crysirror-leaf-1";
const SYSTEM_FILE: &str = "system.json";

/// Text in the window, over the whole screen, and elsewhere.
const TEXT: f32 = 30.0;
const NAME: f32 = 25.0;
const SMALL: f32 = 22.0;
/// The message window: left, top and width; it grows upwards from its lower edge.
const WINDOW: [f32; 3] = [64.0, 515.0, 1152.0];
const WINDOW_END: f32 = 702.0;
const PAD: f32 = 22.0;
/// Lines of the window before it grows, and at most.
const WINDOW_LINES: [usize; 2] = [3, 6];
/// The page of text over the whole screen.
const PAGE: [f32; 4] = [102.0, 24.0, 1076.0, 672.0];
/// Size of the menus' text.
const MENU: f32 = 24.0;

const WHITE: [u8; 4] = [255; 4];
const DIM: [u8; 4] = [170, 178, 190, 255];
const ACTIVE: [u8; 4] = [255, 222, 140, 255];
const NIGHT: [u8; 3] = [16, 22, 34];
/// Milliseconds before a page inside a line goes on by itself.
const SHORT: u64 = 500;
/// Pictures on a page of the album.
const GRID: usize = 9;

/// Keeps files between sessions.
pub trait Store {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>>;
    fn write(&self, name: &str, data: &[u8]) -> Result<()>;
}

/// What the host should do.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    Play(Request),
    /// Silence, before another scene or the title.
    Silence,
    /// The reader changed the volumes.
    Volumes,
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
    Auto,
    HideText,
    /// Starts or ends skipping.
    Skip(bool),
    QuickSave,
    QuickLoad,
    /// A character of a text, while the story asks for one.
    Type(char),
    /// Takes the last one back.
    Erase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Characters per second; 0 shows lines at once.
    pub text_speed: u32,
    /// Tenths of a second after a complete line in automatic mode.
    pub auto_delay: u32,
    pub skip_unread: bool,
    /// Music, sound and voice, each 0 to 10.
    pub volume: [u32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text_speed: 40,
            auto_delay: 15,
            skip_unread: false,
            volume: [10; 3],
        }
    }
}

#[derive(Serialize, Deserialize)]
struct System {
    format: String,
    settings: Settings,
    progress: Progress,
}

/// A save slot. The story in it is JSON of its own.
#[derive(Serialize, Deserialize)]
struct Slot {
    format: String,
    line: Option<Line>,
    story: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Title,
    Game,
    Menu,
    /// Lines back from the last one.
    Log(usize),
    Save,
    Load,
    Settings,
    /// Page of the album.
    Album(usize),
    /// Card and version.
    Picture(usize, usize),
    Music,
    Replays,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Start(&'static str),
    Open(Screen),
    /// Another page of the same screen.
    Turn(Screen),
    Back,
    Title,
    Quit,
    Slot(usize),
    Choice(usize),
    Setting(usize),
    Music(i32),
    Replay(usize),
    Nothing,
}

/// Something to point at. The text is the host's font, or a line of the game.
struct Entry {
    rect: [f32; 4],
    label: Label,
    action: Action,
}

enum Label {
    Text(String),
    /// What is in front of a line of the game, and the line.
    Line(String, String, u32),
    None,
}

/// How much of a line is on the screen.
#[derive(Clone, Copy, Debug, Default)]
struct Typing {
    since: u64,
    /// Characters that were there before.
    from: usize,
    /// Pages inside the line that the reader has gone past.
    page: usize,
    whole: bool,
}

pub struct Player {
    pub game: Arc<Game>,
    pub settings: Settings,
    pub engine: Option<Engine>,
    /// While no engine has it.
    progress: Progress,
    store: Box<dyn Store + Send + Sync>,
    screen: Screen,
    back: Vec<Screen>,
    selected: usize,
    pub auto: bool,
    text_off: bool,
    now: u64,
    typing: Typing,
    /// The line that is being typed, by [`Engine::messages`].
    message: u64,
    slots: Vec<Option<Option<Line>>>,
    orders: Vec<Order>,
    seed: u64,
    lenient: bool,
    /// The piece that the music screen plays.
    listening: Option<i32>,
    /// Something to tell for a moment, and until when.
    notice: Option<(String, u64)>,
}

fn inside(rect: [f32; 4], [x, y]: [f32; 2]) -> bool {
    x >= rect[0] && y >= rect[1] && x < rect[0] + rect[2] && y < rect[1] + rect[3]
}

fn slot_name(slot: usize) -> String {
    format!("save{slot:02}.json")
}

/// Text in the host's font.
fn write(text: &str, [mut x, y]: [f32; 2], size: f32, color: [u8; 4], out: &mut Vec<Glyph>) {
    for character in text.chars() {
        let half = character.is_ascii() || matches!(character, '\u{ff61}'..='\u{ff9f}');
        let width = if half { size / 2.0 } else { size };
        out.push(Glyph {
            character,
            at: [x, y],
            size,
            width,
            color,
        });
        x += width;
    }
}

fn text_width(text: &str, size: f32) -> f32 {
    let mut glyphs = Vec::new();
    write(text, [0.0; 2], size, WHITE, &mut glyphs);
    glyphs.iter().map(|glyph| glyph.width).sum()
}

/// Collects text, so that all of it is one layer or two.
#[derive(Default)]
struct Writing {
    letters: Vec<Letter>,
    glyphs: Vec<Glyph>,
}

impl Writing {
    fn into_layers(self, out: &mut Vec<Layer>) {
        if !self.letters.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Letters(self.letters)));
        }
        if !self.glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(self.glyphs)));
        }
    }
}

impl Player {
    pub fn new(
        game: Arc<Game>,
        store: Box<dyn Store + Send + Sync>,
        seed: u64,
        lenient: bool,
    ) -> Result<Self> {
        let mut player = Self {
            game,
            settings: Settings::default(),
            engine: None,
            progress: Progress::default(),
            store,
            screen: Screen::Title,
            back: Vec::new(),
            selected: 0,
            auto: false,
            text_off: false,
            now: 0,
            typing: Typing::default(),
            message: 0,
            slots: Vec::new(),
            orders: Vec::new(),
            seed,
            lenient,
            listening: None,
            notice: None,
        };
        if let Some(data) = player.store.read(SYSTEM_FILE)? {
            let system: System = serde_json::from_slice(&data).context("damaged settings")?;
            ensure!(system.format == FORMAT, "settings of another version");
            (player.settings, player.progress) = (system.settings, system.progress);
            player.progress.flags.resize(crate::engine::FLAGS, 0);
            player.settings.volume = player.settings.volume.map(|volume| volume.min(10));
        }
        for slot in 0..SLOTS {
            let data = player.store.read(&slot_name(slot))?;
            // A damaged slot must not hide the others.
            let read = |data: Vec<u8>| {
                let slot = serde_json::from_slice::<Slot>(&data);
                slot.ok().and_then(|slot| slot.line)
            };
            player.slots.push(data.map(read));
        }
        Ok(player)
    }

    fn say(&self, japanese: &str, chinese: &str) -> String {
        if self.game.chinese { chinese } else { japanese }.to_owned()
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn progress(&self) -> &Progress {
        self.engine
            .as_ref()
            .map_or(&self.progress, |engine| &engine.progress)
    }

    fn take_progress(&mut self) -> Progress {
        match &mut self.engine {
            Some(engine) => std::mem::take(&mut engine.progress),
            None => std::mem::take(&mut self.progress),
        }
    }

    /// Writes settings and what was read and seen.
    pub fn save_system(&self) -> Result<()> {
        let system = System {
            format: FORMAT.to_owned(),
            settings: self.settings,
            progress: self.progress().clone(),
        };
        self.store.write(SYSTEM_FILE, &serde_json::to_vec(&system)?)
    }

    pub fn can_save(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::can_save)
    }

    pub fn save(&mut self, slot: usize) -> Result<()> {
        ensure!(slot < SLOTS, "there is no slot {slot}");
        let engine = self.engine.as_ref().context("nothing to save")?;
        let data = Slot {
            format: SLOT_FORMAT.to_owned(),
            line: engine.line().cloned(),
            story: String::from_utf8(engine.save()?)?,
        };
        self.store
            .write(&slot_name(slot), &serde_json::to_vec(&data)?)?;
        self.slots[slot] = Some(data.line);
        self.save_system()
    }

    pub fn load(&mut self, slot: usize) -> Result<()> {
        ensure!(slot < SLOTS, "there is no slot {slot}");
        let data = self.store.read(&slot_name(slot))?;
        let data = data.context("the save slot is empty")?;
        let slot: Slot = serde_json::from_slice(&data).context("a damaged save slot")?;
        ensure!(slot.format == SLOT_FORMAT, "a save slot of another version");
        // The progress goes along only if the slot is sound.
        let story = slot.story.as_bytes();
        let mut engine = Engine::load(story, &*self.game, Progress::default())?;
        engine.progress = self.take_progress();
        self.enter(engine);
        self.typing.whole = true;
        self.message = self.engine.as_ref().map_or(0, |engine| engine.messages);
        Ok(())
    }

    /// Starts a scenario, or a scene of the replays by its number.
    pub fn start(&mut self, script: &str, replay: i32) -> Result<()> {
        // Other random numbers for every game of a session.
        self.seed = self
            .seed
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(self.now | 1);
        let empty = Progress::default();
        let mut engine = Engine::new(&*self.game, script, replay, empty, self.seed)?;
        engine.progress = self.take_progress();
        self.enter(engine);
        Ok(())
    }

    fn enter(&mut self, mut engine: Engine) {
        engine.lenient = self.lenient;
        self.engine = Some(engine);
        self.orders.push(Order::Silence);
        self.back.clear();
        self.go(Screen::Game);
        (self.auto, self.text_off, self.listening) = (false, false, None);
        (self.typing, self.message) = (Typing::default(), 0);
    }

    /// Back to the title, or to the replays if one was running.
    fn leave(&mut self) -> Result<()> {
        let replay = self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.replay() != 0);
        self.progress = self.take_progress();
        self.engine = None;
        self.orders.push(Order::Silence);
        self.back.clear();
        self.go(Screen::Title);
        if replay {
            self.open(Screen::Replays);
        }
        self.save_system()
    }

    fn go(&mut self, screen: Screen) {
        (self.screen, self.selected) = (screen, 0);
    }

    fn open(&mut self, screen: Screen) {
        self.back.push(self.screen);
        self.go(screen);
    }

    fn close(&mut self) -> Result<()> {
        if self.screen == Screen::Settings {
            self.save_system()?;
        }
        if self.screen == Screen::Music && self.listening.take().is_some() {
            self.orders.push(Order::Silence);
        }
        let screen = self.back.pop().unwrap_or(Screen::Title);
        self.go(screen);
        Ok(())
    }

    fn advance_to(&mut self, now: u64, inputs: &[Input]) -> Result<()> {
        let passed = now.saturating_sub(self.now);
        self.now = self.now.max(now);
        self.notice.take_if(|(_, end)| *end <= now);
        for input in inputs {
            self.input(*input)?;
        }
        if self.screen != Screen::Game {
            return Ok(());
        }
        let Some(engine) = &mut self.engine else {
            return Ok(());
        };
        engine.update(&*self.game, passed)?;
        self.orders
            .extend(engine.take_requests().into_iter().map(Order::Play));
        if engine.ended() {
            return self.leave();
        }
        if engine.messages != self.message {
            self.message = engine.messages;
            self.typing = Typing {
                since: self.now,
                ..Typing::default()
            };
        }
        self.advance()
    }

    /// Goes on by itself in automatic mode, or where a script wants that.
    fn advance(&mut self) -> Result<()> {
        let Some(engine) = &self.engine else {
            return Ok(());
        };
        let demo = engine.demo();
        if engine.wait() != Some(&Wait::Reader)
            || engine.skipping()
            || !(self.auto || demo.is_some())
        {
            return Ok(());
        }
        let Some((block, end)) = self.typed()? else {
            self.next()?;
            return Ok(());
        };
        let delay = match demo {
            _ if self.typing.page < block.stops.len() => SHORT,
            Some(ticks) => ticks * 1000 / crate::stage::TICKS_PER_SECOND,
            None if !engine.voices.is_empty() => return Ok(()),
            None => u64::from(self.settings.auto_delay) * 100,
        };
        if self.now >= end + delay {
            self.next()?;
        }
        Ok(())
    }

    /// The current line, and when all of its page is there.
    fn typed(&self) -> Result<Option<(Block, u64)>> {
        let Some(line) = self.engine.as_ref().and_then(Engine::line) else {
            return Ok(None);
        };
        let width = if self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.page().is_some())
        {
            PAGE[2]
        } else {
            WINDOW[2] - 2.0 * PAD
        };
        let block = layout::block(&self.game.text(&line.script, line.text)?, TEXT, width);
        let new = self.page_end(&block).saturating_sub(self.typing.from) as u64;
        let time = (new * 1000)
            .checked_div(self.settings.text_speed.into())
            .unwrap_or(0);
        let time = if self.typing.whole { 0 } else { time };
        Ok(Some((block, self.typing.since + time)))
    }

    /// Characters up to the end of the page inside the line.
    fn page_end(&self, block: &Block) -> usize {
        block
            .stops
            .get(self.typing.page)
            .copied()
            .unwrap_or(block.count)
    }

    /// Characters of the current line that are visible.
    fn shown(&self, block: &Block) -> usize {
        let end = self.page_end(block);
        let skipping = self.engine.as_ref().is_some_and(Engine::skipping);
        if self.typing.whole || skipping || self.settings.text_speed == 0 {
            return end;
        }
        let time = self.now.saturating_sub(self.typing.since);
        let new = time * u64::from(self.settings.text_speed) / 1000;
        end.min(self.typing.from + new as usize)
    }

    /// The reader goes on: to the rest of the line, or past it.
    fn next(&mut self) -> Result<()> {
        let typed = self.typed()?;
        let Some(engine) = &mut self.engine else {
            return Ok(());
        };
        if let (Some(Wait::Reader), Some((block, end))) = (engine.wait(), typed) {
            if self.now < end {
                self.typing.whole = true;
                return Ok(());
            }
            let there = self.page_end(&block);
            if there < block.count {
                self.typing = Typing {
                    since: self.now,
                    from: there,
                    page: self.typing.page + 1,
                    whole: false,
                };
                return Ok(());
            }
        }
        if let Some(engine) = &mut self.engine {
            engine.go_on();
        }
        Ok(())
    }

    fn set_skip(&mut self, on: bool) {
        let all = self.settings.skip_unread;
        if let Some(engine) = &mut self.engine {
            engine.skip = match on {
                false => Skip::Off,
                true if all => Skip::All,
                true => Skip::Read,
            };
        }
    }

    fn skips(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::skipping)
    }

    fn input(&mut self, input: Input) -> Result<()> {
        let entries = self.entries();
        let live = |entry: &&Entry| entry.action != Action::Nothing;
        let hit = |point| {
            let found = entries.iter().position(|entry| inside(entry.rect, point));
            found.filter(|index| live(&&entries[*index]))
        };
        let step = |from: usize, by: usize| {
            let count = entries.len();
            let ring = (1..=count).map(|i| (from + i * by) % count);
            { ring }
                .find(|index| live(&&entries[*index]))
                .unwrap_or(from)
        };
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
                chosen = Some(self.selected.min(entries.len() - 1));
            }
            Input::Up | Input::Left if !entries.is_empty() => {
                self.selected = step(self.selected, entries.len() - 1);
                return Ok(());
            }
            Input::Down | Input::Right if !entries.is_empty() => {
                self.selected = step(self.selected, 1);
                return Ok(());
            }
            _ => {}
        }
        if let Some(index) = chosen {
            self.selected = index;
            return self.act(entries[index].action);
        }
        match (self.screen, input) {
            (_, Input::Skip(on)) => self.set_skip(on),
            (Screen::Title, _) => {}
            (Screen::Game, Input::Cancel) => {
                self.set_skip(false);
                self.open(Screen::Menu);
            }
            (Screen::Game, Input::Up) => self.open(Screen::Log(0)),
            (Screen::Game, Input::Auto) => self.auto = !self.auto,
            (Screen::Game, Input::HideText) => self.text_off = !self.text_off,
            (Screen::Game, Input::QuickSave) => {
                if self.can_save() {
                    self.save(QUICK)?;
                    self.tell("セーブしました", "已保存");
                }
            }
            (Screen::Game, Input::QuickLoad) => {
                if self.slots[QUICK].is_some() {
                    self.try_load(QUICK);
                }
            }
            (Screen::Game, Input::Confirm | Input::Click(_) | Input::Down) => {
                if self.skips() {
                    self.set_skip(false);
                } else if !std::mem::take(&mut self.text_off) {
                    self.next()?;
                }
            }
            (Screen::Log(at), Input::Up) => {
                let count = self.engine.as_ref().map_or(0, |engine| engine.log.len());
                self.screen = Screen::Log((at + 1).min(count.saturating_sub(1)));
            }
            // The voice of the last line that shows.
            (Screen::Log(at), Input::Confirm | Input::Click(_)) => {
                let mut log = self
                    .engine
                    .iter()
                    .flat_map(|engine| engine.log.iter().rev());
                if let Some(voice) = log.nth(at).and_then(|line| line.voice) {
                    self.orders.push(Order::Play(Request::Voice(Speech {
                        voice,
                        channel: 0,
                        volume: 255,
                        looping: false,
                    })));
                }
            }
            (Screen::Log(0), Input::Down) => self.close()?,
            (Screen::Log(at), Input::Down) => self.screen = Screen::Log(at - 1),
            (Screen::Picture(card, version), Input::Confirm | Input::Click(_)) => {
                match self.versions(card).get(version + 1) {
                    Some(_) => self.screen = Screen::Picture(card, version + 1),
                    None => self.close()?,
                }
            }
            (_, Input::Cancel) => self.close()?,
            _ => {}
        }
        Ok(())
    }

    fn tell(&mut self, japanese: &str, chinese: &str) {
        self.notice = Some((self.say(japanese, chinese), self.now + 1500));
    }

    /// Loads a slot. A slot that cannot be used changes nothing.
    fn try_load(&mut self, slot: usize) {
        if let Err(error) = self.load(slot) {
            log::warn!("Leaf save slot {slot}: {error:#}");
            self.tell("読み込めません", "无法读取这个存档");
        }
    }

    fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Start(script) => self.start(script, 0)?,
            Action::Open(screen) => self.open(screen),
            Action::Turn(screen) => self.screen = screen,
            Action::Back => self.close()?,
            Action::Title => self.leave()?,
            Action::Quit => {
                self.save_system()?;
                self.orders.push(Order::Quit);
            }
            Action::Slot(slot) if self.screen == Screen::Save => {
                if self.can_save() {
                    self.save(slot)?;
                    self.tell("セーブしました", "已保存");
                }
            }
            Action::Slot(slot) => {
                if self.slots[slot].is_some() {
                    self.try_load(slot);
                }
            }
            Action::Choice(index) => {
                if let Some(engine) = &mut self.engine {
                    engine.choose(index);
                }
                self.selected = 0;
            }
            Action::Setting(index) => self.set(index),
            Action::Music(piece) => {
                self.listening = Some(piece);
                self.orders.push(Order::Play(Request::Music {
                    piece: self.recording(piece),
                    volume: 255,
                    fade: 0,
                    looping: true,
                }));
            }
            Action::Replay(index) => {
                let script = self.game.profile().replay_script;
                self.start(script, index as i32 + 1)?;
            }
            Action::Nothing => {}
        }
        Ok(())
    }

    fn set(&mut self, index: usize) {
        let step = |value: u32, choices: &[u32]| {
            let at = choices.iter().position(|choice| *choice == value);
            choices[at.map_or(0, |at| (at + 1) % choices.len())]
        };
        let settings = &mut self.settings;
        match index {
            0 => settings.text_speed = step(settings.text_speed, &[10, 20, 40, 80, 0]),
            1 => settings.auto_delay = step(settings.auto_delay, &[5, 10, 15, 20, 30]),
            2 => settings.skip_unread = !settings.skip_unread,
            _ => {
                let volume = &mut settings.volume[(index - 3).min(2)];
                *volume = volume.checked_sub(1).unwrap_or(10);
                self.orders.push(Order::Volumes);
            }
        }
    }

    fn heard(&self, piece: i32) -> bool {
        let flag = |piece: i32| {
            let index = usize::try_from(piece).unwrap_or(usize::MAX - 200);
            self.progress().flag(crate::engine::MUSIC_FLAGS + index)
        };
        let profile = self.game.profile();
        let other = profile
            .recordings
            .iter()
            .any(|(p, other)| *p == piece && flag(*other));
        let bonus = |(p, all): &(i32, &[i32])| *p == piece && all.iter().all(|one| flag(*one));
        flag(piece) || other || profile.bonus.iter().any(bonus)
    }

    /// The recording of a piece to play.
    fn recording(&self, piece: i32) -> i32 {
        let recordings = self.game.profile().recordings.iter();
        let flag = |other: i32| {
            self.progress()
                .flag(crate::engine::MUSIC_FLAGS + other as usize)
        };
        let mut newer = recordings.filter(|(p, other)| *p == piece && flag(*other));
        newer.next().map_or(piece, |(_, other)| *other)
    }

    /// The versions of a card that were seen.
    fn versions(&self, card: usize) -> Vec<String> {
        let card = self.game.profile().album.get(card).copied().unwrap_or(&[]);
        let names = card.iter().map(|number| format!("v{number:06}"));
        names
            .filter(|name| self.progress().seen.contains(name))
            .collect()
    }

    fn picture(name: &str) -> Asset {
        Asset::Picture {
            folder: "grp".into(),
            name: format!("{name}.tga"),
            curves: Vec::new(),
            key: None,
        }
    }

    /// Lines under each other in the middle of the screen.
    fn list(&self, items: Vec<(String, Action)>) -> Vec<Entry> {
        let (width, height) = (520.0, 52.0);
        let top = (HEIGHT - items.len() as f32 * height) / 2.0 + 30.0;
        let entry = |(row, (text, action)): (usize, (String, Action))| Entry {
            rect: [
                (WIDTH - width) / 2.0,
                top + row as f32 * height,
                width,
                height - 8.0,
            ],
            label: Label::Text(text),
            action,
        };
        items.into_iter().enumerate().map(entry).collect()
    }

    /// Many items in columns, and the way back.
    fn table(&self, columns: usize, rows: usize, items: Vec<(Label, Action)>) -> Vec<Entry> {
        let (width, height) = (1160.0 / columns as f32, 560.0 / rows as f32);
        let entry = |(index, (label, action)): (usize, (Label, Action))| Entry {
            rect: [
                60.0 + (index / rows) as f32 * width,
                84.0 + (index % rows) as f32 * height,
                width - 12.0,
                height - 4.0,
            ],
            label,
            action,
        };
        let mut out: Vec<_> = items.into_iter().enumerate().map(entry).collect();
        out.push(self.way_back());
        out
    }

    fn way_back(&self) -> Entry {
        Entry {
            rect: [60.0, 660.0, 160.0, 40.0],
            label: Label::Text(self.say("戻る", "返回")),
            action: Action::Back,
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let say = |japanese: &str, chinese: &str| self.say(japanese, chinese);
        let on_off = |on: bool| if on { "ON" } else { "OFF" };
        match self.screen {
            Screen::Title => {
                let starts = self.game.starts().into_iter();
                let mut items: Vec<_> = starts
                    .map(|(title, script)| (title.to_owned(), Action::Start(script)))
                    .collect();
                items.extend([
                    (say("ロード", "读取存档"), Action::Open(Screen::Load)),
                    (say("設定", "设置"), Action::Open(Screen::Settings)),
                    (say("CG鑑賞", "CG 鉴赏"), Action::Open(Screen::Album(0))),
                    (say("音楽", "音乐"), Action::Open(Screen::Music)),
                    (say("回想", "回想"), Action::Open(Screen::Replays)),
                    (say("終了", "退出"), Action::Quit),
                ]);
                self.list(items)
            }
            Screen::Game => {
                let Some(engine) = &self.engine else {
                    return Vec::new();
                };
                let choices = engine.choices();
                let height = 62.0;
                let top = (HEIGHT - 200.0 - choices.len() as f32 * height) / 2.0;
                let entry = |(index, text): (usize, &u32)| Entry {
                    rect: [
                        190.0,
                        top.max(20.0) + index as f32 * height,
                        900.0,
                        height - 12.0,
                    ],
                    label: Label::Line(String::new(), engine.script().to_owned(), *text),
                    action: Action::Choice(index),
                };
                choices.iter().enumerate().map(entry).collect()
            }
            Screen::Menu => {
                let mut items = vec![(say("続ける", "继续"), Action::Back)];
                if self.can_save() {
                    items.push((say("セーブ", "保存"), Action::Open(Screen::Save)));
                }
                items.extend([
                    (say("ロード", "读取存档"), Action::Open(Screen::Load)),
                    (say("履歴", "历史文本"), Action::Open(Screen::Log(0))),
                    (say("設定", "设置"), Action::Open(Screen::Settings)),
                    (say("タイトルへ", "回到标题"), Action::Title),
                ]);
                self.list(items)
            }
            Screen::Save | Screen::Load => {
                let save = self.screen == Screen::Save;
                let entry = |(slot, line): (usize, &Option<Option<Line>>)| {
                    let number = match slot {
                        QUICK => "Q ".to_owned(),
                        _ => format!("{slot:02}"),
                    };
                    let label = match line {
                        Some(Some(line)) => {
                            Label::Line(format!("{number}  "), line.script.clone(), line.text)
                        }
                        Some(None) => Label::Text(format!("{number}  ……")),
                        None => Label::Text(format!("{number}  -")),
                    };
                    let usable = save || line.is_some();
                    (
                        label,
                        if usable {
                            Action::Slot(slot)
                        } else {
                            Action::Nothing
                        },
                    )
                };
                let slots = self.slots.iter().enumerate().map(entry).collect();
                self.table(2, SLOTS / 2, slots)
            }
            Screen::Settings => {
                let settings = &self.settings;
                let speed = match settings.text_speed {
                    0 => say("一括表示", "立即显示"),
                    speed => speed.to_string(),
                };
                let delay = settings.auto_delay as f32 / 10.0;
                let [music, sound, voice] = settings.volume;
                let mut items = vec![
                    format!("{}  {speed}", say("文字速度", "文字速度")),
                    format!(
                        "{}  {delay:.1}",
                        say("オート待ち時間（秒）", "自动播放等待（秒）")
                    ),
                    format!(
                        "{}  {}",
                        say("未読スキップ", "跳过未读"),
                        on_off(settings.skip_unread)
                    ),
                    format!("{}  {music}", say("音楽の音量", "音乐音量")),
                    format!("{}  {sound}", say("効果音の音量", "音效音量")),
                    format!("{}  {voice}", say("音声の音量", "语音音量")),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, text)| (text, Action::Setting(index)))
                .collect::<Vec<_>>();
                items.push((say("戻る", "返回"), Action::Back));
                self.list(items)
            }
            Screen::Album(page) => {
                let count = self.game.profile().album.len();
                let first = page * GRID;
                let mut out: Vec<_> = (first..count.min(first + GRID))
                    .map(|card| Entry {
                        rect: grid(card - first),
                        label: match self.versions(card).is_empty() {
                            true => Label::Text("？".into()),
                            false => Label::None,
                        },
                        action: match self.versions(card).is_empty() {
                            true => Action::Nothing,
                            false => Action::Open(Screen::Picture(card, 0)),
                        },
                    })
                    .collect();
                let turn = |x: f32, text: &str, page: usize| Entry {
                    rect: [x, 660.0, 80.0, 40.0],
                    label: Label::Text(text.into()),
                    action: Action::Turn(Screen::Album(page)),
                };
                let last = count.saturating_sub(1) / GRID;
                out.push(turn(1040.0, "＜", page.checked_sub(1).unwrap_or(last)));
                out.push(turn(1140.0, "＞", if page < last { page + 1 } else { 0 }));
                out.push(self.way_back());
                out
            }
            Screen::Music => {
                let music = self.game.profile().music.iter();
                let items = music.map(|(piece, title)| match self.heard(*piece) {
                    true => (Label::Text((*title).to_owned()), Action::Music(*piece)),
                    false => (Label::Text("？？？".into()), Action::Nothing),
                });
                self.table(3, 21, items.collect())
            }
            Screen::Replays => {
                let replays = self.game.profile().replays.iter().enumerate();
                let items =
                    replays.map(
                        |(index, (flag, _, title))| match self.progress().flag(*flag) {
                            true => (Label::Text((*title).to_owned()), Action::Replay(index)),
                            false => (Label::Text("？？？".into()), Action::Nothing),
                        },
                    );
                self.table(2, 12, items.collect())
            }
            Screen::Log(_) | Screen::Picture(..) => Vec::new(),
        }
    }

    fn wanted(&self) -> Vec<Asset> {
        let mut out = Vec::new();
        if let Some(engine) = &self.engine {
            out.extend(scene::wanted(engine.stage()));
            out.push(Asset::Flake);
        }
        match self.screen {
            Screen::Album(page) => {
                let cards = page * GRID..(page + 1) * GRID;
                let first = |card| self.versions(card).into_iter().next();
                out.extend(cards.filter_map(first).map(|name| Self::picture(&name)));
            }
            Screen::Picture(card, version) => {
                let name = self.versions(card).into_iter().nth(version);
                out.extend(name.map(|name| Self::picture(&name)));
            }
            _ => {}
        }
        out
    }

    fn draw(&mut self, sizes: Sizes) -> Result<Vec<Layer>> {
        let mut out = Vec::new();
        let mut front = Vec::new();
        if let Some(engine) = &self.engine {
            let now = engine.now();
            out.extend(scene::stage(scene::WIDE, engine.stage(), now, sizes));
            if let Some(card) = engine.stage().calendar {
                let time = progress(now, card.start, card.length);
                let opacity = (time.min(1.0 - time) * 8.0).clamp(0.0, 1.0);
                let [year, month, day] = card.date;
                let text = format!("{year:04} / {month:02} / {day:02}");
                let size = 56.0;
                let x = (WIDTH - text_width(&text, size)) / 2.0;
                let mut glyphs = Vec::new();
                write(&text, [x, (HEIGHT - size) / 2.0], size, WHITE, &mut glyphs);
                front.push(Layer::fill(
                    [0.0, 280.0, WIDTH, 160.0],
                    NIGHT,
                    0.7 * opacity,
                ));
                let mut text = Layer::new(WHOLE, Paint::Text(glyphs));
                text.opacity = opacity;
                front.push(text);
            }
        }
        if self.engine.is_some() && self.screen == Screen::Game && !self.text_off {
            self.show_text(&mut out)?;
        }
        out.append(&mut front);
        match self.screen {
            Screen::Game => {}
            Screen::Title => {
                out = vec![Layer::fill(WHOLE, NIGHT, 1.0)];
                let mut glyphs = Vec::new();
                let title = self.game.profile().name;
                let x = (WIDTH - text_width(title, 64.0)) / 2.0;
                write(title, [x, 70.0], 64.0, WHITE, &mut glyphs);
                out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
            }
            Screen::Picture(..) => out = vec![Layer::fill(WHOLE, [0; 3], 1.0)],
            _ if self.engine.is_some() => out.push(Layer::fill(WHOLE, NIGHT, 0.86)),
            _ => out = vec![Layer::fill(WHOLE, NIGHT, 1.0)],
        }
        self.show_pictures(sizes, &mut out);
        if let Screen::Log(at) = self.screen {
            self.show_log(at, &mut out)?;
        }
        self.show_entries(&mut out)?;
        self.show_marks(&mut out);
        Ok(out)
    }

    /// Text of the game: with its own characters if they are there.
    fn letters(
        &self,
        block: &Block,
        [x, y]: [f32; 2],
        shown: usize,
        color: [u8; 4],
        to: &mut Writing,
    ) {
        let own = self.game.has_letters();
        for placed in block.placed.iter().filter(|placed| placed.order < shown) {
            let (at, size) = ([x + placed.at[0], y + placed.at[1]], placed.size);
            if own {
                // Codes without a picture are typing errors, and show nothing.
                let Some(cell) = layout::cell(placed.code, self.game.chinese) else {
                    continue;
                };
                let unit = size / font::BODY as f32;
                let margin = font::MARGIN as f32 * unit;
                let side = font::CELL as f32 * unit;
                to.letters.push(Letter {
                    cell,
                    rect: [at[0] - margin, at[1] - margin, side, side],
                    color,
                });
            } else if let Some(character) = font::character(placed.code) {
                to.glyphs.push(Glyph {
                    character,
                    at,
                    size,
                    width: layout::width(placed.code, size),
                    color,
                });
            }
        }
    }

    fn block(&self, script: &str, text: u32, size: f32, width: f32) -> Result<Block> {
        Ok(layout::block(&self.game.text(script, text)?, size, width))
    }

    fn show_text(&mut self, out: &mut Vec<Layer>) -> Result<()> {
        if self
            .engine
            .as_ref()
            .is_some_and(|engine| engine.page().is_some())
        {
            return self.show_page(out);
        }
        let Some((block, _)) = self.typed()? else {
            return Ok(());
        };
        let Some(line) = self.engine.as_ref().and_then(Engine::line) else {
            return Ok(());
        };
        let shown = self.shown(&block);
        // The line that the last visible character is on.
        let last = block
            .placed
            .iter()
            .rev()
            .find(|placed| placed.order < shown);
        let row = last.map_or(0, |placed| (placed.at[1] / (TEXT * PITCH)) as usize) + 1;
        let lines = block.lines.clamp(WINDOW_LINES[0], WINDOW_LINES[1]);
        let grown = (lines - WINDOW_LINES[0]) as f32 * TEXT * PITCH;
        let top = WINDOW[1] - grown;
        let mut writing = Writing::default();
        out.push(Layer::fill(
            [WINDOW[0], top, WINDOW[2], WINDOW_END - top],
            NIGHT,
            0.72,
        ));
        if let Some(speaker) = line.speaker {
            let name = self.block(&line.script, speaker, NAME, 600.0)?;
            let width = name
                .placed
                .iter()
                .map(|p| p.at[0] + p.size)
                .fold(0.0, f32::max);
            if name.count > 0 {
                let rect = [WINDOW[0], top - 44.0, width + 2.0 * PAD, 44.0];
                out.push(Layer::fill(rect, NIGHT, 0.72));
                let at = [WINDOW[0] + PAD, top - 40.0 - NAME * (PITCH - 1.0) + 4.0];
                self.letters(&name, at, name.count, ACTIVE, &mut writing);
            }
        }
        // Of a text that is too long the window shows the end.
        let hidden = row.saturating_sub(lines) as f32 * TEXT * PITCH;
        let mut block = block;
        block.placed.retain(|placed| placed.at[1] >= hidden);
        let at = [WINDOW[0] + PAD, top + 14.0 - hidden];
        self.letters(&block, at, shown, WHITE, &mut writing);
        writing.into_layers(out);
        Ok(())
    }

    /// Text over the whole screen: the lines since the last empty page.
    fn show_page(&mut self, out: &mut Vec<Layer>) -> Result<()> {
        let mut full = false;
        loop {
            let Some(engine) = &self.engine else {
                return Ok(());
            };
            let lines = engine.page().unwrap_or_default();
            if lines.is_empty() {
                return Ok(());
            }
            let mut writing = Writing::default();
            let mut y = PAGE[1];
            for (index, line) in lines.iter().enumerate() {
                let block = self.block(&line.script, line.text, TEXT, PAGE[2])?;
                let last = index + 1 == lines.len();
                let shown = if last {
                    self.shown(&block)
                } else {
                    block.count
                };
                self.letters(&block, [PAGE[0], y], shown, WHITE, &mut writing);
                y += block.lines as f32 * TEXT * PITCH;
            }
            if y > PAGE[1] + PAGE[3] && lines.len() > 1 && !full {
                full = true;
                if let Some(engine) = &mut self.engine {
                    engine.turn_page();
                }
                continue;
            }
            out.push(Layer::fill(WHOLE, NIGHT, 0.55));
            writing.into_layers(out);
            return Ok(());
        }
    }

    fn show_pictures(&self, sizes: Sizes, out: &mut Vec<Layer>) {
        let mut show = |name: String, frame: [f32; 4]| {
            let asset = Self::picture(&name);
            let Some([width, height]) = sizes(&asset) else {
                return;
            };
            // As large as fits.
            let scale = (frame[2] / width).min(frame[3] / height);
            let (w, h) = (width * scale, height * scale);
            let rect = [
                frame[0] + (frame[2] - w) / 2.0,
                frame[1] + (frame[3] - h) / 2.0,
                w,
                h,
            ];
            let part = [0.0, 0.0, width, height];
            out.push(Layer::new(rect, Paint::Image { asset, part }));
        };
        match self.screen {
            Screen::Album(page) => {
                for place in 0..GRID {
                    if let Some(name) = self.versions(page * GRID + place).into_iter().next() {
                        show(name, grid(place));
                    }
                }
            }
            Screen::Picture(card, version) => {
                if let Some(name) = self.versions(card).into_iter().nth(version) {
                    show(name, WHOLE);
                }
            }
            _ => {}
        }
    }

    fn show_log(&self, at: usize, out: &mut Vec<Layer>) -> Result<()> {
        let Some(engine) = &self.engine else {
            return Ok(());
        };
        let end = engine.log.len().saturating_sub(at);
        let mut writing = Writing::default();
        let mut bottom = 690.0;
        for line in engine.log[..end].iter().rev() {
            let block = self.block(&line.script, line.text, SMALL, 900.0)?;
            let height = block.lines.max(1) as f32 * SMALL * PITCH + 10.0;
            if bottom - height < 20.0 {
                break;
            }
            bottom -= height;
            self.letters(&block, [270.0, bottom], block.count, WHITE, &mut writing);
            if let Some(speaker) = line.speaker {
                let name = self.block(&line.script, speaker, SMALL, 180.0)?;
                self.letters(&name, [70.0, bottom], name.count, ACTIVE, &mut writing);
            }
        }
        writing.into_layers(out);
        Ok(())
    }

    fn show_entries(&self, out: &mut Vec<Layer>) -> Result<()> {
        let entries = self.entries();
        let mut writing = Writing::default();
        let small = matches!(
            self.screen,
            Screen::Music | Screen::Save | Screen::Load | Screen::Replays
        );
        for (index, entry) in entries.iter().enumerate() {
            let chosen = index == self.selected && entry.action != Action::Nothing;
            let [x, y, w, h] = entry.rect;
            let picture = matches!(entry.label, Label::None);
            if !small || chosen {
                let opacity = match (picture, chosen) {
                    (true, true) => 0.25,
                    (true, false) => 0.0,
                    (false, true) => 0.92,
                    (false, false) => 0.62,
                };
                let color = if picture {
                    [255; 3]
                } else if chosen {
                    [52, 66, 92]
                } else {
                    [28, 37, 54]
                };
                if opacity > 0.0 {
                    out.push(Layer::fill(entry.rect, color, opacity));
                }
            }
            let color = match entry.action {
                Action::Nothing => DIM,
                _ if chosen => ACTIVE,
                _ => WHITE,
            };
            let size = match self.screen {
                Screen::Music => 17.0,
                Screen::Game => TEXT * 0.9,
                _ => MENU.min(h * 0.62),
            };
            let middle = y + (h - size) / 2.0;
            let start = if small { x + 10.0 } else { x + 24.0 };
            match &entry.label {
                Label::None => {}
                Label::Text(text) => {
                    let wide = text_width(text, size);
                    // A title that is too long for its column gets smaller characters.
                    let size = size.min(size * (w - 14.0) / wide.max(1.0));
                    let at = if small {
                        start
                    } else {
                        x + (w - text_width(text, size)) / 2.0
                    };
                    write(text, [at, middle], size, color, &mut writing.glyphs);
                }
                Label::Line(front, script, text) => {
                    write(front, [start, middle], size, color, &mut writing.glyphs);
                    let left = start + text_width(front, size);
                    let mut block = self.block(script, *text, size, x + w - left - 10.0)?;
                    // Only the first line has room.
                    block.placed.retain(|placed| placed.at[1] < size * PITCH);
                    let left = if small {
                        left
                    } else {
                        let end = block
                            .placed
                            .iter()
                            .map(|p| p.at[0] + p.size)
                            .fold(0.0, f32::max);
                        x + (w - end) / 2.0
                    };
                    let at = [left, middle - size * (PITCH - 1.0)];
                    self.letters(&block, at, block.count, color, &mut writing);
                }
            }
        }
        writing.into_layers(out);
        Ok(())
    }

    fn show_marks(&self, out: &mut Vec<Layer>) {
        let mut glyphs = Vec::new();
        if self.screen == Screen::Game && !self.text_off {
            let mark = if self.skips() {
                "SKIP"
            } else if self.auto {
                "AUTO"
            } else {
                ""
            };
            write(mark, [1190.0, 14.0], 20.0, ACTIVE, &mut glyphs);
        }
        if let Some((text, _)) = &self.notice {
            let x = (WIDTH - text_width(text, MENU)) / 2.0;
            out.push(Layer::fill(
                [x - 24.0, 12.0, WIDTH - 2.0 * x + 48.0, 44.0],
                NIGHT,
                0.85,
            ));
            write(text, [x, 22.0], MENU, WHITE, &mut glyphs);
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
    }
}

impl Story for Player {
    fn canvas(&self) -> [f32; 2] {
        [WIDTH, HEIGHT]
    }

    fn update(&mut self, now: u64, inputs: &[Input]) -> Result<()> {
        self.advance_to(now, inputs)
    }

    fn take_orders(&mut self) -> Vec<Order> {
        std::mem::take(&mut self.orders)
    }

    fn movie_done(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.movie_done();
        }
    }

    fn hear(&mut self, playing: Sounding) {
        if let Some(engine) = &mut self.engine {
            engine.music_on = playing.music;
            engine.voices = playing.voices;
            engine.sounds = playing.sounds;
            engine.movies = playing.movies;
        }
    }

    fn skipping(&self) -> bool {
        self.skips()
    }

    fn gain(&self, kind: Kind) -> f32 {
        self.settings.volume[kind as usize].min(10) as f32 / 10.0
    }

    fn assets(&self) -> Vec<Asset> {
        self.wanted()
    }

    fn layers(&mut self, sizes: Sizes) -> Result<Vec<Layer>> {
        self.draw(sizes)
    }

    fn image(&self, asset: &Asset) -> Result<Option<Image>> {
        self.game.image(asset)
    }

    fn music(&self, piece: i32) -> Found {
        (format!("music {piece}"), self.game.music(piece))
    }

    fn sound(&self, sound: i32) -> Found {
        (format!("sound {sound}"), self.game.sound(sound))
    }

    fn voice(&self, voice: Voice) -> Found {
        let Voice { scene, line, who } = voice;
        let name = format!("voice {scene:04}_{line:04}_{who:02}");
        (name, self.game.voice(voice))
    }

    fn movie(&self, name: &str) -> Option<String> {
        self.game.movie(name).map(str::to_owned)
    }

    fn problems(&self) -> Vec<String> {
        let engine = self.engine.iter();
        let problems = engine.flat_map(|engine| &engine.problems);
        problems.cloned().collect()
    }

    fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "profile": self.game.profile().name,
            "chinese": self.game.chinese,
            "position": self.engine.as_ref().map(Engine::position),
        })
    }
}

/// Place of a picture on a page of the album.
fn grid(index: usize) -> [f32; 4] {
    let (column, row) = ((index % 3) as f32, (index / 3) as f32);
    [160.0 + column * 330.0, 30.0 + row * 205.0, 300.0, 190.0]
}
