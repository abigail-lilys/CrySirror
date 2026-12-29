// SPDX-License-Identifier: MPL-2.0
//! A game of the older generation as the reader uses it: title, pages of text, choices,
//! the map, menu, saving, settings and the collections. The screens show the game's own
//! images where it has them, and plain text where not.

mod export;

use super::{
    HEIGHT, WIDTH,
    bar::{self, Bar, Button, Look},
    days::{Date, Special},
    engine::{
        Card, Choice, Clock, Engine, Meeting, Note, PAGE, PAGE_FORMAT, Pace, Progress, TURN, Wait,
    },
    game::Game,
    map,
    original::{Head, Save, Shared},
    stage::{Stage, WHOLE, picture},
    tables::Tables,
    text::{self, Block, NAME, Names},
};
use crate::{
    animation::{Animation, Playing},
    engine::{Request, Skip, Speech, Voice},
    host::{Found, Kind, Sounding, Story},
    image::Image,
    player::{Input, Order, Store},
    scene::{Asset, Glyph, Layer, Paint, Sizes},
    stage::Picture,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::service::CivilTime;
use crysirror_tasks::{Task, TaskPool};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// Slots on a page, and pages.
const PAGE_SLOTS: usize = 10;
const SLOTS: usize = 100;
/// Pages of saves of the original program come after the own ones.
const PAGES: usize = SLOTS / PAGE_SLOTS;
/// Lets files tell their format, which changes with what a running story holds.
const SLOT_FORMAT: &str = "crysirror-leaf-lf-1";
const FORMAT: &str = "crysirror-leaf-lf-1";
const SYSTEM_FILE: &str = "system.json";
const NATIVE_FILE: &str = "Sys.sav";

/// Last bytes observed in the client save mount. The installed file can
/// seed the native image but never counts as a writable revision.
#[derive(Default)]
struct SystemFiles {
    json: Option<Vec<u8>>,
    native: Arc<[u8]>,
    local: bool,
    job: Option<Task<Vec<u8>>>,
    suspended: bool,
}

impl SystemFiles {
    fn check_native(&self, store: &dyn Store) -> Result<()> {
        ensure!(
            store.read(NATIVE_FILE)?.as_deref() == self.local.then_some(self.native.as_ref()),
            "LF Sys.sav changed since loading"
        );
        Ok(())
    }

    fn publish(&mut self, store: &dyn Store, bytes: Vec<u8>) -> Result<()> {
        self.check_native(store)?;
        if !self.local || self.native.as_ref() != bytes {
            store.write(NATIVE_FILE, &bytes)?;
            self.native = bytes.into();
            self.local = true;
        }
        Ok(())
    }

    fn check_json(&self, store: &dyn Store) -> Result<()> {
        ensure!(
            store.read(SYSTEM_FILE)? == self.json,
            "LF system.json changed since loading"
        );
        Ok(())
    }
}
/// Cards on a page of the album.
const GRID: usize = 12;

const WHITE: [u8; 4] = [255; 4];
const GREY: [u8; 4] = [160, 160, 160, 255];
const DIM: [u8; 4] = [130, 138, 150, 255];
const ACTIVE: [u8; 4] = [255, 222, 140, 255];
const INK: [u8; 4] = [120, 43, 56, 255];
const PAST: [u8; 4] = [255, 255, 192, 255];
const NIGHT: [u8; 3] = [16, 22, 34];
/// Sounds of the menus: pointing, choosing, going back, and starting.
const POINT: i32 = 9108;
const PICK: i32 = 9104;
const LEAVE: i32 = 9107;
const BEGIN: i32 = 9111;
const TURN_PAGE: i32 = 9012;
/// On the map: picking someone, and turning to another field.
const VISIT: i32 = 9014;
const FIELD: i32 = 9015;
/// Ticks after a page in automatic mode.
const AUTO: u64 = 120;
/// Distance between choices.
const CHOICE: f32 = 47.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0 shows pages at once, 1 is fast, 2 usual, 3 slow.
    pub text: u32,
    /// Times that changes of the picture take: 0 none, 1, 2 usual, 4 slow.
    pub effects: u32,
    pub skip_unread: bool,
    /// Music, sound and voice, each 0 to 10.
    pub volume: [u32; 3],
    /// Eighths of the background's light that are left under text.
    pub light: u32,
    /// The bar at the side: 0 is pale and 2 is gone until it is pointed at, 1 stays,
    /// and 3 has none.
    pub bar: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            text: 2,
            effects: 2,
            skip_unread: false,
            volume: [7, 10, 10],
            light: 4,
            bar: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct System {
    format: String,
    settings: Settings,
    progress: Progress,
    /// Names of the main character that are not the usual ones.
    #[serde(default)]
    names: Option<Names>,
}

/// What a slot says about itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    date: Date,
    line: String,
    /// Counts the saves, so that the newest one can be found.
    number: u64,
    back: Option<Picture>,
    /// The whole picture and its time. Older slots have only the background.
    #[serde(default)]
    look: Option<Box<(Stage, u64)>>,
}

#[derive(Serialize, Deserialize)]
struct Slot {
    format: String,
    label: Label,
    story: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Title,
    /// The names of the main character, before a story begins.
    Names,
    Extras,
    Game,
    Menu,
    /// Pages back from the last one.
    Log(usize),
    /// JSON pages 0..10, client PC pages 10..20.
    Save(usize),
    Load(usize),
    /// Whether to write over a slot, or to load it.
    Ask(usize, bool),
    Settings,
    Album(usize),
    /// Card and version.
    View(usize, usize),
    Music,
    Replays,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Start,
    /// One of the names, to be typed.
    Name(usize),
    /// The names as the game has them.
    UsualNames,
    Open(Screen),
    /// Another page of the same screen.
    Turn(Screen),
    Back,
    Title,
    Quit,
    HideText,
    Slot(usize),
    /// Saves to a slot, or loads it.
    Do(usize, bool),
    Choice(usize),
    Visit(usize),
    /// Turns the map to the left, or to the right.
    Field(bool),
    Setting(usize),
    Music(i32),
    Replay(usize),
    Nothing,
}

/// An image with a part for each state of a button: left alone, and pointed at.
struct Art {
    name: &'static str,
    parts: [[f32; 2]; 2],
}

/// Something to point at. The text shows if the art is not there.
struct Entry {
    rect: [f32; 4],
    art: Option<Art>,
    text: String,
    action: Action,
}

pub struct Player {
    pub game: Arc<Game>,
    pub settings: Settings,
    pub engine: Option<Engine>,
    /// While no engine has it.
    progress: Progress,
    store: Box<dyn Store + Send + Sync>,
    system_files: Mutex<SystemFiles>,
    progress_pool: TaskPool,
    screen: Screen,
    /// Screens below this one, each with what was selected there.
    back: Vec<(Screen, usize)>,
    selected: usize,
    pub auto: bool,
    text_off: bool,
    now: u64,
    slots: Vec<Option<Label>>,
    orders: Vec<Order>,
    seed: u64,
    lenient: bool,
    /// The piece that the music screen plays.
    listening: Option<i32>,
    /// Something to tell for a moment, and until when.
    notice: Option<(String, u64)>,
    /// A movie before the title.
    intro: bool,
    /// Pictures of the album, by card.
    cards: Vec<Vec<String>>,
    replays: Vec<String>,
    pieces: Vec<i32>,
    /// Animations of the clock and the map, which show in every frame.
    animations: Mutex<BTreeMap<String, Option<Arc<Animation>>>>,
    /// Names for the next story, and as they are being typed.
    names: Names,
    typed: [String; 6],
    pointer: [f32; 2],
    /// How much of the bar shows, 0 to 1.
    bar: f32,
    map: map::View,
    tables: Arc<Tables>,
    /// Saves of the original program: their numbers and what they show.
    originals: Vec<Original>,
    next_thumbnail: u32,
    export: Option<export::Pending>,
}

fn inside(rect: [f32; 4], [x, y]: [f32; 2]) -> bool {
    x >= rect[0] && y >= rect[1] && x < rect[0] + rect[2] && y < rect[1] + rect[3]
}

fn slot_name(slot: usize) -> String {
    format!("save{slot:02}.json")
}

/// Text in the host's font. Gives where it ends.
fn write(text: &str, [mut x, y]: [f32; 2], size: f32, color: [u8; 4], out: &mut Vec<Glyph>) -> f32 {
    for character in text.chars() {
        let width = text::width(character, size);
        out.push(Glyph {
            character,
            at: [x, y],
            size,
            width,
            color,
        });
        x += width;
    }
    x
}

fn text_width(text: &str, size: f32) -> f32 {
    text.chars().map(|one| text::width(one, size)).sum()
}

/// Each name with its reading.
fn split(names: Names) -> [String; 6] {
    [
        names.family,
        names.family_reading,
        names.given,
        names.given_reading,
        names.nick,
        names.nick_reading,
    ]
}

fn join(names: [String; 6]) -> Names {
    let [
        family,
        family_reading,
        given,
        given_reading,
        nick,
        nick_reading,
    ] = names;
    Names {
        family,
        family_reading,
        given,
        given_reading,
        nick,
        nick_reading,
    }
}

/// A character for a name, which are all of full width.
fn wide(character: char) -> Option<char> {
    match character {
        '!'..='~' => char::from_u32(character as u32 + 0xfee0),
        '\u{ff61}'..='\u{ff9f}' => None,
        _ if character.is_control() || character.is_whitespace() => None,
        _ => Some(character),
    }
}

fn original_name(slot: usize) -> String {
    format!("save_{slot:02}.sav")
}

struct Original {
    number: usize,
    head: Head,
    // Only a save-mount file may be replaced. Keep the exact revision
    // shown in the load menu so a changed slot is never silently used.
    local: Option<Vec<u8>>,
    thumbnail: u32,
}

impl Original {
    fn label(&self) -> String {
        let prefix = if self.local.is_some() { "PC" } else { "元" };
        format!("{prefix}{:02}", self.number + 1)
    }
}

fn originals(game: &Game, store: &dyn Store) -> Vec<Original> {
    let mut out = Vec::new();
    for local in [false, true] {
        for number in 0..SLOTS {
            let name = original_name(number);
            let data = if local {
                store.read(&name)
            } else {
                game.store.beside(&name, 1 << 20)
            };
            let read = data.and_then(|bytes| {
                bytes
                    .map(|bytes| {
                        let head = Save::parse(&bytes)?.head;
                        Ok(Original {
                            number,
                            head,
                            local: local.then_some(bytes),
                            thumbnail: out.len() as u32,
                        })
                    })
                    .transpose()
            });
            match read {
                Ok(Some(slot)) => out.push(slot),
                Ok(None) => {}
                Err(error) => log::warn!("Leaf: {name} (local={local}): {error:#}"),
            }
        }
    }
    out
}

fn grid(index: usize) -> [f32; 4] {
    let (column, row) = ((index % 4) as f32, (index / 4) as f32);
    [55.0 + 177.0 * column, 114.0 + 128.0 * row, 160.0, 120.0]
}

fn slot_rect(index: usize) -> [f32; 4] {
    let (column, row) = ((index / 5) as f32, (index % 5) as f32);
    [16.0 + 390.0 * column, 112.0 + 76.0 * row, 380.0, 74.0]
}

/// Cards of the album: event pictures whose numbers differ in the last digit only.
fn cards(game: &Game) -> Vec<Vec<String>> {
    let mut names: Vec<String> = game
        .store
        .names("grp")
        .into_iter()
        .filter_map(|name| {
            let name = name.to_ascii_lowercase();
            let stem = name.strip_suffix(".tga")?.to_owned();
            let number = stem.strip_prefix(['v', 'h'])?;
            let known = number.len() == 6 && number.bytes().all(|byte| byte.is_ascii_digit());
            known.then_some(stem)
        })
        .collect();
    // The usual ones come first.
    names.sort_by_key(|name| (name.starts_with('h'), name.clone()));
    names.dedup();
    let mut cards: Vec<Vec<String>> = Vec::new();
    for name in names {
        match cards.last_mut() {
            Some(card) if card[0][..6] == name[..6] => card.push(name),
            _ => cards.push(vec![name]),
        }
    }
    // Pictures without a small one were never in the album.
    let small = |card: &Vec<String>| {
        let has = |name: &String| game.has("grp", &format!("t{name}.tga"));
        card.iter().any(has)
    };
    if cards.iter().any(small) {
        cards.retain(small);
    }
    cards
}

impl Player {
    pub fn new(
        game: Arc<Game>,
        store: Box<dyn Store + Send + Sync>,
        seed: u64,
        lenient: bool,
    ) -> Result<Self> {
        let (cards, mut pieces) = (cards(&game), game.pieces());
        let tables = game.tables();
        // Those that the original does not list come last.
        pieces.sort_by_key(|piece| {
            let place = tables.music.iter().position(|other| other == piece);
            (place.unwrap_or(usize::MAX), *piece)
        });
        let names = game.profile().default_names();
        let mut replays = game.scripts();
        let start = game.profile().replays;
        replays.retain(|name| name.starts_with(start) && name.len() == start.len() + 5);
        let mut player = Self {
            game,
            settings: Settings::default(),
            engine: None,
            progress: Progress::default(),
            store,
            system_files: Mutex::default(),
            progress_pool: TaskPool::new("leaf-progress", 1, 2)?,
            screen: Screen::Title,
            back: Vec::new(),
            selected: 0,
            auto: false,
            text_off: false,
            now: 0,
            slots: Vec::new(),
            orders: Vec::new(),
            seed,
            lenient,
            listening: None,
            notice: None,
            intro: false,
            cards,
            replays,
            pieces,
            animations: Mutex::default(),
            typed: split(names.clone()),
            names,
            pointer: [0.0; 2],
            bar: 0.0,
            map: map::View::default(),
            tables,
            originals: Vec::new(),
            next_thumbnail: 0,
            export: None,
        };
        player.originals = originals(&player.game, player.store.as_ref());
        player.next_thumbnail = player.originals.len() as u32;
        player.load_system()?;
        for slot in 0..SLOTS {
            let data = player.store.read(&slot_name(slot))?;
            // A damaged slot must not hide the others.
            let label = data.and_then(|data| serde_json::from_slice::<Slot>(&data).ok());
            player.slots.push(label.map(|slot| slot.label));
        }
        if player.game.movie("Leaf_").is_some() {
            player.intro = true;
            let movie = Request::Movie("Leaf_".to_owned());
            player.orders.push(Order::Play(movie));
        }
        Ok(player)
    }

    fn load_system(&mut self) -> Result<()> {
        let json = self.store.read(SYSTEM_FILE)?;
        if let Some(data) = &json {
            let system: System = serde_json::from_slice(data).context("damaged settings")?;
            ensure!(system.format == FORMAT, "settings of another version");
            (self.settings, self.progress) = (system.settings, system.progress);
            self.settings.volume = self.settings.volume.map(|volume| volume.min(10));
            self.names = system
                .names
                .unwrap_or_else(|| self.game.profile().default_names());
            self.progress.flags.resize(super::original::FLAGS, 0);
        }
        let local = self.store.read(NATIVE_FILE)?;
        let mut files = SystemFiles {
            json,
            local: local.is_some(),
            ..Default::default()
        };
        if let Some(data) = local {
            // Never silently replace a damaged file in the save mount.
            let shared = Shared::parse(&data).context("damaged local LF Sys.sav")?;
            shared.apply(&mut self.progress, &self.game.scripts(), &self.tables);
            files.native = data.into();
        } else if files.json.is_none() {
            let installed = self
                .game
                .store
                .beside(NATIVE_FILE, 1 << 20)
                .and_then(|data| {
                    data.map(|bytes| Ok((Shared::parse(&bytes)?, bytes)))
                        .transpose()
                });
            match installed {
                Ok(Some((shared, bytes))) => {
                    shared.apply(&mut self.progress, &self.game.scripts(), &self.tables);
                    files.native = bytes.into();
                }
                Ok(None) => {}
                Err(error) => log::warn!("Leaf: installed Sys.sav: {error:#}"),
            }
        } else {
            // Migrate both directions from JSON-only profiles. Previously
            // the menu kept track numbers and the VM kept flags separately.
            for (index, &piece) in super::original::MUSIC.zip(&self.tables.music) {
                if self.progress.flag(index) == 1 {
                    self.progress.heard.insert(piece);
                } else if self.progress.heard.contains(&piece) {
                    self.progress.flags[index] = 1;
                }
            }
        }
        if files.native.is_empty() {
            files.native = Shared::encode(&[], &self.progress, &self.tables)?.into();
        }
        self.system_files = Mutex::new(files);
        Ok(())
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
            names: Some(self.names.clone()),
        };
        let json = serde_json::to_vec(&system)?;
        let mut files = self
            .system_files
            .lock()
            .map_err(|_| anyhow::anyhow!("LF system save interrupted"))?;
        // The full snapshot subsumes any uncommitted automatic marks.
        files.job = None;
        let native = Shared::encode(&files.native, &system.progress, &self.tables)?;
        files.check_json(&*self.store)?;
        // The two paths are individually atomic. Commit the native banks
        // first and retain their new revision if the supplement needs retry.
        files.publish(&*self.store, native)?;
        files.suspended = false;
        if files.json.as_ref() != Some(&json) {
            files.check_json(&*self.store)?;
            self.store.write(SYSTEM_FILE, &json)?;
            files.json = Some(json);
        }
        Ok(())
    }

    pub fn can_save(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::can_save)
    }

    /// The slot that was written last.
    fn newest(&self) -> Option<usize> {
        let slots = self.slots.iter().enumerate();
        let slots = slots.filter_map(|(slot, label)| Some((slot, label.as_ref()?.number)));
        slots
            .max_by_key(|(_, number)| *number)
            .map(|(slot, _)| slot)
    }

    pub fn save(&mut self, slot: usize) -> Result<()> {
        ensure!(slot < SLOTS, "there is no slot {slot}");
        let engine = self.engine.as_ref().context("nothing to save")?;
        let line = match engine.wait() {
            Some(Wait::Map) => "　ＭＡＰ選択".to_owned(),
            _ => engine.pages().last().map_or(String::new(), |page| {
                text::plain(&text::parse(&page.text))
                    .chars()
                    .take(14)
                    .collect()
            }),
        };
        let newest = self.newest().and_then(|slot| self.slots[slot].as_ref());
        let label = Label {
            date: engine.date(),
            line,
            number: newest.map_or(1, |label| label.number.saturating_add(1)),
            back: engine.stage().scene.back.clone(),
            look: Some(Box::new((engine.stage().still(), engine.now()))),
        };
        let data = Slot {
            format: SLOT_FORMAT.to_owned(),
            label: label.clone(),
            story: String::from_utf8(engine.save()?)?,
        };
        let bytes = serde_json::to_vec(&data)?;
        // Do not replace a story slot when progress publication fails.
        self.save_system()?;
        self.store.write(&slot_name(slot), &bytes)?;
        self.slots[slot] = Some(label);
        Ok(())
    }

    pub fn load(&mut self, slot: usize) -> Result<()> {
        if let Some(original) = slot.checked_sub(SLOTS) {
            return self.restore(original);
        }
        let data = self.store.read(&slot_name(slot))?;
        let data = data.context("the save slot is empty")?;
        let slot: Slot = serde_json::from_slice(&data).context("a damaged save slot")?;
        ensure!(slot.format == SLOT_FORMAT, "a save slot of another version");
        // The progress goes along only if the slot is sound.
        let story = slot.story.as_bytes();
        let mut engine = Engine::load(story, &self.game, Progress::default())?;
        engine.progress = self.take_progress();
        self.enter(engine);
        Ok(())
    }

    /// Export the current compatible ToHeart2 wait to the client save
    /// mount as save_00.sav through save_99.sav. The caller supplies a
    /// sampled local time and an 80 × 60 RGBA thumbnail of the story.
    /// JSON saves and the installed game's files remain independent.
    pub fn export_original(
        &mut self,
        slot: usize,
        time: CivilTime,
        thumbnail: &Image,
    ) -> Result<()> {
        ensure!(slot < SLOTS, "there is no slot {slot}");
        let engine = self.engine.as_ref().context("nothing to save")?;
        ensure!(self.export.is_none(), "PC save already pending");
        let bytes = engine
            .original_snapshot()?
            .encode(&self.game, time, thumbnail)?;
        self.publish_original(slot, bytes)
    }

    fn publish_original(&mut self, slot: usize, bytes: Vec<u8>) -> Result<()> {
        let head = Save::parse(&bytes)?.head;
        let name = original_name(slot);
        let index = self
            .originals
            .iter()
            .position(|entry| entry.local.is_some() && entry.number == slot);
        let expected = index.and_then(|i| self.originals[i].local.as_deref());
        let check = || -> Result<()> {
            ensure!(
                self.store.read(&name)?.as_deref() == expected,
                "{name} has changed or is unreadable"
            );
            Ok(())
        };
        let next = self
            .next_thumbnail
            .checked_add(1)
            .context("no thumbnail identifiers left")?;
        check()?;
        self.save_system()?;
        check()?;
        self.store.write(&name, &bytes)?;
        let new = Original {
            number: slot,
            head,
            local: Some(bytes),
            thumbnail: self.next_thumbnail,
        };
        self.next_thumbnail = next;
        if let Some(i) = index {
            self.originals[i] = new;
        } else {
            self.originals.push(new);
        }
        Ok(())
    }

    /// Goes on with a save of the original program.
    fn restore(&mut self, index: usize) -> Result<()> {
        let entry = self.originals.get(index).context("the slot is empty")?;
        let name = original_name(entry.number);
        let data = if let Some(expected) = &entry.local {
            let data = self.store.read(&name)?.context("the save is gone")?;
            ensure!(&data == expected, "{name} has changed");
            data
        } else {
            self.game
                .store
                .beside(&name, 1 << 20)?
                .context("the save is gone")?
        };
        let save = Save::parse(&data)?;
        let mut engine = Engine::restore(&save, &self.game, self.seed)?;
        engine.progress = self.take_progress();
        self.enter(engine);
        Ok(())
    }

    /// Starts the story, or a scene to see again.
    pub fn start(&mut self, replay: Option<&str>) -> Result<()> {
        // Other random numbers for every game of a session.
        self.seed = self
            .seed
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(self.now | 1);
        let mut engine = Engine::new(&self.game, replay, Progress::default(), self.seed)?;
        engine.progress = self.take_progress();
        let usual = self.names == self.game.profile().default_names();
        engine.set_names(self.names.clone(), usual);
        self.enter(engine);
        Ok(())
    }

    fn enter(&mut self, mut engine: Engine) {
        self.export = None;
        self.map = map::View::default();
        engine.lenient = self.lenient;
        self.engine = Some(engine);
        self.orders.push(Order::Silence);
        self.back.clear();
        self.go(Screen::Game);
        (self.auto, self.text_off, self.listening) = (false, false, None);
        self.set_pace();
    }

    fn set_pace(&mut self) {
        let settings = self.settings;
        let auto = self.auto.then_some(AUTO);
        if let Some(engine) = &mut self.engine {
            engine.pace = Pace {
                text: match settings.text {
                    0 => 0.0,
                    1 => 2.0,
                    3 => 0.5,
                    _ => 1.0,
                },
                effects: settings.effects.min(4).into(),
                auto,
                light: settings.light.min(8) as f32 / 8.0,
            };
        }
    }

    /// Back to the title, or to the scenes if one of them was running.
    fn leave(&mut self) -> Result<()> {
        let replay = self.engine.as_ref().is_some_and(Engine::replay);
        self.progress = self.take_progress();
        self.engine = None;
        self.orders.push(Order::Silence);
        self.back.clear();
        self.go(Screen::Title);
        if replay {
            self.back.push((Screen::Title, 0));
            self.go(Screen::Extras);
            self.open(Screen::Replays);
        }
        self.save_system()
    }

    fn go(&mut self, screen: Screen) {
        (self.screen, self.selected) = (screen, 0);
    }

    fn open(&mut self, screen: Screen) {
        self.back.push((self.screen, self.selected));
        self.go(screen);
        if matches!(screen, Screen::Save(_) | Screen::Load(_)) {
            self.selected = self.newest().unwrap_or(0) % PAGE_SLOTS;
        }
    }

    fn close(&mut self) -> Result<()> {
        if self.screen == Screen::Settings {
            self.save_system()?;
        }
        if self.screen == Screen::Music && self.listening.take().is_some() {
            self.orders.push(Order::Silence);
        }
        (self.screen, self.selected) = self.back.pop().unwrap_or((Screen::Title, 0));
        Ok(())
    }

    fn click(&mut self, sound: i32) {
        // Not every edition has the sounds of the menus.
        let name = format!("se_{sound:04}");
        let there = |ending| self.game.has("se", &format!("{name}.{ending}"));
        if there("wav") || there("ogg") {
            self.orders.push(Order::Play(Request::Sound {
                channel: None,
                sound,
                volume: 255,
                fade: 0,
                looping: false,
            }));
        }
    }

    fn tell(&mut self, text: &str) {
        self.notice = Some((text.to_owned(), self.now + 1500));
    }

    fn poll_progress(&mut self) -> Result<()> {
        let files = self
            .system_files
            .get_mut()
            .map_err(|_| anyhow::anyhow!("LF system save interrupted"))?;
        if files.suspended {
            return Ok(());
        }
        if let Some(job) = &mut files.job {
            let Some(bytes) = job.poll_owner()? else {
                return Ok(());
            };
            files.job = None;
            files.publish(&*self.store, bytes)?;
        }
        let Some(engine) = self.engine.as_mut().filter(|engine| !engine.marks.empty()) else {
            return Ok(());
        };
        // A cancelled full-save predecessor may still occupy a permit.
        // Leave the marks with the VM until the queue has room.
        let Ok(permit) = self.progress_pool.reserve() else {
            return Ok(());
        };
        let marks = std::mem::take(&mut engine.marks);
        let flags = engine.progress.flags.clone();
        let base = files.native.clone();
        files.job = Some(permit.spawn(move |cancel| {
            ensure!(!cancel.is_cancelled(), "cancelled LF system update");
            marks.encode(&base, &flags)
        })?);
        Ok(())
    }

    fn advance_to(&mut self, now: u64, inputs: &[Input]) -> Result<()> {
        let passed = now.saturating_sub(self.now);
        self.now = self.now.max(now);
        self.notice.take_if(|(_, end)| *end <= now);
        if let Err(error) = self.poll_progress() {
            if let Ok(files) = self.system_files.get_mut() {
                files.job = None;
                files.suspended = true;
            }
            log::warn!("Leaf system progress: {error:#}");
            self.tell("セーブできません");
        }
        if self.export.is_some() {
            self.poll_export(inputs.iter().any(|input| matches!(input, Input::Cancel)));
            return Ok(());
        }
        for input in inputs {
            self.input(*input)?;
            if self.export.is_some() {
                break;
            }
        }
        // It takes a quarter of a second to come and to go.
        let step = passed as f32 / 250.0;
        let far = self.bar_goal() - self.bar;
        self.bar += far.clamp(-step, step);
        if self.screen != Screen::Game {
            return Ok(());
        }
        let Some(engine) = &mut self.engine else {
            return Ok(());
        };
        engine.update(&self.game, passed)?;
        self.orders
            .extend(engine.take_requests().into_iter().map(Order::Play));
        if engine.ended() {
            return self.leave();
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

    /// Whether the bar belongs to the screen, and how much of it is to show.
    fn bar_goal(&self) -> f32 {
        let quiet = |engine: &Engine| engine.calendar().is_none();
        let there = match self.screen {
            Screen::Game => !self.text_off && self.engine.as_ref().is_some_and(quiet),
            Screen::Log(_) => true,
            _ => false,
        };
        match self.settings.bar {
            _ if !there => 0.0,
            1 => 1.0,
            3 => 0.0,
            _ if bar::covers(self.pointer) => 1.0,
            2 => 0.0,
            _ => 0.25,
        }
    }

    fn bar_look(&self, button: Button) -> Look {
        let replay = self.engine.as_ref().is_some_and(Engine::replay);
        let unread = self.settings.skip_unread;
        let can_skip = |engine: &Engine| engine.can_skip(unread);
        let (usable, on) = match button {
            Button::Save => (self.can_save(), false),
            Button::Load => (!replay, false),
            Button::Auto => (true, self.auto),
            Button::Skip => {
                let usable = self.engine.as_ref().is_some_and(can_skip);
                (usable, self.skips())
            }
            Button::Older => {
                let back = self.pages_back().0 + 1;
                (back < self.pages_back().1, false)
            }
            Button::Newer => (matches!(self.screen, Screen::Log(_)), false),
            _ => (true, false),
        };
        match (usable, on) {
            (false, _) => Look::Off,
            (_, true) => Look::On,
            _ if bar::hit(self.pointer) == Some(button) => Look::Pointed,
            _ => Look::Usual,
        }
    }

    /// The page that shows, counted back from the newest one, and how many there are.
    fn pages_back(&self) -> (usize, usize) {
        let at = match self.screen {
            Screen::Log(at) => at,
            _ => 0,
        };
        let engine = self.engine.as_ref();
        (at, engine.map_or(0, |engine| engine.pages().len()))
    }

    /// Shows a page that was there; the newest one is that of the story.
    fn look_back(&mut self, page: usize) -> Result<()> {
        match (self.screen, page) {
            (Screen::Log(_), 0) => self.close(),
            (Screen::Log(_), _) => {
                self.screen = Screen::Log(page);
                Ok(())
            }
            (_, 0) => Ok(()),
            _ => {
                self.open(Screen::Log(page));
                Ok(())
            }
        }
    }

    fn press(&mut self, button: Button, point: [f32; 2]) -> Result<()> {
        if self.bar_look(button) == Look::Off {
            return Ok(());
        }
        let (at, count) = self.pages_back();
        self.click(if matches!(button, Button::Older | Button::Newer) {
            TURN_PAGE
        } else {
            PICK
        });
        let newest = self.newest().unwrap_or(0) / PAGE_SLOTS;
        match button {
            Button::Track => self.look_back(bar::page(point, count))?,
            Button::Older => self.look_back(at + 1)?,
            Button::Newer => self.look_back(at.saturating_sub(1))?,
            Button::Save => self.open(Screen::Save(newest)),
            Button::Load => self.open(Screen::Load(self.load_page())),
            Button::Auto => {
                self.auto = !self.auto;
                self.set_pace();
            }
            Button::Skip => self.set_skip(!self.skips()),
            Button::Hide => {
                if matches!(self.screen, Screen::Log(_)) {
                    self.close()?;
                }
                self.text_off = true;
            }
            Button::Settings => self.open(Screen::Settings),
            Button::Light => {
                self.settings.light = bar::light(point);
                self.set_pace();
                self.save_system()?;
            }
        }
        Ok(())
    }

    /// Typing changes the name that is selected.
    fn type_name(&mut self, input: Input) {
        let Some(name) = self.typed.get_mut(self.selected) else {
            return;
        };
        match input {
            Input::Type(character) if name.chars().count() < NAME => name.extend(wide(character)),
            Input::Erase => drop(name.pop()),
            _ => {}
        }
    }

    fn input(&mut self, input: Input) -> Result<()> {
        if let Input::Point(point) | Input::Click(point) = input {
            self.pointer = point;
        }
        if matches!(input, Input::Type(_) | Input::Erase) {
            if self.screen == Screen::Names {
                self.type_name(input);
            }
            return Ok(());
        }
        if let Input::Click(point) = input
            && self.bar_goal() > 0.0
            && bar::covers(point)
        {
            return match bar::hit(point) {
                Some(button) => self.press(button, point),
                None => Ok(()),
            };
        }
        let entries = self.entries();
        let live = |entry: &Entry| entry.action != Action::Nothing;
        let hit = |point| {
            let found = entries.iter().position(|entry| inside(entry.rect, point));
            found.filter(|index| live(&entries[*index]))
        };
        let step = |from: usize, by: usize| {
            let count = entries.len();
            let mut ring = (1..=count).map(|i| (from + i * by) % count);
            ring.find(|index| live(&entries[*index])).unwrap_or(from)
        };
        let mut chosen = None;
        match input {
            Input::Point(point) => {
                if let Some(index) = hit(point).filter(|index| *index != self.selected) {
                    self.selected = index;
                    if self.screen != Screen::Game {
                        self.click(POINT);
                    }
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
                let index = self.selected.min(entries.len() - 1);
                chosen = Some(index).filter(|index| live(&entries[*index]));
                if chosen.is_none() {
                    return Ok(());
                }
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
                self.click(PICK);
                self.open(Screen::Menu);
            }
            (Screen::Game, Input::Up) => {
                if self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| !engine.pages().is_empty())
                {
                    self.open(Screen::Log(0));
                }
            }
            (Screen::Game, Input::Auto) => {
                self.auto = !self.auto;
                self.set_pace();
            }
            (Screen::Game, Input::HideText) => self.text_off = !self.text_off,
            (Screen::Game, Input::QuickSave) => self.try_save(0),
            (Screen::Game, Input::QuickLoad) => {
                if self.slots[0].is_some() {
                    self.try_load(0);
                }
            }
            (Screen::Game, Input::Confirm | Input::Click(_) | Input::Down) => {
                if self.skips() {
                    self.set_skip(false);
                } else if !std::mem::take(&mut self.text_off)
                    && let Some(engine) = &mut self.engine
                {
                    engine.go_on();
                }
            }
            (Screen::Log(at), Input::Up) => {
                let count = self
                    .engine
                    .as_ref()
                    .map_or(0, |engine| engine.pages().len());
                self.screen = Screen::Log((at + 1).min(count.saturating_sub(1)));
            }
            // The voice of the page that shows.
            (Screen::Log(at), Input::Confirm | Input::Click(_)) => {
                let pages = self
                    .engine
                    .iter()
                    .flat_map(|engine| engine.pages().iter().rev());
                let page = { pages }.nth(at);
                if let Some(voice) = page.and_then(|page| page.voices.first()).copied() {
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
            (Screen::View(card, version), Input::Confirm | Input::Click(_)) => {
                match self.versions(card).get(version + 1) {
                    Some(_) => self.screen = Screen::View(card, version + 1),
                    None => self.close()?,
                }
            }
            (_, Input::Cancel) => {
                self.click(LEAVE);
                self.close()?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Loads a slot. A slot that cannot be used changes nothing.
    fn try_load(&mut self, slot: usize) {
        if let Err(error) = self.load(slot) {
            log::warn!("Leaf save slot {slot}: {error:#}");
            self.tell("読み込めません");
        }
    }

    fn act(&mut self, action: Action) -> Result<()> {
        let sound = match action {
            Action::Start => BEGIN,
            Action::Back => LEAVE,
            Action::Visit(_) => VISIT,
            Action::Field(_) => FIELD,
            _ => PICK,
        };
        if !matches!(action, Action::Music(_) | Action::Choice(_)) {
            self.click(sound);
        }
        match action {
            Action::Start => {
                if self.typed.iter().any(String::is_empty) {
                    self.tell("名前を入れてください");
                    return Ok(());
                }
                self.names = join(self.typed.clone());
                self.save_system()?;
                self.start(None)?;
            }
            // From one name to the next, and then to the button that begins.
            Action::Name(index) => self.selected = index + 1,
            Action::UsualNames => self.typed = split(self.game.profile().default_names()),
            Action::Open(Screen::Names) => {
                self.typed = split(self.names.clone());
                self.open(Screen::Names);
                self.selected = self.typed.len();
            }
            Action::Open(screen) => self.open(screen),
            Action::Turn(screen) => {
                if let (Screen::Save(from), Screen::Save(to)) = (self.screen, screen)
                    && from / PAGES != to / PAGES
                {
                    self.selected = 0;
                }
                self.screen = screen;
            }
            Action::Back => self.close()?,
            Action::Title => self.leave()?,
            Action::Quit => {
                self.save_system()?;
                self.orders.push(Order::Quit);
            }
            Action::HideText => {
                self.close()?;
                self.text_off = true;
            }
            Action::Slot(slot) => match self.screen {
                Screen::Save(_) if slot >= SLOTS => {
                    if self.client_slot(slot - SLOTS).is_some() {
                        self.open(Screen::Ask(slot, true));
                        self.selected = 1; // Default to keeping the existing PC file.
                    } else {
                        self.begin_export(slot - SLOTS);
                    }
                }
                // Only what would be lost needs a question.
                Screen::Save(_) if self.slots[slot].is_none() => self.try_save(slot),
                Screen::Save(_) => self.open(Screen::Ask(slot, true)),
                _ => self.open(Screen::Ask(slot, false)),
            },
            Action::Do(slot, true) => {
                self.close()?;
                if let Some(number) = slot.checked_sub(SLOTS) {
                    self.begin_export(number);
                } else {
                    self.try_save(slot);
                }
            }
            Action::Do(slot, false) => {
                self.close()?;
                self.try_load(slot);
            }
            Action::Choice(index) => {
                if let Some(engine) = &mut self.engine {
                    engine.choose(index);
                }
                self.selected = 0;
            }
            Action::Visit(index) => {
                if let Some(engine) = &mut self.engine {
                    engine.visit(index);
                }
                self.selected = 0;
                self.map = map::View::default();
            }
            Action::Field(left) => {
                let spots = self.spots();
                self.map.turn(left, &spots, self.now);
                self.selected = 0;
            }
            Action::Setting(index) => self.set(index),
            Action::Music(piece) => {
                self.listening = Some(piece);
                self.orders.push(Order::Play(Request::Music {
                    piece,
                    volume: 255,
                    fade: 0,
                    looping: true,
                }));
            }
            Action::Replay(index) => {
                let script = self.replays[index].clone();
                self.start(Some(&script))?;
            }
            Action::Nothing => {}
        }
        Ok(())
    }

    fn try_save(&mut self, slot: usize) {
        if !self.can_save() {
            return;
        }
        match self.save(slot) {
            Ok(()) => self.tell("セーブしました"),
            Err(error) => {
                log::warn!("Leaf save slot {slot}: {error:#}");
                self.tell("セーブできません");
            }
        }
    }

    fn set(&mut self, index: usize) {
        let step = |value: u32, choices: &[u32]| {
            let at = choices.iter().position(|choice| *choice == value);
            choices[at.map_or(0, |at| (at + 1) % choices.len())]
        };
        let settings = &mut self.settings;
        match index {
            0 => settings.text = step(settings.text, &[2, 3, 0, 1]),
            1 => settings.effects = step(settings.effects, &[2, 4, 0, 1]),
            2 => settings.skip_unread = !settings.skip_unread,
            3 => settings.light = step(settings.light, &[4, 3, 2, 1, 0, 8, 7, 6, 5]),
            4 => settings.bar = step(settings.bar, &[0, 1, 2, 3]),
            _ => {
                let volume = &mut settings.volume[(index - 5).min(2)];
                *volume = volume.checked_sub(1).unwrap_or(10);
                self.orders.push(Order::Volumes);
            }
        }
        self.set_pace();
    }

    /// Where loading begins: at the newest save, or at those of the original while there is
    /// nothing else.
    fn load_page(&self) -> usize {
        match self.newest() {
            None if !self.originals.is_empty() => PAGES,
            newest => newest.unwrap_or(0) / PAGE_SLOTS,
        }
    }

    /// Pages of slots to load from.
    fn load_pages(&self) -> usize {
        PAGES + self.originals.len().div_ceil(PAGE_SLOTS)
    }

    /// The versions of a card that were seen.
    fn versions(&self, card: usize) -> Vec<&String> {
        let names = self.cards.get(card).into_iter().flatten();
        let seen = &self.progress().seen;
        names.filter(|name| seen.contains(*name)).collect()
    }

    /// Whether a scene was unlocked. Scripts call them by the tens of their names.
    fn unlocked(&self, name: &str) -> bool {
        let number = name.get(self.game.profile().replays.len()..);
        let number: Option<i32> = number.and_then(|number| number.parse().ok());
        number.is_some_and(|number| self.progress().replays.contains(&(number / 10)))
    }

    fn list(&self, top: f32, items: Vec<(String, Action)>) -> Vec<Entry> {
        let entry = |(row, (text, action)): (usize, (String, Action))| Entry {
            rect: [220.0, top + row as f32 * 44.0, 360.0, 38.0],
            art: None,
            text,
            action,
        };
        items.into_iter().enumerate().map(entry).collect()
    }

    fn way_back(&self, y: f32) -> Entry {
        Entry {
            rect: [306.0, y, 188.0, 32.0],
            art: Some(Art {
                name: "sys0111.tga",
                parts: [[0.0, 0.0], [188.0, 0.0]],
            }),
            text: "戻る".into(),
            action: Action::Back,
        }
    }

    /// Buttons for the page before and the page after.
    fn turns(&self, page: usize, count: usize, screen: impl Fn(usize) -> Screen) -> [Entry; 2] {
        let entry = |x: f32, row: f32, text: &str, page: usize| Entry {
            rect: [x, 72.0, 130.0, 32.0],
            art: Some(Art {
                name: "sys0203.tga",
                parts: [[0.0, row], [0.0, row + 64.0]],
            }),
            text: text.into(),
            action: Action::Turn(screen(page)),
        };
        [
            entry(190.0, 0.0, "＜", (page + count - 1) % count),
            entry(482.0, 32.0, "＞", (page + 1) % count),
        ]
    }

    fn title_button(&self, row: usize, image: usize, text: &str, action: Action) -> Entry {
        let top = image as f32 * 32.0;
        Entry {
            rect: [306.0, 385.0 + 40.0 * row as f32, 188.0, 32.0],
            art: Some(Art {
                name: "t0010.tga",
                parts: [[0.0, top], [188.0, top]],
            }),
            text: text.into(),
            action,
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let on_off = |on: bool| if on { "ON" } else { "OFF" };
        match self.screen {
            Screen::Title => {
                let page = self.load_page();
                let mut out = vec![
                    self.title_button(0, 0, "はじめから", Action::Open(Screen::Names)),
                    self.title_button(1, 1, "つづきから", Action::Open(Screen::Load(page))),
                    self.title_button(2, 2, "設定", Action::Open(Screen::Settings)),
                ];
                if self.progress().endings() > 0 {
                    out.push(self.title_button(3, 3, "おまけ", Action::Open(Screen::Extras)));
                }
                out.push(self.title_button(4, 4, "終了", Action::Quit));
                out
            }
            Screen::Names => {
                let names = ["姓", "姓の読み", "名", "名の読み", "あだ名", "あだ名の読み"];
                let items = names.iter().zip(&self.typed).enumerate();
                let items = items.map(|(index, (what, name))| {
                    let typing = index == self.selected && name.chars().count() < NAME;
                    let mark = if typing { "＿" } else { "" };
                    (format!("{what}  {name}{mark}"), Action::Name(index))
                });
                let mut out = self.list(130.0, items.collect());
                let entry = |[x, width]: [f32; 2], text: &str, action: Action| Entry {
                    rect: [x, 420.0, width, 38.0],
                    art: None,
                    text: text.into(),
                    action,
                };
                out.push(entry([220.0, 200.0], "この名前で始める", Action::Start));
                out.push(entry([440.0, 140.0], "元に戻す", Action::UsualNames));
                out.push(self.way_back(496.0));
                out
            }
            Screen::Extras => vec![
                self.title_button(0, 5, "アルバム", Action::Open(Screen::Album(0))),
                self.title_button(1, 6, "音楽", Action::Open(Screen::Music)),
                self.title_button(2, 7, "回想", Action::Open(Screen::Replays)),
                self.title_button(4, 9, "戻る", Action::Back),
            ],
            Screen::Game => self.game_entries(),
            Screen::Menu => {
                let newest = self.newest().unwrap_or(0) / PAGE_SLOTS;
                let save = match self.can_save() {
                    true => Action::Open(Screen::Save(newest)),
                    false => Action::Nothing,
                };
                let items = [
                    ("セーブ", save),
                    ("ロード", Action::Open(Screen::Load(self.load_page()))),
                    ("テキストを消す", Action::HideText),
                    ("設定", Action::Open(Screen::Settings)),
                ];
                let entry = |(index, (text, action)): (usize, (&str, Action))| {
                    let from = [400.0 * (index % 2) as f32, 246.0 * (index / 2) as f32];
                    Entry {
                        rect: [200.0, 112.0 + 88.0 * index as f32, 400.0, 82.0],
                        art: Some(Art {
                            name: "sys0110.tga",
                            parts: [from, [from[0], from[1] + 82.0]],
                        }),
                        text: text.into(),
                        action,
                    }
                };
                let mut out: Vec<_> = items.into_iter().enumerate().map(entry).collect();
                out.push(self.way_back(480.0));
                out.push(Entry {
                    rect: [306.0, 530.0, 188.0, 32.0],
                    art: None,
                    text: "タイトルへ".into(),
                    action: Action::Title,
                });
                out
            }
            Screen::Save(page) | Screen::Load(page) => {
                let save = matches!(self.screen, Screen::Save(_));
                let slots = self.visible_slots(page);
                let there = |slot: usize| slot >= SLOTS || self.slots[slot].is_some();
                let entry = |(index, slot): (usize, usize)| Entry {
                    rect: slot_rect(index),
                    art: Some(Art {
                        name: "",
                        parts: [[0.0; 2]; 2],
                    }),
                    text: String::new(),
                    action: match save || there(slot) {
                        true => Action::Slot(slot),
                        false => Action::Nothing,
                    },
                };
                let mut out: Vec<_> = slots.enumerate().map(entry).collect();
                if save {
                    let offset = page / PAGES * PAGES;
                    out.extend(self.turns(page % PAGES, PAGES, |p| Screen::Save(offset + p)));
                    out.push(Entry {
                        rect: [516., 496., 214., 32.],
                        art: None,
                        text: if offset == 0 {
                            "PC保存へ"
                        } else {
                            "JSON保存へ"
                        }
                        .into(),
                        action: Action::Turn(Screen::Save((page + PAGES) % (2 * PAGES))),
                    });
                } else {
                    out.extend(self.turns(page, self.load_pages(), Screen::Load));
                }
                out.push(self.way_back(496.0));
                out
            }
            Screen::Ask(slot, save) => {
                let entry = |x: f32, text: &str, action: Action| Entry {
                    rect: [x, 320.0, 130.0, 32.0],
                    art: None,
                    text: text.into(),
                    action,
                };
                vec![
                    entry(461.0, "はい", Action::Do(slot, save)),
                    entry(606.0, "いいえ", Action::Back),
                ]
            }
            Screen::Settings => {
                let settings = &self.settings;
                let text = ["一括", "速い", "普通", "遅い"][settings.text.min(3) as usize];
                let effects = match settings.effects {
                    0 => "カット",
                    1 => "速い",
                    4 => "遅い",
                    _ => "普通",
                };
                let bar = ["半透明", "常に表示", "隠す", "なし"][settings.bar.min(3) as usize];
                let [music, sound, voice] = settings.volume;
                let items = [
                    format!("文字速度  {text}"),
                    format!("画面効果  {effects}"),
                    format!("未読スキップ  {}", on_off(settings.skip_unread)),
                    format!("文章中の背景の明るさ  {}/8", settings.light),
                    format!("サイドバー  {bar}"),
                    format!("音楽の音量  {music}"),
                    format!("効果音の音量  {sound}"),
                    format!("音声の音量  {voice}"),
                ];
                let items = items.into_iter().enumerate();
                let items = items.map(|(index, text)| (text, Action::Setting(index)));
                let mut out = self.list(120.0, items.collect());
                out.push(self.way_back(496.0));
                out
            }
            Screen::Album(page) => {
                let cards = (page * GRID..self.cards.len()).take(GRID);
                let entry = |card: usize| Entry {
                    rect: grid(card % GRID),
                    art: Some(Art {
                        name: "",
                        parts: [[0.0; 2]; 2],
                    }),
                    text: String::new(),
                    action: match self.versions(card).is_empty() {
                        true => Action::Nothing,
                        false => Action::Open(Screen::View(card, 0)),
                    },
                };
                let mut out: Vec<_> = cards.map(entry).collect();
                let pages = self.cards.len().div_ceil(GRID).max(1);
                out.extend(self.turns(page, pages, Screen::Album));
                out.push(self.way_back(496.0));
                out
            }
            Screen::Music => {
                let heard = &self.progress().heard;
                let entry = |(index, piece): (usize, &i32)| {
                    let known = heard.contains(piece);
                    let playing = self.listening == Some(*piece);
                    Entry {
                        rect: [
                            20.0 + 192.0 * (index / 12) as f32,
                            84.0 + 33.0 * (index % 12) as f32,
                            184.0,
                            29.0,
                        ],
                        art: None,
                        text: match known {
                            true if playing => format!("♪ BGM {piece:03}"),
                            true => format!("BGM {piece:03}"),
                            false => "？？？".into(),
                        },
                        action: match known {
                            true => Action::Music(*piece),
                            false => Action::Nothing,
                        },
                    }
                };
                let pieces = self.pieces.iter().take(48).enumerate();
                let mut out: Vec<_> = pieces.map(entry).collect();
                out.push(self.way_back(496.0));
                out
            }
            Screen::Replays => {
                let replays = self.replays.iter().take(12).enumerate();
                let items = replays.map(|(index, name)| match self.unlocked(name) {
                    true => (format!("シーン {}", index + 1), Action::Replay(index)),
                    false => ("？？？".into(), Action::Nothing),
                });
                let mut out = self.list(60.0, items.collect());
                for (index, entry) in out.iter_mut().enumerate() {
                    entry.rect = grid(index);
                    entry.rect[3] = 60.0;
                }
                out.push(self.way_back(496.0));
                out
            }
            Screen::Log(_) | Screen::View(..) => Vec::new(),
        }
    }

    fn game_entries(&self) -> Vec<Entry> {
        let Some(engine) = &self.engine else {
            return Vec::new();
        };
        let choices = engine.choices();
        if !choices.is_empty() {
            let height = engine.page().map_or(0.0, |block| block.height);
            let below = PAGE[1] + height + CHOICE / 2.0;
            let last = HEIGHT - 10.0 - CHOICE * choices.len() as f32;
            let top = below.min(last);
            let entry = |(index, choice): (usize, &Choice)| Entry {
                rect: [32.0, top + CHOICE * index as f32, 736.0, CHOICE - 5.0],
                art: None,
                text: format!("{}．{}", full(index + 1), choice.text),
                action: Action::Choice(index),
            };
            return choices.iter().enumerate().map(entry).collect();
        }
        // The map opens once the clock has turned.
        if engine.clock().is_some() {
            return Vec::new();
        }
        if self.has_fields() && !engine.meetings().is_empty() {
            return self.field_entries(engine.meetings());
        }
        let entry = |(index, meeting): (usize, &Meeting)| Entry {
            rect: map_card(index),
            art: Some(Art {
                name: "",
                parts: [[0.0; 2]; 2],
            }),
            text: meeting_text(meeting),
            action: Action::Visit(index),
        };
        engine.meetings().iter().enumerate().map(entry).collect()
    }

    /// Whether it is known where people stand on the map.
    fn has_fields(&self) -> bool {
        !self.tables.places.is_empty()
    }

    fn spots(&self) -> Vec<(i32, [f32; 2])> {
        let engine = self.engine.as_ref();
        let meetings = engine.map_or(&[][..], |engine| engine.meetings());
        map::spots(&self.tables.places, meetings)
    }

    /// People on the field that shows, and the ways to others.
    fn field_entries(&self, meetings: &[Meeting]) -> Vec<Entry> {
        if self.map.turns(self.now) {
            return Vec::new();
        }
        let art = || {
            Some(Art {
                name: "",
                parts: [[0.0; 2]; 2],
            })
        };
        let spots = self.spots();
        let mut out = Vec::new();
        for (index, (meeting, (field, at))) in meetings.iter().zip(&spots).enumerate() {
            if *field == self.map.field {
                out.push(Entry {
                    rect: map::label(*at),
                    art: art(),
                    text: meeting_text(meeting),
                    action: Action::Visit(index),
                });
            }
        }
        if spots.iter().any(|(field, _)| *field != self.map.field) {
            for right in [false, true] {
                out.push(Entry {
                    rect: map::arrow(right),
                    art: Some(Art {
                        name: "map010.tga",
                        parts: [false, true].map(|pointed| map::arrow_part(right, pointed)),
                    }),
                    text: if right { "＞" } else { "＜" }.into(),
                    action: Action::Field(!right),
                });
            }
        }
        out
    }

    /// The small animations of the people on the map.
    fn meeting_picture(meeting: &Meeting) -> String {
        format!("mapc{:02}{}.ani", meeting.who, meeting.clothes)
    }

    fn animation(&self, name: &str) -> Option<Arc<Animation>> {
        let mut animations = self.animations.lock().expect("no panic with the lock");
        let load = || {
            let animation = self.game.animation("grp", name).ok().flatten();
            animation.map(Arc::new)
        };
        let known = animations.entry(name.to_owned());
        known.or_insert_with(load).clone()
    }

    /// A person on the map, as time goes by.
    fn person(&self, meeting: &Meeting) -> Option<Playing> {
        let animation = self.animation(&Self::meeting_picture(meeting))?;
        let mut playing = Playing::new((*animation).clone(), 0, 0, true);
        for _ in 0..self.now / 16 % 600 {
            playing.tick(60);
        }
        Some(playing)
    }

    fn hands(&self) -> Option<Arc<Animation>> {
        self.animation("clock99.ani")
    }

    /// The images of the current screen.
    fn wanted(&self) -> Vec<Asset> {
        let mut out = Vec::new();
        let grp = |name: &str| picture("grp", name.to_owned());
        if let Some(engine) = &self.engine {
            out.extend(engine.stage().wanted());
            out.extend([Asset::Flake, grp("sys0010.tga"), grp("sys0011.tga")]);
            if let Some(card) = engine.calendar() {
                out.push(grp(&format!("cal00{}.tga", card.date.month)));
                out.extend(["cal010.tga", "cal011.tga"].map(grp));
            }
            if engine.clock().is_some() {
                out.push(grp("clock98.tga"));
                let hands = self.hands();
                let images = hands.iter().flat_map(|hands| &hands.images);
                out.extend(images.map(|name| grp(name)));
            }
            if !engine.meetings().is_empty() {
                out.extend(["map000.tga", "map011.tga"].map(grp));
                if self.has_fields() {
                    self.map.wanted(engine.date(), &mut out);
                }
                for meeting in engine.meetings() {
                    let animation = self.animation(&Self::meeting_picture(meeting));
                    let images = animation.iter().flat_map(|animation| &animation.images);
                    out.extend(images.map(|name| grp(name)));
                }
            }
        }
        if self.bar > 0.0 {
            out.extend(bar::wanted());
        }
        let own = self.backdrop().into_iter().map(grp);
        out.extend(own);
        for art in self.entries().iter().filter_map(|entry| entry.art.as_ref()) {
            if !art.name.is_empty() {
                out.push(grp(art.name));
            }
        }
        match self.screen {
            Screen::Save(page) | Screen::Load(page) => {
                out.extend(["sys0201.tga", "sys0202.tga", "sys0210.tga"].map(grp));
                let slots = self.slots.iter().skip(page * PAGE_SLOTS).take(PAGE_SLOTS);
                for label in slots.flatten() {
                    match (&label.look, &label.back) {
                        (Some(look), _) => out.extend(look.0.wanted()),
                        (_, back) => out.extend(back.iter().map(crate::scene::asset)),
                    }
                }
                let originals = self
                    .visible_slots(page)
                    .filter_map(|slot| self.displayed_original(slot));
                out.extend(originals.map(|entry| Asset::Saved(entry.thumbnail)));
            }
            Screen::Album(page) => {
                out.push(grp("t1100.tga"));
                for card in (page * GRID..self.cards.len()).take(GRID) {
                    let first = self.versions(card).into_iter().next();
                    out.extend(first.map(|name| grp(&format!("t{name}.tga"))));
                }
            }
            Screen::View(card, version) => {
                let name = self.versions(card).into_iter().nth(version);
                out.extend(name.map(|name| grp(&format!("{name}.tga"))));
            }
            _ => {}
        }
        // One that is not in the archives would be looked for in every frame.
        out.retain(|asset| match asset {
            Asset::Picture { folder, name, .. } => {
                folder != "grp" || self.engine.is_some() || self.game.has(folder, name)
            }
            _ => true,
        });
        out
    }

    /// Images of a whole screen, from back to front.
    fn backdrop(&self) -> Vec<&'static str> {
        match self.screen {
            Screen::Title | Screen::Extras => vec!["t0000.tga", "t0001.tga"],
            Screen::Names => vec!["t0000.tga"],
            Screen::Menu | Screen::Settings => vec!["sys0100.tga"],
            Screen::Save(_) | Screen::Ask(_, true) => vec!["sys0200.tga"],
            Screen::Load(_) | Screen::Ask(_, false) => vec!["sys0300.tga"],
            Screen::Album(_) => vec!["t1000.tga"],
            Screen::Replays => vec!["t3000.tga"],
            _ => Vec::new(),
        }
    }

    /// Everything on the screen, from back to front.
    fn draw(&mut self, sizes: Sizes) -> Result<Vec<Layer>> {
        let mut out = Vec::new();
        let mut over = Vec::new();
        if let Some(engine) = &self.engine {
            let now = engine.now();
            let [below, above] = engine.stage().layers(now, sizes);
            (out, over) = (below, above);
        }
        match self.screen {
            Screen::Game => {
                if !self.text_off {
                    self.show_page(&mut out, sizes);
                }
                out.append(&mut over);
                self.show_day(&mut out, sizes);
            }
            Screen::Log(at) => self.show_past(at, &mut out),
            Screen::View(card, version) => {
                out = vec![Layer::fill(WHOLE, [0; 3], 1.0)];
                self.show_picture(card, version, &mut out, sizes);
            }
            _ => {
                match self.engine {
                    Some(_) => out.push(Layer::fill(WHOLE, NIGHT, 0.86)),
                    None => out = vec![Layer::fill(WHOLE, NIGHT, 1.0)],
                }
                for name in self.backdrop() {
                    out.extend(whole(name, sizes));
                }
            }
        }
        self.show_screen(&mut out, sizes);
        self.show_entries(&mut out, sizes);
        if self.bar > 0.0 && matches!(self.screen, Screen::Game | Screen::Log(_)) {
            let bar = Bar {
                look: &|button| self.bar_look(button),
                at: self.pages_back(),
                light: self.settings.light,
                opacity: self.bar,
            };
            out.extend(bar.layers(sizes));
        }
        self.show_marks(&mut out);
        Ok(out)
    }

    /// Text and notes, with their shadows.
    fn show_page(&self, out: &mut Vec<Layer>, sizes: Sizes) {
        let Some(engine) = &self.engine else {
            return;
        };
        let [dx, dy] = engine.stage().pose(engine.now(), true).offset;
        let mut glyphs = Vec::new();
        if let Some(block) = engine.page() {
            let at = [PAGE[0] + dx, PAGE[1] + dy];
            set(
                &block,
                at,
                true,
                None,
                &|placed| engine.opacity(placed),
                &mut glyphs,
            );
        }
        for note in engine.notes().filter(|note| !note.text.is_empty()) {
            let (block, units) = engine.note_block(note);
            // Parts of a note come one after the other.
            let before = |part: usize| -> f32 { block.parts[..part].iter().sum() };
            let there = |placed: &text::Placed| {
                let time = units - before(placed.part) - placed.time;
                (time / text::FADE).clamp(0.0, 1.0)
            };
            let Note { at, shadow, .. } = note;
            set(&block, *at, *shadow, None, &there, &mut glyphs);
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
        if let Some(([x, y], last)) = engine.mark().filter(|_| engine.choices().is_empty()) {
            let at = [PAGE[0] + x + dx, PAGE[1] + y + dy];
            let name = if last { "sys0011.tga" } else { "sys0010.tga" };
            let side = PAGE_FORMAT.size + 4.0;
            let frame = (engine.now() / 2 % 30) as f32;
            let asset = picture("grp", name.to_owned());
            match sizes(&asset) {
                Some([width, _]) if width >= side * 2.0 => {
                    let frames = (width / side).floor().max(1.0);
                    let part = [side * (frame % frames), 0.0, side, side];
                    let rect = [at[0] - 2.0, at[1] - 2.0, side, side];
                    out.push(Layer::new(rect, Paint::Image { asset, part }));
                }
                _ => {
                    let mut glyphs = Vec::new();
                    let sign = if last { "▼" } else { "▽" };
                    let color = if frame < 15.0 { WHITE } else { GREY };
                    write(sign, at, PAGE_FORMAT.size * 0.8, color, &mut glyphs);
                    out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
                }
            }
        }
    }

    fn show_past(&self, at: usize, out: &mut Vec<Layer>) {
        let Some(engine) = &self.engine else {
            return;
        };
        out.push(Layer::fill(WHOLE, [0; 3], 0.5));
        let mut glyphs = Vec::new();
        let count = engine.pages().len();
        if let Some(page) = count
            .checked_sub(at + 1)
            .and_then(|at| engine.pages().get(at))
        {
            let block = text::block(&text::parse(&page.text), &PAGE_FORMAT, 1.0);
            set(&block, PAGE, true, Some(PAST), &|_| 1.0, &mut glyphs);
            let voice = if page.voices.is_empty() { "" } else { "♪" };
            write(voice, [764.0, 50.0], 24.0, ACTIVE, &mut glyphs);
        }
        let place = format!("{}/{count}", count - at.min(count));
        let x = WIDTH - 12.0 - text_width(&place, 16.0);
        write(&place, [x, 578.0], 16.0, DIM, &mut glyphs);
        out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
    }

    /// Calendar, clock and map.
    fn show_day(&self, out: &mut Vec<Layer>, sizes: Sizes) {
        let Some(engine) = &self.engine else {
            return;
        };
        let now = engine.now();
        if !engine.meetings().is_empty() && engine.clock().is_none() {
            match self.has_fields() {
                true => self.show_fields(engine, out, sizes),
                false => self.show_map(engine.meetings(), out, sizes),
            }
        }
        if let Some(clock) = engine.clock() {
            self.show_clock(clock, now, out, sizes);
        }
        if let Some(card) = engine.calendar() {
            show_calendar(card, now, out, sizes);
        }
    }

    fn show_clock(&self, clock: &Clock, now: u64, out: &mut Vec<Layer>, sizes: Sizes) {
        let (minutes, opacity) = clock.look(now);
        let first = out.len();
        out.push(Layer::fill(WHOLE, [0; 3], 0.4));
        let face = picture("grp", "clock98.tga".to_owned());
        let there = sizes(&face);
        if let Some([width, height]) = there {
            out.push(image(face, [0.0, 0.0, width, height], [0.0, 0.0]));
        }
        // One sprite for every six minutes of the hour hand, and then the minute hand's.
        let hands = [
            minutes / 60 % 12 * 10 + minutes % 60 / 6,
            120 + minutes % 60 * 2,
        ];
        let hands = hands.map(|number| self.hand(number as usize, sizes));
        let drawn = there.is_some() && hands.iter().all(|hand| !hand.is_empty());
        out.extend(hands.into_iter().flatten());
        if !drawn {
            let text = format!("{:02}:{:02}", minutes / 60, minutes % 60);
            let mut glyphs = Vec::new();
            let x = (WIDTH - text_width(&text, 72.0)) / 2.0;
            write(&text, [x, 260.0], 72.0, WHITE, &mut glyphs);
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
        for layer in &mut out[first..] {
            layer.opacity *= opacity;
        }
    }

    fn hand(&self, number: usize, sizes: Sizes) -> Vec<Layer> {
        let Some(hands) = self.hands().filter(|hands| number < hands.sprites.len()) else {
            return Vec::new();
        };
        let playing = Playing::new((*hands).clone(), number, 1, true);
        chips(&playing, [WIDTH / 2.0, HEIGHT / 2.0], sizes)
    }

    fn show_map(&self, meetings: &[Meeting], out: &mut Vec<Layer>, sizes: Sizes) {
        out.push(Layer::fill(WHOLE, NIGHT, 1.0));
        out.extend(whole("map000.tga", sizes));
        for (index, meeting) in meetings.iter().enumerate() {
            let [x, y, w, h] = map_card(index);
            let chosen = index == self.selected;
            let light = if chosen { 0.45 } else { 0.2 };
            out.push(Layer::fill([x, y, w, h], [255; 3], light));
            let label = picture("grp", "map011.tga".to_owned());
            if sizes(&label).is_some() {
                let part = [0.0, 118.0 * meeting.place as f32, 130.0, 118.0];
                out.push(image(label, part, [x + 40.0, y + 6.0]));
            }
            if let Some(playing) = self.person(meeting) {
                out.extend(chips(&playing, [x + 40.0, y + h - 10.0], sizes));
            }
        }
    }

    fn show_fields(&self, engine: &Engine, out: &mut Vec<Layer>, sizes: Sizes) {
        out.extend(self.map.layers(engine.date(), self.now, sizes));
        if self.map.turns(self.now) {
            return;
        }
        let entries = self.entries();
        let chosen = entries.get(self.selected).map(|entry| entry.action);
        let spots = self.spots();
        for (index, (meeting, (field, at))) in engine.meetings().iter().zip(spots).enumerate() {
            if field != self.map.field {
                continue;
            }
            let label = picture("grp", "map011.tga".to_owned());
            let pointed = chosen == Some(Action::Visit(index));
            let [x, y, w, h] = map::label(at);
            if sizes(&label).is_some() {
                let column = if pointed { w } else { 0.0 };
                let part = [column, h * meeting.place as f32, w, h];
                out.push(image(label, part, [x, y]));
            } else {
                let light = if pointed { 0.45 } else { 0.2 };
                out.push(Layer::fill([x, y, w, h], [255; 3], light));
            }
            if let Some(playing) = self.person(meeting) {
                out.extend(chips(&playing, at, sizes));
            }
        }
    }

    fn show_picture(&self, card: usize, version: usize, out: &mut Vec<Layer>, sizes: Sizes) {
        let Some(name) = self.versions(card).into_iter().nth(version) else {
            return;
        };
        let asset = picture("grp", format!("{name}.tga"));
        if let Some([width, height]) = sizes(&asset) {
            // As large as fits.
            let scale = (WIDTH / width).min(HEIGHT / height);
            let (w, h) = (width * scale, height * scale);
            let rect = [(WIDTH - w) / 2.0, (HEIGHT - h) / 2.0, w, h];
            let part = [0.0, 0.0, width, height];
            out.push(Layer::new(rect, Paint::Image { asset, part }));
        }
    }

    /// What a screen shows apart from its buttons.
    fn show_screen(&self, out: &mut Vec<Layer>, sizes: Sizes) {
        let mut glyphs = Vec::new();
        match self.screen {
            Screen::Title | Screen::Extras => {
                if whole("t0001.tga", sizes)
                    .or(whole("t0000.tga", sizes))
                    .is_none()
                {
                    let title = self.game.profile().name;
                    let x = (WIDTH - text_width(title, 64.0)) / 2.0;
                    write(title, [x, 150.0], 64.0, WHITE, &mut glyphs);
                }
            }
            Screen::Names => {
                write("名前", [220.0, 84.0], 30.0, WHITE, &mut glyphs);
                let text = "全角６文字まで。そのままでも始められます。";
                write(text, [220.0, 384.0 + 10.0], 16.0, DIM, &mut glyphs);
            }
            Screen::Menu => {
                if let Some(engine) = &self.engine {
                    let Date { month, day } = engine.date();
                    let text = format!("{month}月{day}日");
                    write(&text, [138.0, 12.0], 24.0, WHITE, &mut glyphs);
                }
            }
            Screen::Save(page) | Screen::Load(page) => {
                self.show_slots(page, out, sizes, &mut glyphs);
                let pages = match self.screen {
                    Screen::Load(_) => self.load_pages(),
                    _ => PAGES,
                };
                let place = if self.pc_page() {
                    format!("PC{:02}/{pages:02}", page + 1 - PAGES)
                } else {
                    format!("{:02}/{pages:02}", page + 1)
                };
                write(&place, [364.0, 78.0], 22.0, WHITE, &mut glyphs);
            }
            Screen::Ask(slot, save) => {
                out.push(Layer::fill([0.0, 246.0, WIDTH, 120.0], NIGHT, 0.92));
                let what = if save {
                    "上書きしますか？"
                } else {
                    "ロードしますか？"
                };
                let text = match slot.checked_sub(SLOTS) {
                    Some(slot) if save => format!("PC{:02}  {what}", slot + 1),
                    Some(slot) => format!("{}  {what}", self.originals[slot].label()),
                    None => format!("{:02}  {what}", slot + 1),
                };
                write(&text, [90.0, 290.0], 26.0, WHITE, &mut glyphs);
            }
            Screen::Album(page) => {
                for card in (page * GRID..self.cards.len()).take(GRID) {
                    let rect = grid(card % GRID);
                    let first = self.versions(card).into_iter().next();
                    let name = first.map_or("t1100.tga".to_owned(), |name| format!("t{name}.tga"));
                    let asset = picture("grp", name);
                    match sizes(&asset) {
                        Some([width, height]) => {
                            let part = [0.0, 0.0, width, height];
                            out.push(Layer::new(rect, Paint::Image { asset, part }));
                        }
                        None => {
                            out.push(Layer::fill(rect, [60, 70, 90], 0.9));
                            let text = if first.is_some() { "○" } else { "？" };
                            write(
                                text,
                                [rect[0] + 66.0, rect[1] + 46.0],
                                28.0,
                                DIM,
                                &mut glyphs,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
    }

    fn show_slots(&self, page: usize, out: &mut Vec<Layer>, sizes: Sizes, glyphs: &mut Vec<Glyph>) {
        let newest = self.newest();
        for (index, slot) in self.visible_slots(page).enumerate() {
            let original = self.displayed_original(slot);
            let own = self.slots.get(slot).and_then(Option::as_ref);
            // Date, line and number.
            let (label, number) = match original {
                Some(entry) => (Some((entry.head.date, &entry.head.line)), entry.label()),
                None if self.pc_page() => (None, format!("PC{:02}", slot + 1 - SLOTS)),
                None => {
                    let label = own.map(|label| (label.date, &label.line));
                    (label, format!("{:02}", slot + 1))
                }
            };
            let rect = slot_rect(index);
            let [x, y, w, h] = rect;
            let chosen = index == self.selected;
            let name = if chosen { "sys0202.tga" } else { "sys0201.tga" };
            let panel = picture("grp", name.to_owned());
            let framed = sizes(&panel).is_some();
            if framed {
                out.push(image(panel, [0.0, 0.0, w, h], [x, y]));
            } else {
                let color = if chosen { [52, 66, 92] } else { [28, 37, 54] };
                out.push(Layer::fill(rect, color, 0.9));
            }
            let color = if framed { INK } else { WHITE };
            write(&number, [x + 100.0, y + 8.0], 20.0, color, glyphs);
            let Some((Date { month, day }, line)) = label else {
                continue;
            };
            let small = [x + 16.0, y + 6.0, 80.0, 60.0];
            let look = own.and_then(|label| label.look.as_ref());
            if let Some((stage, now)) = look.map(|look| &**look) {
                let layers = stage.layers(*now, sizes).concat();
                out.push(Layer::new(small, Paint::Scene(layers)));
            } else {
                let back = own.and_then(|label| label.back.as_ref());
                let asset = original.map(|entry| Asset::Saved(entry.thumbnail));
                let asset = asset.or_else(|| back.map(crate::scene::asset));
                if let Some(asset) = asset
                    && let Some([width, height]) = sizes(&asset)
                {
                    let part = [0.0, 0.0, width, height];
                    out.push(Layer::new(small, Paint::Image { asset, part }));
                }
            }
            write(
                &format!("{month}月{day}日"),
                [x + 154.0, y + 8.0],
                20.0,
                color,
                glyphs,
            );
            write(line, [x + 104.0, y + 40.0], 19.0, color, glyphs);
            if newest == Some(slot) {
                let mark = picture("grp", "sys0210.tga".to_owned());
                match sizes(&mark) {
                    Some([width, height]) => {
                        let at = [x + w - width - 4.0, y + 4.0];
                        out.push(image(mark, [0.0, 0.0, width, height], at));
                    }
                    None => {
                        write("NEW", [x + w - 40.0, y + 8.0], 18.0, ACTIVE, glyphs);
                    }
                }
            }
        }
    }

    fn show_entries(&self, out: &mut Vec<Layer>, sizes: Sizes) {
        let mut glyphs = Vec::new();
        for (index, entry) in self.entries().iter().enumerate() {
            let usable = entry.action != Action::Nothing;
            let chosen = index == self.selected && usable;
            let [x, y, w, h] = entry.rect;
            if let Some(art) = &entry.art {
                // Without a name the screen has drawn it.
                let framed = matches!(self.screen, Screen::Album(_));
                if art.name.is_empty() {
                    if chosen && framed {
                        out.push(Layer::fill(entry.rect, [255; 3], 0.2));
                    }
                    let label = picture("grp", "map011.tga".to_owned());
                    if self.screen == Screen::Game && sizes(&label).is_none() {
                        write(&entry.text, [x + 12.0, y + 60.0], 24.0, WHITE, &mut glyphs);
                    }
                    continue;
                }
                let asset = picture("grp", art.name.to_owned());
                if sizes(&asset).is_some() {
                    let [left, top] = art.parts[usize::from(chosen)];
                    let mut layer = image(asset, [left, top, w, h], [x, y]);
                    if !usable {
                        layer.filter.multiply = [0.5; 3];
                    }
                    out.push(layer);
                    continue;
                }
            }
            let choice = matches!(entry.action, Action::Choice(_));
            let color = match entry.action {
                Action::Nothing => DIM,
                _ if choice && !chosen => GREY,
                _ if choice => WHITE,
                _ if chosen => ACTIVE,
                _ => WHITE,
            };
            if choice {
                let size = PAGE_FORMAT
                    .size
                    .min(PAGE_FORMAT.size * w / text_width(&entry.text, 34.0));
                write(
                    &entry.text,
                    [x + 2.0, y + 6.0],
                    size,
                    [0, 0, 0, 255],
                    &mut glyphs,
                );
                write(&entry.text, [x, y + 4.0], size, color, &mut glyphs);
                continue;
            }
            let back = if chosen { [52, 66, 92] } else { [28, 37, 54] };
            out.push(Layer::fill(
                entry.rect,
                back,
                if chosen { 0.95 } else { 0.7 },
            ));
            let size = 22f32.min(h * 0.65);
            let left = x + (w - text_width(&entry.text, size)) / 2.0;
            write(
                &entry.text,
                [left, y + (h - size) / 2.0],
                size,
                color,
                &mut glyphs,
            );
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
    }

    fn show_marks(&self, out: &mut Vec<Layer>) {
        let mut glyphs = Vec::new();
        if self.screen == Screen::Game && !self.text_off {
            let mark = match (self.skips(), self.auto) {
                (true, _) => "SKIP",
                (_, true) => "AUTO",
                _ => "",
            };
            write(mark, [740.0, 10.0], 18.0, ACTIVE, &mut glyphs);
        }
        let notice = if self.export.is_some() {
            Some("PCセーブ中…  Esc で中止")
        } else {
            self.notice.as_ref().map(|(text, _)| text.as_str())
        };
        if let Some(text) = notice {
            let x = (WIDTH - text_width(text, 22.0)) / 2.0;
            let rect = [x - 20.0, 10.0, WIDTH - 2.0 * x + 40.0, 38.0];
            out.push(Layer::fill(rect, NIGHT, 0.85));
            write(text, [x, 18.0], 22.0, WHITE, &mut glyphs);
        }
        if !glyphs.is_empty() {
            out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
        }
    }
}

/// Whom to meet, without the images.
fn meeting_text(meeting: &Meeting) -> String {
    match meeting.who {
        0 => "帰宅".into(),
        who => format!("{}：{who}", meeting.place),
    }
}

/// A card of the map: the label of the place, and who is there.
fn map_card(index: usize) -> [f32; 4] {
    let (column, row) = ((index % 4) as f32, (index / 4) as f32);
    [40.0 + 182.0 * column, 90.0 + 142.0 * row, 174.0, 134.0]
}

fn full(number: usize) -> char {
    char::from_u32('０' as u32 + (number % 10) as u32).unwrap_or('？')
}

/// A part of an image in its own size.
fn image(asset: Asset, part: [f32; 4], [x, y]: [f32; 2]) -> Layer {
    Layer::new([x, y, part[2], part[3]], Paint::Image { asset, part })
}

fn whole(name: &str, sizes: Sizes) -> Option<Layer> {
    let asset = picture("grp", name.to_owned());
    let [width, height] = sizes(&asset)?;
    let part = [0.0, 0.0, width, height];
    Some(Layer::new(WHOLE, Paint::Image { asset, part }))
}

/// What an animation shows, around a point.
fn chips(playing: &Playing, [x, y]: [f32; 2], sizes: Sizes) -> Vec<Layer> {
    let parts = playing.chip().map_or(&[][..], |chip| &chip.parts);
    let show = |part: &crate::animation::Part| {
        let name = playing.animation.images.get(part.image)?;
        let asset = picture("grp", name.clone());
        sizes(&asset)?;
        let [w, h] = part.size.map(f32::from);
        let from = [part.from[0].into(), part.from[1].into(), w, h];
        let at = [x + f32::from(part.at[0]), y + f32::from(part.at[1])];
        let mut layer = image(asset, from, at);
        layer.mirror = part.mirror;
        Some(layer)
    };
    parts.iter().filter_map(show).collect()
}

/// Text of the game at a place, with a shadow if wanted.
fn set(
    block: &Block,
    [x, y]: [f32; 2],
    shadow: bool,
    color: Option<[u8; 4]>,
    opacity: &dyn Fn(&text::Placed) -> f32,
    out: &mut Vec<Glyph>,
) {
    for dark in [true, false] {
        if dark && !shadow {
            continue;
        }
        for placed in &block.placed {
            let there = opacity(placed);
            if there <= 0.0 || placed.character == ' ' || placed.character == '　' {
                continue;
            }
            let [red, green, blue] = match (dark, color) {
                (true, _) => [0; 3],
                (_, Some([red, green, blue, _])) => [red, green, blue],
                _ => text::color(placed.color),
            };
            let far = if dark { 2.0 } else { 0.0 };
            out.push(Glyph {
                character: placed.character,
                at: [x + placed.at[0] + far, y + placed.at[1] + far],
                size: placed.size,
                width: text::width(placed.character, placed.size),
                color: [red, green, blue, (there * 255.0) as u8],
            });
        }
    }
}

fn show_calendar(card: &Card, now: u64, out: &mut Vec<Layer>, sizes: Sizes) {
    let since = |start: u64| (now.saturating_sub(start) as f32 / TURN as f32).min(1.0);
    let opacity = since(card.start);
    let gone = card.closing.map_or(0.0, |closing| match now < closing {
        true => 0.0,
        false => since(closing),
    });
    let Date { month, day } = card.date;
    let weekday = card.date.weekday();
    let special = card.date.special();
    let first = out.len();
    out.push(Layer::fill(WHOLE, NIGHT, 1.0));
    if let Some(page) = whole(&format!("cal00{month}.tga"), sizes) {
        out.push(page);
        let red = weekday == 0 || matches!(special, Special::Named(_, true));
        let column = if red { 2 } else { i32::from(weekday == 6) };
        let name = match special {
            Special::Named(row, _) => [row / 3, row % 3],
            Special::None => [0, 3],
        };
        let parts = [
            (
                "cal011.tga",
                [column * 248, (day - 1) * 144, 248, 144],
                [256, 240],
            ),
            ("cal010.tga", [0, weekday * 32, 168, 32], [88, 352]),
            ("cal010.tga", [168, weekday * 34, 34, 34], [504, 347]),
            (
                "cal010.tga",
                [202 + name[0] * 164, name[1] * 50, 164, 50],
                [538, 331],
            ),
        ];
        for (name, part, at) in parts {
            let asset = picture("grp", name.to_owned());
            if sizes(&asset).is_some() {
                let part = part.map(|value| value as f32);
                out.push(image(asset, part, at.map(|value| value as f32)));
            }
        }
    } else {
        let days = ["日", "月", "火", "水", "木", "金", "土"];
        let text = format!("{month}月{day}日（{}）", days[weekday as usize]);
        let mut glyphs = Vec::new();
        let x = (WIDTH - text_width(&text, 56.0)) / 2.0;
        write(&text, [x, 270.0], 56.0, WHITE, &mut glyphs);
        out.push(Layer::new(WHOLE, Paint::Text(glyphs)));
    }
    for layer in &mut out[first..] {
        layer.opacity *= opacity;
    }
    if gone > 0.0 {
        out.push(Layer::fill(WHOLE, [0; 3], gone));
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
        if std::mem::take(&mut self.intro) {
            return;
        }
        if let Some(engine) = &mut self.engine {
            engine.movie_done();
        }
    }

    fn hear(&mut self, playing: Sounding) {
        if let Some(engine) = &mut self.engine {
            engine.music_on = playing.music;
            engine.voices = playing.voices;
            engine.sounds = playing.sounds;
            engine.films = playing.movies;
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

    fn prepare_slot(&mut self, sizes: Sizes, capture: crate::host::CaptureSlot) {
        self.capture_export(sizes, capture);
    }

    fn image(&self, asset: &Asset) -> Result<Option<Image>> {
        if let Asset::Saved(slot) = asset {
            let entry = self.originals.iter().find(|e| e.thumbnail == *slot);
            return Ok(entry.map(|e| e.head.picture.clone()));
        }
        self.game.image(asset)
    }

    fn music(&self, piece: i32) -> Found {
        (format!("music {piece}"), self.game.music(piece))
    }

    fn sound(&self, sound: i32) -> Found {
        (format!("sound {sound}"), self.game.sound(sound))
    }

    fn voice(&self, voice: Voice) -> Found {
        let name = format!("voice {}", Game::voice_name(voice));
        (name, self.game.voice(voice))
    }

    fn movie(&self, name: &str) -> Option<String> {
        self.game.movie(name).map(str::to_owned)
    }

    fn typing(&self) -> Option<[f32; 4]> {
        let names = self.screen == Screen::Names && self.selected < self.typed.len();
        names.then(|| self.entries()[self.selected].rect)
    }

    fn problems(&self) -> Vec<String> {
        let engine = self.engine.iter();
        let problems = engine.flat_map(|engine| &engine.problems);
        problems.cloned().collect()
    }

    fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "profile": self.game.profile().name,
            "saving_pc": self.export.as_ref().map(|export| export.slot + 1),
            "position": self.engine.as_ref().map(Engine::position),
        })
    }
}
