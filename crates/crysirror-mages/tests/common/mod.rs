// SPDX-License-Identifier: MPL-2.0
//! A small made-up game: scripts written with [`Script`], plain pictures, and a host
//! that keeps what it was given.
#![allow(dead_code)]

use anyhow::{Context, Result};
use crysirror_core::{service::MemoryAssetReader, state::ClientId};
use crysirror_image::ImageSurface;
use crysirror_mages::{
    archive::{ARCHIVES, Archives, Folder, Reader},
    engine::{Engine, component},
    files::{Mount, Store},
    geometry::vec2,
    host::{Host, MovieState, Playback, Session, Sound},
    input::Buttons,
    mo6tw::sheet,
    save::Time,
    vars::*,
    vm::{field, state},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

/// Writes a compiled script.
#[derive(Default)]
pub struct Script {
    code: Vec<u8>,
    labels: Vec<Option<usize>>,
    strings: Vec<Vec<u8>>,
}

/// An operand.
#[derive(Clone, Copy)]
pub enum Op {
    /// A byte.
    B(u8),
    /// A word: a label's or a string's number.
    S(u16),
    /// A number as an expression.
    E(i32),
    /// The value of a shared word.
    W(usize),
}
pub use Op::{B, E, S, W};

fn number(out: &mut Vec<u8>, value: i32) {
    match value {
        -16..16 => out.push(0x80 | value as u8 & 0x1F),
        -4096..4096 => out.extend([0xA0 | (value >> 8) as u8 & 0x1F, value as u8]),
        _ => {
            out.push(0xE0);
            out.extend(value.to_le_bytes());
        }
    }
    out.push(0);
}

impl Script {
    pub fn label(&mut self) -> u16 {
        self.labels.push(None);
        self.labels.len() as u16 - 1
    }

    /// Puts a label here.
    pub fn bind(&mut self, label: u16) {
        self.labels[usize::from(label)] = Some(self.code.len());
    }

    pub fn string(&mut self, bytes: impl AsRef<[u8]>) -> u16 {
        self.strings.push(bytes.as_ref().to_vec());
        self.strings.len() as u16 - 1
    }

    pub fn put(&mut self, group: u8, code: u8, operands: &[Op]) {
        self.code.extend([group, code]);
        for operand in operands {
            match *operand {
                B(value) => self.code.push(value),
                S(value) => self.code.extend(value.to_le_bytes()),
                E(value) => {
                    number(&mut self.code, value);
                    self.code.push(0);
                }
                W(index) => {
                    self.code.extend([0x28, 10]);
                    number(&mut self.code, index as i32);
                    self.code.push(0);
                }
            }
        }
    }

    fn assign(&mut self, place: u8, index: usize, value: i32) {
        self.code.extend([0xFE, place, 10]);
        number(&mut self.code, index as i32);
        self.code.extend([0x14, 1]);
        number(&mut self.code, value);
        self.code.push(0);
    }

    /// Sets a shared word.
    pub fn set(&mut self, index: usize, value: i32) {
        self.assign(0x28, index, value);
    }

    /// Copies a field of the running thread into a shared word.
    pub fn keep(&mut self, index: usize, field: usize) {
        self.code.extend([0xFE, 0x28, 10]);
        number(&mut self.code, index as i32);
        self.code.extend([0x14, 1, 0x2D, 10]);
        number(&mut self.code, field as i32);
        self.code.push(0);
    }

    /// Sets a field of the running thread.
    pub fn field(&mut self, index: usize, value: i32) {
        self.assign(0x2D, index, value);
    }

    pub fn words(&mut self, words: &[u16]) {
        self.code
            .extend(words.iter().flat_map(|word| word.to_le_bytes()));
    }

    pub fn build(self) -> Vec<u8> {
        let start = 12 + 4 * self.labels.len();
        let strings = start + self.code.len();
        let texts = strings + 4 * self.strings.len();
        let mut out = b"SC3\0".to_vec();
        out.extend((strings as u32).to_le_bytes());
        out.extend((texts as u32).to_le_bytes());
        for label in self.labels {
            let at = start + label.expect("every label is bound");
            out.extend((at as u32).to_le_bytes());
        }
        out.extend(self.code);
        let mut at = texts;
        for string in &self.strings {
            out.extend((at as u32).to_le_bytes());
            at += string.len();
        }
        out.extend(self.strings.concat());
        out
    }
}

/// Latin text in the font's numbers, without an end mark.
pub fn text(words: &str) -> Vec<u8> {
    words
        .chars()
        .flat_map(|character| match character {
            ' ' => [0x80, 0],
            _ => (0x8000 | crysirror_mages::mo6tw::code(character)).to_be_bytes(),
        })
        .collect()
}

/// A picture of one color in the consoles' plain format.
pub fn picture(width: u16, height: u16, [r, g, b, a]: [u8; 4]) -> Vec<u8> {
    let mut out = [width.to_le_bytes(), height.to_le_bytes()].concat();
    out.extend(32u32.to_le_bytes());
    out.extend([a, r, g, b].repeat(usize::from(width) * usize::from(height)));
    out
}

/// A repeating ADX sound of version 4 with one channel, whose first sample is 100.
pub fn sound() -> Vec<u8> {
    let mut out = vec![0x80, 0, 0, 0x3C, 3, 18, 4, 1];
    out.extend(22050u32.to_be_bytes());
    out.extend(64u32.to_be_bytes());
    // The filter, version and flags, the history, and a repetition from 32 to 64.
    out.extend([0x01, 0xF4, 4, 0, 0, 0, 0, 0]);
    out.extend([0; 8]);
    for word in [0u32, 1, 32, 0, 64, 0, 0] {
        out.extend(word.to_be_bytes());
    }
    out.resize(0x40, 0);
    for _ in 0..2 {
        out.extend([0, 99, 0x10]);
        out.extend([0; 15]);
    }
    out
}

type Shared<T> = Arc<Mutex<HashMap<String, T>>>;

/// Loose files, listed in one `.cls` for each archive.
#[derive(Clone, Default)]
pub struct Game {
    pub files: BTreeMap<(Mount, u32), Vec<u8>>,
    pub saved: Shared<Vec<u8>>,
}

impl Game {
    pub fn start(&self) -> Result<Session> {
        let archives = Archives::open(Box::new(self.clone()), ClientId(1))?;
        let store = Box::new(Saved(self.saved.clone()));
        let engine = Engine::new(Box::new(Arc::new(archives)), store, 7)?;
        Ok(Session::new(engine, 100))
    }
}

impl Folder for Game {
    fn names(&self) -> Result<Vec<String>> {
        Ok(ARCHIVES.map(|(_, stem)| format!("{stem}.cls")).into())
    }

    fn open(&self, path: &str) -> Result<Reader> {
        let mount = |stem: &str| {
            let archive = ARCHIVES.iter().find(|(_, other)| *other == stem);
            archive.map(|(mount, _)| *mount).context("archive")
        };
        let data = match path.split_once('/') {
            Some((stem, name)) => self
                .files
                .get(&(mount(stem)?, name.parse()?))
                .context("file")?
                .clone(),
            None => {
                let mount = mount(path.strip_suffix(".cls").context("list")?)?;
                let files = self.files.keys().filter(|(other, _)| *other == mount);
                let count = files.map(|(_, id)| id + 1).max().unwrap_or(0);
                (0..count)
                    .map(|id| format!("{id}\r\n"))
                    .collect::<String>()
                    .into()
            }
        };
        Ok(Arc::new(MemoryAssetReader(data.into())))
    }
}

struct Saved(Shared<Vec<u8>>);

impl Store for Saved {
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn save(&mut self, name: &str, data: &[u8]) -> Result<()> {
        self.0.lock().unwrap().insert(name.into(), data.into());
        Ok(())
    }
}

/// Runs one frame for each step.
#[derive(Default)]
pub struct Screen {
    pub frames: u64,
    pub layers: BTreeMap<u64, Value>,
    pub images: HashMap<String, ImageSurface>,
    /// Channels that play until they are stopped or ended by a test.
    pub playing: BTreeMap<usize, Playback>,
    pub movies: BTreeMap<usize, u32>,
    pub paused: BTreeMap<usize, bool>,
}

impl Host for Screen {
    fn now_ms(&self) -> u64 {
        self.frames * 1000 / 60 + 1
    }

    fn time(&mut self) -> Result<Option<Time>> {
        Ok(Some([2026, 12, 25, 10, 30, 0, 5]))
    }

    fn upload(&mut self, slot: u32, image: &ImageSurface) -> Result<String> {
        let path = format!("image/{slot}");
        self.images.insert(path.clone(), image.clone());
        Ok(path)
    }

    fn release(&mut self, path: &str) -> Result<()> {
        self.images.remove(path).map(|_| ()).context("image")
    }

    fn submit(&mut self, operations: Value) -> Result<()> {
        for operation in operations["layers"].as_array().context("layers")? {
            let layer = &operation["layer"];
            if operation["op"].as_str() == Some("put") {
                let id = layer["id"].as_u64().context("id")?;
                self.layers.insert(id, layer.clone());
            } else {
                let id = operation["id"].as_u64().context("id")?;
                self.layers.remove(&id).context("layer")?;
            }
        }
        Ok(())
    }

    fn play(&mut self, channel: usize, _: Sound) -> Result<()> {
        self.playing.insert(channel, Playback::default());
        Ok(())
    }

    fn gain(&mut self, _: usize, _: f32) -> Result<()> {
        Ok(())
    }

    fn pause(&mut self, _: usize, _: bool) -> Result<()> {
        Ok(())
    }

    fn stop(&mut self, channel: usize, _: f32) -> Result<()> {
        self.playing.remove(&channel);
        Ok(())
    }

    fn playing(&mut self, channel: usize) -> Result<Option<Playback>> {
        Ok(self.playing.get(&channel).copied())
    }

    fn movie(&mut self, player: usize, id: u32, _: bool, _: f32) -> Result<()> {
        self.movies.insert(player, id);
        Ok(())
    }

    fn movie_state(&mut self, player: usize) -> Result<MovieState> {
        Ok(if self.movies.contains_key(&player) {
            MovieState::Playing(Some(("movie".into(), vec2(640.0, 480.0))))
        } else {
            MovieState::Ended
        })
    }

    fn pause_movie(&mut self, player: usize, paused: bool) -> Result<()> {
        self.paused.insert(player, paused);
        Ok(())
    }

    fn stop_movie(&mut self, player: usize) -> Result<()> {
        self.movies.remove(&player);
        Ok(())
    }
}

/// A session and its host.
pub struct Run {
    pub session: Session,
    pub screen: Screen,
    pub pointer: [f32; 2],
}

impl Run {
    pub fn new(game: &Game) -> Result<Self> {
        Ok(Self {
            session: game.start()?,
            screen: Screen::default(),
            pointer: [-1.0; 2],
        })
    }

    /// Runs a frame with these buttons pressed in it.
    pub fn press(&mut self, buttons: u64) -> Result<bool> {
        let buttons = Buttons {
            down: buttons,
            pressed: buttons,
            pointer: vec2(self.pointer[0], self.pointer[1]),
        };
        self.screen.frames += 1;
        self.session.step(&mut self.screen, buttons)
    }

    pub fn frames(&mut self, count: usize) -> Result<()> {
        for _ in 0..count {
            self.press(0)?;
        }
        Ok(())
    }

    /// Runs until something holds.
    pub fn until(&mut self, what: &str, holds: impl Fn(&Self) -> bool) -> Result<()> {
        for _ in 0..2000 {
            if holds(self) {
                return Ok(());
            }
            self.press(0)?;
        }
        anyhow::bail!("{what} did not come")
    }

    pub fn engine(&mut self) -> &mut Engine {
        &mut self.session.engine
    }

    /// The images on the screen, from back to front.
    pub fn images(&self) -> Vec<&ImageSurface> {
        let mut layers: Vec<_> = self.screen.layers.values().collect();
        layers.sort_by_key(|layer| layer["order"][0].as_u64());
        layers
            .iter()
            .filter_map(|layer| {
                let path = layer["paint"]["frame"]["parts"][0]["texture"].as_str()?;
                Some(&self.screen.images[path])
            })
            .collect()
    }
}

pub const STORY: u32 = 9;
pub const VOICE: u32 = 5;
pub const SCENERY: u32 = 3;
pub const GREEN: [u8; 4] = [20, 200, 40, 255];
/// A word that the scripts of the game do not use.
pub const ANSWER: usize = 4000;

/// Sets up the picture and starts the story in a thread of its own.
pub fn first_script() -> Vec<u8> {
    let mut script = Script::default();
    let [main, scene, text, mode, wait] = std::array::from_fn(|_| script.label());
    script.bind(main);
    script.field(field::FLAGS, 0);
    script.put(0x10, 0x00, &[E(0)]);
    script.put(0x01, 0x0E, &[E(0), S(mode)]);
    script.put(0x00, 0x01, &[E(1), E(0), S(scene)]);
    script.put(0x00, 0x01, &[E(1), E(0), S(text)]);
    script.set(SW_GAMESTATE, 1);
    script.set(SW_TITLE, 1);
    script.put(0x00, 0x04, &[E(2), E(STORY as i32)]);
    script.put(0x00, 0x01, &[E(4), E(2), S(0)]);
    script.bind(wait);
    script.put(0x00, 0x1C, &[]);
    script.put(0x00, 0x07, &[S(wait)]);
    for (label, kind, priority) in [(scene, component::MAIN, 1), (text, component::TEXT, 2)] {
        script.bind(label);
        script.field(field::DRAW_TYPE, kind);
        script.field(field::DRAW_PRIORITY, priority);
        script.field(field::FLAGS, state::DISPLAY);
        script.put(0x00, 0x06, &[]);
    }
    script.bind(mode);
    // Places, the name's size, the width of a line, the icon and the sizes of the text.
    script.words(&[
        0, 0, 150, 520, 0, 200, 130, 465, 0, 26, 900, 2, 0, 0, 0, 32, 0, 12, 8, 2, 0, 0, 0, 0,
    ]);
    script.build()
}

/// What `before` writes, a voiced line with a name, two choices, and a line for each.
pub fn story(before: impl Fn(&mut Script)) -> Vec<u8> {
    let mut script = Script::default();
    let [main, second, end] = std::array::from_fn(|_| script.label());
    let wait = [0x03, 0xFF];
    let line =
        |name: &str, words: &str| [&[0x01], &text(name)[..], &[0x02], &text(words), &wait].concat();
    let first = script.string(line("Ann", "Hello there"));
    let answers = ["Stay", "Leave"].map(|words| script.string([text(words), vec![0xFF]].concat()));
    let results = ["Stayed", "Left"].map(|words| script.string(line("Ann", words)));

    script.bind(main);
    script.put(0x00, 0x1A, &[]);
    script.keep(SW_MAINTHDP, field::PARAMETER);
    before(&mut script);
    script.put(0x10, 0x01, &[E(1), E(SCENERY as i32)]);
    script.set(SW_BG1SIZE, 1000);
    script.set(SW_BG1PRI, 10);
    script.put(0x00, 0x12, &[E(SF_BG1DISP as i32)]);
    script.put(0x01, 0x11, &[B(6), E(0)]);
    script.put(0x01, 0x11, &[B(2)]);
    script.put(0x01, 0x0C, &[B(1), E(VOICE as i32), E(1), S(first)]);
    script.put(0x01, 0x0D, &[B(0)]);
    script.put(0x01, 0x12, &[B(0), E(0)]);
    for answer in answers {
        script.put(0x01, 0x12, &[B(1), S(answer)]);
    }
    script.put(0x01, 0x13, &[B(0)]);
    script.put(0x01, 0x13, &[B(1)]);
    script.put(0x01, 0x13, &[B(2), E(ANSWER as i32)]);
    script.put(0x00, 0x0A, &[B(1), W(ANSWER), S(second)]);
    script.put(0x01, 0x0C, &[B(0), E(1), S(results[0])]);
    script.put(0x01, 0x0D, &[B(0)]);
    script.put(0x00, 0x07, &[S(end)]);
    script.bind(second);
    script.put(0x01, 0x0C, &[B(0), E(1), S(results[1])]);
    script.put(0x01, 0x0D, &[B(0)]);
    script.bind(end);
    script.put(0x00, 0x34, &[]);
    script.build()
}

pub fn game() -> Game {
    let mut game = Game::default();
    let mut put = |mount, id, data| game.files.insert((mount, id), data);
    put(Mount::Script, 0, first_script());
    put(Mount::Script, STORY, story(|_| ()));
    put(Mount::Background, SCENERY, picture(1280, 720, GREEN));
    put(Mount::Voice, VOICE, b"voice".to_vec());
    put(Mount::System, sheet::FONT, picture(2048, 1184, [255; 4]));
    put(Mount::System, sheet::DATA, picture(2048, 1024, [255; 4]));
    game
}
