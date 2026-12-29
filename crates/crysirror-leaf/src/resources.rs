// SPDX-License-Identifier: MPL-2.0
//! A game's scripts, images and sounds by the names that scripts use.

use crate::{
    animation::Animation,
    engine::{Library, Voice},
    files::{Files, Place, Store},
    font::{self, Sheets},
    functions::{self, Functions},
    image::{self, Curves, Image},
    profile::{self, Profile},
    program::Program,
    scene::Asset,
    text::{self, Item},
    vm::{Scripts, Value},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};

/// The edition of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    /// Chinese if its archive is there.
    #[default]
    Auto,
    #[serde(rename = "sjis")]
    Japanese,
    /// `ck-gal.pak` with its own font. Its text is not GBK, but this is what the option
    /// for Chinese is called everywhere else.
    #[serde(rename = "gbk")]
    Chinese,
}

const CHINESE: &str = "ck-gal";
const JAPANESE: &str = "script";
const CELLS_PER_ROW: u32 = 32;

/// A script's texts.
struct Texts {
    data: Vec<u8>,
    parts: Vec<std::ops::Range<usize>>,
}

/// Encoded sound; an introduction plays once before the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    pub intro: Option<Vec<u8>>,
    pub data: Vec<u8>,
}

pub struct Game {
    pub store: Store,
    profile: &'static Profile,
    functions: Functions,
    globals: Vec<Value>,
    pub chinese: bool,
    programs: Mutex<BTreeMap<String, Arc<Program>>>,
    texts: Mutex<BTreeMap<String, Arc<Texts>>>,
    sheets: OnceLock<Option<Sheets>>,
}

/// The game in a folder; nothing for an unknown one. Reads only indices and the start of
/// a script.
pub fn detect(files: Box<dyn Files + Send + Sync>) -> Result<Option<(&'static Profile, Store)>> {
    let scripts = |path: &String| {
        let path = path.to_ascii_lowercase();
        [JAPANESE, CHINESE].iter().any(|name| {
            path.strip_suffix(".pak")
                .is_some_and(|path| path.rsplit('/').next() == Some(name))
        })
    };
    if !files.paths().iter().any(scripts) {
        return Ok(None);
    }
    let store = Store::open(files)?;
    let program = |name: &str| {
        let name = format!("{name}.bnr");
        [JAPANESE, CHINESE]
            .into_iter()
            .find(|folder| store.has(folder, &name))
    };
    let Some(profile) = profile::detect(&|name| program(name).is_some()) else {
        return Ok(None);
    };
    let start = profile
        .starts
        .iter()
        .find_map(|(_, name)| Some((program(name)?, name)));
    if let Some((folder, name)) = start {
        let data = store
            .read(folder, &format!("{name}.bnr"))?
            .unwrap_or_default();
        if !data.starts_with(b"LSCR") {
            return Ok(None);
        }
    }
    Ok(Some((profile, store)))
}

impl Game {
    pub fn open(files: Box<dyn Files + Send + Sync>, edition: Edition) -> Result<Self> {
        let found = detect(files)?;
        let (profile, store) = found.context("no known game of the Leaf engine is here")?;
        let chinese = match edition {
            Edition::Auto => store.has_archive(CHINESE) && store.has_archive("fon"),
            Edition::Japanese => false,
            Edition::Chinese => true,
        };
        ensure!(
            !chinese || store.has_archive(CHINESE),
            "the Chinese text needs {CHINESE}.pak"
        );
        let mut game = Self {
            store,
            profile,
            functions: Functions::new(),
            globals: Vec::new(),
            chinese,
            programs: Mutex::default(),
            texts: Mutex::default(),
            sheets: OnceLock::new(),
        };
        for name in ["LFScriptFunc.fnc", "LFScriptFuncEx.fnc"] {
            let data = game.script_file(name)?;
            let data = data.with_context(|| format!("{name} is missing"))?;
            let functions = functions::parse(&data).with_context(|| name.to_owned())?;
            game.functions.extend(functions);
        }
        if let Some(data) = game.script_file("Global.vrb")? {
            // Kind, name and first value.
            let first = |line: &[u8]| {
                let value = line.split(|byte| *byte == b',').nth(2)?;
                let value = std::str::from_utf8(value).ok()?;
                Some(Value::Int(value.trim().parse().unwrap_or(0)))
            };
            let lines = data.split(|byte| *byte == b'\n');
            game.globals = lines.filter_map(first).collect();
        }
        Ok(game)
    }

    pub fn profile(&self) -> &'static Profile {
        self.profile
    }

    /// A file next to the scripts. All editions have the same programs.
    fn script_file(&self, name: &str) -> Result<Option<Vec<u8>>> {
        for folder in [JAPANESE, CHINESE] {
            if let Some(data) = self.store.read(folder, name)? {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }

    /// The parts of the story that are here: title and first script.
    pub fn starts(&self) -> Vec<(&'static str, &'static str)> {
        let there = |script: &str| {
            let name = format!("{script}.bnr");
            self.store.has(JAPANESE, &name) || self.store.has(CHINESE, &name)
        };
        let starts = self.profile.starts.iter().copied();
        starts.filter(|(_, script)| there(script)).collect()
    }

    fn texts(&self, script: &str) -> Result<Arc<Texts>> {
        let mut texts = self.texts.lock().expect("no panic with the lock");
        if let Some(texts) = texts.get(script) {
            return Ok(texts.clone());
        }
        let name = format!("{script}.txt");
        let own = if self.chinese { CHINESE } else { JAPANESE };
        let data = match self.store.read(own, &name)? {
            Some(data) => data,
            None => self.script_file(&name)?.unwrap_or_default(),
        };
        let mut parts = Vec::new();
        let mut start = 0;
        for part in text::split(&data) {
            parts.push(start..start + part.len());
            start += part.len() + 1;
        }
        let new = Arc::new(Texts { data, parts });
        texts.insert(script.to_owned(), new.clone());
        Ok(new)
    }

    fn raw_text(&self, script: &str, text: u32) -> Result<Vec<u8>> {
        let texts = self.texts(script)?;
        let part = texts.parts.get(text as usize).cloned();
        Ok(part.map_or(Vec::new(), |part| texts.data[part].to_vec()))
    }

    pub fn text_count(&self, script: &str) -> Result<u32> {
        Ok(self.texts(script)?.parts.len() as u32)
    }

    /// A text of a script with its markup.
    pub fn text(&self, script: &str, text: u32) -> Result<Vec<Item>> {
        Ok(text::parse(&self.raw_text(script, text)?))
    }

    fn sheets(&self) -> Option<&Sheets> {
        let load = || -> Result<Option<Sheets>> {
            let folder = if self.chinese { "fon" } else { "fnt" };
            let sheet = |name: &str| -> Result<Option<Image>> {
                let data = self.store.read(folder, name)?;
                data.map(|data| image::tga(&data)).transpose()
            };
            let Some(body) = sheet("本体80.tga")? else {
                return Ok(None);
            };
            Ok(Some(Sheets::new(&body, sheet("袋影80.tga")?.as_ref())?))
        };
        let sheets = self.sheets.get_or_init(|| {
            load().unwrap_or_else(|error| {
                log::warn!("Leaf font: {error:#}");
                None
            })
        });
        sheets.as_ref()
    }

    /// Whether text can be drawn with the game's own characters.
    pub fn has_letters(&self) -> bool {
        self.sheets().is_some()
    }

    /// Nothing when a file is not there.
    pub fn image(&self, asset: &Asset) -> Result<Option<Image>> {
        match asset {
            Asset::Picture {
                folder,
                name,
                curves,
                key,
            } => {
                let Some(data) = self.store.read(folder, name)? else {
                    return Ok(None);
                };
                let mut image = if data.starts_with(b"BM") {
                    image::bmp(&data)?
                } else {
                    image::tga(&data)?
                };
                if let Some(key) = key {
                    image.cut(*key);
                }
                for name in curves {
                    // Without its curves a picture is still worth showing.
                    if let Some(data) = self.store.read("grp", name)? {
                        image.grade(&Curves::parse(&data).with_context(|| name.clone())?);
                    }
                }
                Ok(Some(image))
            }
            Asset::Pattern {
                name,
                bright_first,
                flip,
                curves,
            } => {
                let Some(data) = self.store.read("grp", name)? else {
                    return Ok(None);
                };
                let mut image = image::mask(&data)?;
                if let Some(name) = curves
                    && let Some(data) = self.store.read("grp", name)?
                {
                    image.grade(&Curves::parse(&data).with_context(|| name.clone())?);
                }
                Ok(Some(pattern(image, *bright_first, *flip)))
            }
            // The host has its pictures.
            // Only the older engine has films and saves of its own.
            Asset::Movie { .. } | Asset::Reel { .. } | Asset::Saved(_) => Ok(None),
            Asset::Letters(cells) => {
                let sheets = self.sheets();
                Ok(sheets.map(|sheets| sheets.collect(cells, CELLS_PER_ROW)))
            }
            Asset::Flake => Ok(Some(flake())),
            Asset::Wipe(kind) => Ok(Some(wipe(*kind))),
            Asset::Grain => Ok(Some(grain())),
        }
    }

    /// Part of the letters' image that has the character at an index, from 0 to 1.
    pub fn letter_part(index: usize, size: [f32; 2]) -> [f32; 4] {
        let (column, row) = (index as u32 % CELLS_PER_ROW, index as u32 / CELLS_PER_ROW);
        let [x, y] = [column * font::CELL, row * font::CELL].map(|value| value as f32);
        let cell = font::CELL as f32;
        [
            x / size[0],
            y / size[1],
            (x + cell) / size[0],
            (y + cell) / size[1],
        ]
    }

    fn first_of(&self, folder: &str, names: &[String]) -> Result<Option<Vec<u8>>> {
        for name in names {
            if let Some(data) = self.store.read(folder, name)? {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }

    pub fn music(&self, piece: i32) -> Result<Option<Sound>> {
        let read = |name: String| self.store.read("bgm", &name);
        if let Some(data) = read(format!("BGM_{piece:03}_B.OGG"))? {
            let intro = read(format!("BGM_{piece:03}_A.OGG"))?;
            return Ok(Some(Sound { intro, data }));
        }
        let data = read(format!("BGM_{piece:03}.OGG"))?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    pub fn sound(&self, sound: i32) -> Result<Option<Sound>> {
        let names = ["WAV", "OGG"].map(|kind| format!("SE_{sound:04}.{kind}"));
        let data = self.first_of("se", &names)?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    pub fn voice(&self, voice: Voice) -> Result<Option<Sound>> {
        let Voice { scene, line, who } = voice;
        let names = ["OGG", "WAV"].map(|kind| format!("{scene:04}_{line:04}_{who:02}.{kind}"));
        let data = self.first_of("voice", &names)?;
        Ok(data.map(|data| Sound { intro: None, data }))
    }

    /// The path of a movie. Its larger version ends in 0, the smaller one in 1. Scripts of
    /// older engines give a whole file name with its folder.
    pub fn movie(&self, name: &str) -> Option<&str> {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let names = [
            name.to_owned(),
            format!("{name}0.pak"),
            format!("{name}1.pak"),
            format!("{name}.pak"),
            format!("{name}.wmv"),
        ];
        names.iter().find_map(|name| self.store.path(name))
    }
}

impl Scripts for Game {
    fn program(&self, name: &str) -> Result<Option<Arc<Program>>> {
        let key = name.to_ascii_lowercase();
        let mut programs = self.programs.lock().expect("no panic with the lock");
        if let Some(program) = programs.get(&key) {
            return Ok(Some(program.clone()));
        }
        let Some(data) = self.script_file(&format!("{key}.bnr"))? else {
            return Ok(None);
        };
        let program = Arc::new(Program::parse(&key, &data)?);
        programs.insert(key, program.clone());
        Ok(Some(program))
    }
}

impl Library for Game {
    fn functions(&self) -> &Functions {
        &self.functions
    }

    fn profile(&self) -> &'static Profile {
        self.profile
    }

    fn has(&self, folder: &str, name: &str) -> bool {
        matches!(
            self.store.find(folder, name),
            Some(Place::Loose(_) | Place::Packed { .. })
        )
    }

    fn has_movie(&self, name: &str) -> bool {
        self.movie(name).is_some()
    }

    fn animation(&self, folder: &str, name: &str) -> Result<Option<Animation>> {
        let data = self.store.read(folder, name)?;
        data.map(|data| Animation::parse(&data)).transpose()
    }

    fn name(&self, script: &str, text: u32) -> String {
        let raw = self.raw_text(script, text);
        raw.map_or(String::new(), |raw| text::plain(&raw))
    }

    fn globals(&self) -> Vec<Value> {
        self.globals.clone()
    }
}

/// Turns a pattern to where its dark parts come first.
pub(crate) fn pattern(mut image: Image, bright_first: bool, flip: [bool; 2]) -> Image {
    let (width, height) = (image.width as usize, image.height as usize);
    if flip[0] {
        for row in image.rgba.chunks_exact_mut(width * 4) {
            let turned: Vec<_> = row.chunks_exact(4).rev().flatten().copied().collect();
            row.copy_from_slice(&turned);
        }
    }
    if flip[1] {
        let rows = image.rgba.chunks_exact(width * 4).rev();
        image.rgba = rows.flatten().copied().collect();
        debug_assert_eq!(image.rgba.len(), width * height * 4);
    }
    if bright_first {
        for pixel in image.rgba.chunks_exact_mut(4) {
            pixel[..3]
                .iter_mut()
                .for_each(|value| *value = 255 - *value);
        }
    }
    image
}

pub(crate) fn flake() -> Image {
    const SIZE: i32 = 16;
    let pixel = |index: i32| {
        let distance = |at: i32| (at as f32 + 0.5) / (SIZE / 2) as f32 - 1.0;
        let far = distance(index % SIZE).hypot(distance(index / SIZE));
        [
            255,
            255,
            255,
            ((1.0 - far).clamp(0.0, 1.0) * 2.0)
                .min(1.0)
                .mul_add(255.0, 0.0) as u8,
        ]
    };
    Image {
        width: SIZE as u32,
        height: SIZE as u32,
        rgba: (0..SIZE * SIZE).flat_map(pixel).collect(),
    }
}

/// A pattern for [`crate::stage::Way::Wipe`], dark parts first.
pub(crate) fn wipe(kind: u8) -> Image {
    const SIZE: [usize; 2] = [400, 300];
    let value = |index: usize| {
        let [x, y] = [index % SIZE[0], index / SIZE[0]];
        let [across, down] = [
            (x as f32 + 0.5) / SIZE[0] as f32,
            (y as f32 + 0.5) / SIZE[1] as f32,
        ];
        // From 0 in the middle to 1 in the corners.
        let far = (across * 2.0 - 1.0).hypot(down * 2.0 - 1.0) / std::f32::consts::SQRT_2;
        match kind {
            0 => 1.0 - down,
            1 => down,
            2 => across,
            3 => 1.0 - across,
            4 => 1.0 - far,
            5 => far,
            _ => {
                let side = 12 << (kind - 6).min(2);
                let near = |at: usize| ((at % side) as f32 / side as f32 * 2.0 - 1.0).abs();
                let diamond = 1.0 - (near(x) + near(y)) / 2.0;
                // One after the other from left to right.
                (diamond + across) / 2.0
            }
        }
    };
    let pixel = |index| {
        let grey = (value(index) * 255.0) as u8;
        [grey, grey, grey, 255]
    };
    Image {
        width: SIZE[0] as u32,
        height: SIZE[1] as u32,
        rgba: (0..SIZE[0] * SIZE[1]).flat_map(pixel).collect(),
    }
}

/// Grey specks, the same each time.
pub(crate) fn grain() -> Image {
    const SIZE: u32 = 256;
    let mut state = 0x2545_f491_u32;
    let mut pixel = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let grey = (state >> 24) as u8;
        [grey, grey, grey, 255]
    };
    Image {
        width: SIZE,
        height: SIZE,
        rgba: (0..SIZE * SIZE).flat_map(|_| pixel()).collect(),
    }
}
