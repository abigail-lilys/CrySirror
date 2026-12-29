// SPDX-License-Identifier: MPL-2.0
//! Builds the files of the older generation.

use super::Folder;
use crysirror_leaf::{
    host::Story,
    image::Image,
    lf::{
        Game, Player,
        engine::{Engine, Progress, Wait},
        functions::{self, Kind},
        program::FIRST_FUNCTION,
        text::Placed,
    },
    lzss,
    player::{Input, Store},
    scene::{Asset, Layer, Paint},
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

fn word(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

/// An archive as the older games have it.
pub fn kcap(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut out = b"KCAP".to_vec();
    word(&mut out, files.len() as u32);
    let start = 8 + files.len() * 36;
    let mut body = Vec::new();
    for (name, data, packed) in files {
        let mut stored = Vec::new();
        if *packed {
            let small = lzss::pack(data);
            word(&mut stored, small.len() as u32 + 8);
            word(&mut stored, data.len() as u32);
            stored.extend(small);
        } else {
            stored.extend(*data);
        }
        word(&mut out, (*packed).into());
        let mut field = [0; 24];
        field[..name.len()].copy_from_slice(name.as_bytes());
        out.extend(field);
        word(&mut out, (start + body.len()) as u32);
        word(&mut out, stored.len() as u32);
        body.extend(stored);
    }
    out.extend(body);
    out
}

/// A picture of one colour, with 24 bits for a pixel.
pub fn bmp([width, height]: [u32; 2], [r, g, b]: [u8; 3]) -> Vec<u8> {
    let mut out = b"BM".to_vec();
    for value in [0, 0, 54, 40, width, height, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] {
        word(&mut out, value);
    }
    for _ in 0..height {
        for _ in 0..width {
            out.extend([b, g, r]);
        }
        out.extend(vec![
            0;
            ((width * 3).next_multiple_of(4) - width * 3) as usize
        ]);
    }
    out
}

/// An argument of a function.
#[derive(Clone, Copy, Debug)]
pub enum A<'a> {
    N(i32),
    /// A register.
    R(u8),
    /// A calculation as text.
    F(&'a str),
    S(&'a str),
}

/// Pieces of a program.
#[derive(Clone, Debug)]
pub enum S {
    Bytes(Vec<u8>),
    Mark(&'static str),
    To(&'static str),
}

fn short(value: usize) -> [u8; 2] {
    (value as u16).to_le_bytes()
}

/// Calls a function. Numbers that are left out are -1.
pub fn f(name: &str, arguments: &[A]) -> Vec<S> {
    let all = functions::all();
    let at = all.iter().position(|function| function.name == name);
    let at = at.unwrap_or_else(|| panic!("no function {name}"));
    let mut out = short(at + usize::from(FIRST_FUNCTION)).to_vec();
    let kinds = &all[at].kinds;
    assert!(arguments.len() <= kinds.len(), "{name}");
    for (index, kind) in kinds.iter().enumerate() {
        let argument = arguments.get(index).copied();
        let argument = argument.unwrap_or(match kind {
            Kind::Text | Kind::LongText => A::S(""),
            _ => A::N(-1),
        });
        match (kind, argument) {
            (Kind::Number, A::N(value)) => {
                out.push(1);
                out.extend(value.to_le_bytes());
            }
            (Kind::Number, A::R(register)) => {
                out.push(0);
                out.extend(i32::from(register).to_le_bytes());
            }
            (Kind::Number, A::F(text)) => {
                out.extend([2, text.len() as u8 + 1]);
                out.extend(text.as_bytes());
                out.push(0);
            }
            (Kind::Text | Kind::LongText, A::S(text)) => {
                let (raw, _, broken) = encoding_rs::SHIFT_JIS.encode(text);
                assert!(!broken);
                match kind {
                    Kind::Text => out.push(raw.len() as u8 + 1),
                    _ => out.extend(short(raw.len() + 1)),
                }
                out.extend(&*raw);
                out.push(0);
            }
            (Kind::Result, A::R(register)) => out.push(register),
            (Kind::Flag, A::N(value)) => out.push(value as u8),
            (Kind::Count, A::N(value)) => out.extend(short(value as usize)),
            other => panic!("{name}: {other:?}"),
        }
    }
    vec![S::Bytes(out)]
}

/// An instruction and what follows it.
pub fn i(number: u16, rest: &[u8]) -> Vec<S> {
    vec![S::Bytes([&number.to_le_bytes(), rest].concat())]
}

pub fn mark(name: &'static str) -> Vec<S> {
    vec![S::Mark(name)]
}

/// Jumps if a register has a value.
pub fn when(register: u8, value: i32, to: &'static str) -> Vec<S> {
    let test = [&[register, 4][..], &value.to_le_bytes()].concat();
    let mut out = i(7, &test);
    out.push(S::To(to));
    out
}

pub fn go(to: &'static str) -> Vec<S> {
    let mut out = i(11, &[]);
    out.push(S::To(to));
    out
}

/// A script that begins with its first instruction; marks named by numbers are blocks.
pub fn sdt(code: &[Vec<S>]) -> Vec<u8> {
    let start = i(0, &[]);
    let end = i(1, &[]);
    let code = [&[start], code, &[end]].concat().concat();
    let mut marks = BTreeMap::new();
    let mut at = 0;
    for part in &code {
        match part {
            S::Bytes(bytes) => at += bytes.len(),
            S::To(_) => at += 4,
            S::Mark(name) => assert!(marks.insert(*name, at).is_none(), "{name} twice"),
        }
    }
    let mut out = b"L\0F\0".to_vec();
    word(&mut out, 1032 + at as u32);
    for block in 0..256 {
        let place = match block {
            0 => Some(0),
            _ => marks.get(&*block.to_string()).copied(),
        };
        word(&mut out, place.map_or(0, |place| place as u32 + 1));
    }
    for part in &code {
        match part {
            S::Bytes(bytes) => out.extend(bytes),
            S::To(name) => word(&mut out, marks[name] as u32),
            S::Mark(_) => {}
        }
    }
    out
}

/// A page of text, its number, and the wait for the reader.
pub fn say(text: &str, number: i32) -> Vec<S> {
    f("SetMessage2", &[A::S(text), A::N(2), A::N(number)])
}

/// A folder with these scripts and a few pictures and sounds.
pub fn game(scripts: &[(&str, Vec<u8>)]) -> Folder {
    let with_endings: Vec<_> = scripts
        .iter()
        .map(|(name, data)| (format!("{name}.sdt"), data))
        .collect();
    let scripts: Vec<_> = with_endings
        .iter()
        .map(|(name, data)| (&**name, &data[..], true))
        .collect();
    let all = |size: [u32; 2], color: [u8; 3]| bmp(size, color);
    let tga = |size: [u16; 2], color: [u8; 4]| super::tga(size, 32, color);
    let same: Vec<u8> = (0..=255).collect();
    let (red, green) = (
        all([800, 600], [200, 40, 40]),
        all([800, 600], [40, 160, 60]),
    );
    let girl = tga([200, 500], [90, 120, 230, 255]);
    let event = tga([800, 600], [240, 200, 80, 255]);
    let small = tga([160, 120], [240, 200, 80, 255]);
    Folder::default()
        .with("sdt.pak", kcap(&scripts))
        .with(
            "bak.pak",
            kcap(&[("b010000.bmp", &red, true), ("B011000.BMP", &green, true)]),
        )
        .with(
            "char.pak",
            kcap(&[
                ("c00100001.tga", &girl, true),
                ("c00100002.tga", &girl, true),
                ("c00200001.tga", &girl, true),
            ]),
        )
        .with(
            "grp.pak",
            kcap(&[
                ("v000010.tga", &event, true),
                ("v000011.tga", &event, true),
                ("v000020.tga", &event, true),
                ("tv000010.tga", &small, true),
                ("tv000020.tga", &small, true),
                ("f0005.bmp", &super::ramp(800, 600), true),
                ("evening.amp", &same, false),
                ("sepia.amp", &same, false),
            ]),
        )
        .with(
            "bgm.pak",
            kcap(&[
                ("bgm_005_a.ogg", b"OggS start", false),
                ("bgm_005_b.ogg", b"OggS rest", false),
                ("bgm_010.ogg", b"OggS map", false),
            ]),
        )
        .with(
            "se.pak",
            kcap(&[
                ("se_0007.wav", b"RIFF", false),
                ("se_9104.wav", b"RIFF", false),
            ]),
        )
        .with(
            "voice.pak",
            kcap(&[("K000000301_001002.ogg", b"OggS voice", false)]),
        )
}

pub fn open(folder: Folder) -> Arc<Game> {
    Arc::new(Game::open(Box::new(folder)).unwrap().unwrap())
}

pub fn engine(game: &Game) -> Engine {
    Engine::new(game, None, Progress::default(), 1).unwrap()
}

/// Lets ticks pass.
pub fn pass(engine: &mut Engine, game: &Game, ticks: usize) {
    for _ in 0..ticks {
        // Rounded up, 17 milliseconds are a tick each.
        engine.update(game, 17).unwrap();
    }
}

/// Until the engine waits for something else than time.
pub fn settle(engine: &mut Engine, game: &Game) {
    for _ in 0..2000 {
        pass(engine, game, 1);
        let time = matches!(
            engine.wait(),
            None | Some(Wait::Until(_) | Wait::Frame(_) | Wait::Actor(_))
        );
        if engine.ended() || !time {
            return;
        }
    }
    panic!("still waiting for {:?}", engine.wait());
}

pub fn text(engine: &Engine) -> String {
    let block = engine.page().unwrap();
    let there = |placed: &&Placed| engine.opacity(placed) > 0.0;
    let placed = block.placed.iter().filter(there);
    placed.map(|placed| placed.character).collect()
}

/// All layers with those inside of others.
pub fn flat(layers: &[Layer]) -> Vec<&Layer> {
    let mut out = Vec::new();
    for layer in layers {
        out.push(layer);
        if let Paint::Scene(inside) = &layer.paint {
            out.extend(flat(inside));
        }
    }
    out
}

pub fn names(layers: &[&Layer]) -> Vec<String> {
    let name = |layer: &&Layer| match &layer.paint {
        Paint::Image {
            asset: Asset::Picture { name, .. },
            ..
        } => Some(name.clone()),
        _ => None,
    };
    layers.iter().filter_map(name).collect()
}

type Sizes = BTreeMap<(usize, String), Option<[f32; 2]>>;

thread_local! {
    /// Reading a picture for each frame again takes long.
    static SIZES: RefCell<Sizes> = const { RefCell::new(BTreeMap::new()) };
}

fn read(image: anyhow::Result<Option<Image>>) -> Option<[f32; 2]> {
    let image = image.unwrap()?;
    Some([image.width as f32, image.height as f32])
}

fn size(game: &Game, asset: &Asset) -> Option<[f32; 2]> {
    let read = || read(game.image(asset));
    let key = (std::ptr::from_ref(game) as usize, format!("{asset:?}"));
    SIZES.with_borrow_mut(|sizes| *sizes.entry(key).or_insert_with(read))
}

pub fn drawn(engine: &Engine, game: &Game) -> Vec<Layer> {
    let sizes = |asset: &Asset| size(game, asset);
    engine.stage().layers(engine.now(), &sizes).concat()
}

#[derive(Clone, Default)]
pub struct Disk(pub Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

impl Store for Disk {
    fn read(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn write(&self, name: &str, data: &[u8]) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(name.into(), data.into());
        Ok(())
    }
}

pub struct Hand {
    pub player: Player,
    now: u64,
}

impl Hand {
    pub fn new(game: &Arc<Game>, disk: &Disk) -> Self {
        let player = Player::new(game.clone(), Box::new(disk.clone()), 7, false).unwrap();
        let mut hand = Self { player, now: 0 };
        hand.rest(20);
        hand
    }

    pub fn press(&mut self, input: Input) {
        self.now += 17;
        self.player.update(self.now, &[input]).unwrap();
        self.look();
    }

    pub fn rest(&mut self, time: u64) {
        for _ in 0..time.div_ceil(17) {
            self.now += 17;
            self.player.update(self.now, &[]).unwrap();
        }
        self.look();
    }

    /// Draws the screen; everything that is drawn has to be asked for.
    pub fn look(&mut self) -> Vec<Layer> {
        let game = self.player.game.clone();
        let wanted = self.player.assets();
        // Only the player knows pictures of saves.
        let saved = |asset: &&Asset| matches!(asset, Asset::Saved(_));
        let saved: Vec<_> = wanted
            .iter()
            .filter(saved)
            .map(|asset| (asset.clone(), read(self.player.image(asset))))
            .collect();
        let sizes = |asset: &Asset| match saved.iter().find(|(saved, _)| saved == asset) {
            Some((_, size)) => *size,
            None => size(&game, asset),
        };
        let layers = self.player.layers(&sizes).unwrap();
        for layer in flat(&layers) {
            if let Paint::Image { asset, .. } = &layer.paint {
                assert!(wanted.contains(asset), "{asset:?} was not asked for");
            }
            assert!(layer.opacity.is_finite(), "{layer:?}");
        }
        layers
    }

    pub fn text(&mut self) -> String {
        let layers = self.look();
        let mut out = String::new();
        for layer in flat(&layers) {
            if let Paint::Text(glyphs) = &layer.paint {
                let seen = glyphs.iter().filter(|glyph| glyph.color[..3] != [0; 3]);
                out.extend(seen.map(|glyph| glyph.character));
                out.push('\n');
            }
        }
        out
    }
}
