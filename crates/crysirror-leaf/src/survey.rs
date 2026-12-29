// SPDX-License-Identifier: MPL-2.0
//! Checks a game's files and says what this crate does not understand of them, without
//! any of the game's text.

use crate::{
    engine::{Engine, Library, Progress, Request, Skip, Wait},
    files::Store,
    functions::{self, Support},
    image::Curves,
    layout,
    program::{Item, Program},
    resources::Game,
    scene::{self, Asset},
    vm::Scripts,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

/// How many different values of an argument are kept.
const VALUES: usize = 24;

/// How scripts call a function.
#[derive(Clone, Debug, Default)]
pub struct Calls {
    pub count: usize,
    /// The first script with such a call.
    pub script: String,
    /// The plain numbers that each argument takes, counted from the last one, since
    /// arguments with defaults may be left out at the end.
    pub values: Vec<BTreeSet<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct Survey {
    pub scripts: usize,
    /// Scripts and what is wrong with them.
    pub broken: Vec<String>,
    pub calls: BTreeMap<u16, Calls>,
    /// Codes that no character of the font belongs to, with their number.
    pub codes: BTreeMap<u16, usize>,
}

fn names(store: &Store, folders: &[&str], ending: &str) -> BTreeSet<String> {
    let names = folders.iter().flat_map(|folder| store.names(folder));
    names
        .map(str::to_ascii_lowercase)
        .filter(|name| name.ends_with(ending))
        .collect()
}

/// Reads all scripts and their texts.
pub fn scripts(game: &Game) -> Survey {
    let mut out = Survey::default();
    for name in names(&game.store, &["script", "ck-gal"], ".bnr") {
        let name = name.trim_end_matches(".bnr");
        out.scripts += 1;
        match game.program(name) {
            Ok(Some(program)) => out.add(name, &program),
            Ok(None) => out.broken.push(format!("{name}: missing")),
            Err(error) => out.broken.push(format!("{name}: {error:#}")),
        }
        let count = game.text_count(name).unwrap_or(0);
        let texts = (0..count).filter_map(|index| game.text(name, index).ok());
        for code in texts.flatten().flat_map(|item| item.codes()) {
            if layout::cell(code, game.chinese).is_none() {
                *out.codes.entry(code).or_default() += 1;
            }
        }
    }
    out
}

impl Survey {
    fn add(&mut self, name: &str, program: &Program) {
        // Plain numbers right before a call, or nothing for each other operand.
        let mut operands: Vec<Option<String>> = Vec::new();
        for (at, item) in program.items() {
            match item {
                Ok(Item::Int(value)) => operands.push(Some(value.to_string())),
                Ok(Item::Float(value)) => operands.push(Some(format!("{value:?}"))),
                Ok(Item::Text(_)) => operands.push(Some("text".into())),
                Ok(Item::Call(id)) => {
                    let calls = self.calls.entry(id).or_default();
                    calls.count += 1;
                    if calls.count == 1 {
                        calls.script = name.to_owned();
                    }
                    for (index, value) in operands.drain(..).rev().enumerate() {
                        if calls.values.len() <= index {
                            calls.values.push(BTreeSet::new());
                        }
                        let values = &mut calls.values[index];
                        if values.len() < VALUES {
                            values.insert(value.unwrap_or_else(|| "?".into()));
                        }
                    }
                    operands.push(None);
                }
                Ok(Item::Global(_)) => operands.push(None),
                Ok(Item::Array(_)) => {}
                // A sign belongs to its number.
                Ok(Item::Operator(23)) => {
                    if let Some(Some(value)) = operands.last_mut() {
                        value.insert(0, '-');
                    }
                }
                Ok(Item::Operator(24..=27)) => {
                    operands.pop();
                    operands.push(None);
                }
                Ok(Item::Operator(_)) => {
                    operands.truncate(operands.len().max(2) - 2);
                    operands.push(None);
                }
                Ok(_) => operands.clear(),
                Err(error) => {
                    self.broken.push(format!("{name} at {at:#x}: {error:#}"));
                    break;
                }
            }
        }
    }

    /// Numbers of called functions whose name is unknown.
    pub fn unknown(&self, game: &Game) -> Vec<u16> {
        let known = |id: &&u16| {
            let function = game.functions().get(id);
            function.is_some_and(|function| functions::find(&function.name).is_some())
        };
        self.calls.keys().filter(|id| !known(id)).copied().collect()
    }

    /// The report for one game.
    pub fn write(&self, game: &Game, out: &mut dyn fmt::Write) -> fmt::Result {
        writeln!(
            out,
            "scripts: {}, broken: {}",
            self.scripts,
            self.broken.len()
        )?;
        for broken in &self.broken {
            writeln!(out, "  {broken}")?;
        }
        let codes: usize = self.codes.values().sum();
        writeln!(out, "characters without a cell: {codes}")?;
        for (code, count) in &self.codes {
            writeln!(out, "  {code:04x} x{count}")?;
        }
        writeln!(out, "functions: number name support calls first script")?;
        for (id, function) in game.functions() {
            let support = match functions::find(&function.name) {
                Some((_, Support::Known)) => "known",
                Some((_, Support::Older)) => "older",
                Some((_, Support::Guessed)) => "guessed",
                Some((_, Support::Ignored)) => "ignored",
                None => "UNKNOWN",
            };
            let defaults: Vec<_> = function.arguments.iter().zip(&function.types).collect();
            let calls = self.calls.get(id).cloned().unwrap_or_default();
            writeln!(
                out,
                "{id} {} {support} {} {}",
                function.name, calls.count, calls.script
            )?;
            for (index, (default, kind)) in defaults.into_iter().enumerate() {
                writeln!(
                    out,
                    "    argument {index}: type {kind}, default {default:?}"
                )?;
            }
            for (index, values) in calls.values.iter().enumerate() {
                let values: Vec<_> = values.iter().map(String::as_str).collect();
                writeln!(out, "    from the end {index}: {}", values.join(" "))?;
            }
        }
        for (id, calls) in &self.calls {
            if !game.functions().contains_key(id) {
                writeln!(out, "{id} WITHOUT A NAME {} {}", calls.count, calls.script)?;
            }
        }
        Ok(())
    }
}

/// Decodes the images, animations and colour curves of all archives and returns their number and
/// what fails.
pub fn images(store: &Store) -> (usize, Vec<String>) {
    let mut failed = Vec::new();
    let mut count = 0;
    for folder in ["bak", "char", "grp", "fnt", "fon", "patch"] {
        for name in store.names(folder) {
            let ending = name.rsplit('.').next().unwrap_or_default();
            let check = |data: &[u8]| -> Result<()> {
                match &*ending.to_ascii_lowercase() {
                    "tga" => crate::image::tga(data).map(drop),
                    "bmp" => crate::image::bmp(data).map(drop),
                    "ani" => crate::animation::Animation::parse(data).map(drop),
                    _ => Curves::parse(data).map(drop),
                }
            };
            if !["tga", "bmp", "ani", "amp"].contains(&&*ending.to_ascii_lowercase()) {
                continue;
            }
            count += 1;
            let result = store
                .read(folder, name)
                .and_then(|data| check(&data.unwrap_or_default()));
            if let Err(error) = result {
                failed.push(format!("{folder}/{name}: {error:#}"));
            }
        }
    }
    (count, failed)
}

/// What a play through the story met.
#[derive(Clone, Debug, Default)]
pub struct Played {
    /// Lines that were read; in older games those of earlier plays as well.
    pub lines: u64,
    pub choices: usize,
    pub scripts: BTreeSet<String>,
    /// Guessed, left out, missing or broken.
    pub problems: BTreeSet<String>,
    /// Why it ended before the story did.
    pub stopped: Option<String>,
}

/// Plays from a script to the end, skipping, and loads all that it asks for. `round`
/// decides how the choices go. The progress is that of the plays before.
pub fn play(game: &Game, script: &str, round: usize, progress: &mut Progress) -> Result<Played> {
    let mut out = Played::default();
    let mut seen = BTreeSet::new();
    let before = std::mem::take(progress);
    let mut engine = Engine::new(game, script, 0, before, round as u64)?;
    engine.lenient = true;
    // Far more than a route; a loop without an end stops here too.
    for _ in 0..20_000_000u32 {
        engine.skip = Skip::All;
        engine.sounds.clear();
        engine.voices.clear();
        engine.music_on = false;
        if let Err(error) = engine.tick(game) {
            out.stopped = Some(format!("{error:#}"));
            break;
        }
        if engine.ended() {
            break;
        }
        out.scripts.insert(engine.script().to_owned());
        for asset in scene::wanted(engine.stage()) {
            if !seen.contains(&asset) {
                let missing = match game.image(&asset) {
                    Ok(None) if plays(game, &asset) => None,
                    Ok(Some(_)) => None,
                    Ok(None) => Some(format!("missing: {}", label(&asset))),
                    Err(error) => Some(format!("{}: {error:#}", label(&asset))),
                };
                out.problems.extend(missing);
                seen.insert(asset);
            }
        }
        for request in engine.take_requests() {
            let (name, found) = match request {
                Request::Music { piece, .. } => (
                    format!("music {piece}"),
                    game.music(piece).map(|sound| sound.is_some()),
                ),
                Request::Sound { sound, .. } => (
                    format!("sound {sound}"),
                    game.sound(sound).map(|sound| sound.is_some()),
                ),
                Request::Voice(speech) => (
                    format!("voice {:?}", speech.voice),
                    game.voice(speech.voice).map(|sound| sound.is_some()),
                ),
                Request::Movie(name) => {
                    let found = game.movie(&name).is_some();
                    (format!("movie {name}"), Ok(found))
                }
                _ => continue,
            };
            match found {
                Ok(true) => {}
                Ok(false) => drop(out.problems.insert(format!("missing: {name}"))),
                Err(error) => drop(out.problems.insert(format!("{name}: {error:#}"))),
            }
        }
        match engine.wait() {
            Some(Wait::Choice) => {
                // Another way through in every round.
                let count = engine.choices().len().max(1);
                engine.choose((round >> (out.choices % 16)) % count);
                out.choices += 1;
            }
            Some(Wait::Movie) => engine.movie_done(),
            Some(Wait::Key | Wait::Reader) => engine.go_on(),
            _ => {}
        }
    }
    if !engine.ended() && out.stopped.is_none() {
        out.stopped = Some(format!("still running at {}", engine.position()));
    }
    out.lines = engine.messages;
    out.problems.append(&mut engine.problems);
    *progress = engine.progress;
    Ok(out)
}

/// Whether it is a movie, which the host shows, and there.
fn plays(game: &Game, asset: &Asset) -> bool {
    matches!(asset, Asset::Movie { name, .. } if game.movie(name).is_some())
}

pub(crate) fn label(asset: &Asset) -> String {
    match asset {
        Asset::Picture { folder, name, .. } => format!("{folder}/{name}"),
        Asset::Pattern { name, .. } => format!("grp/{name}"),
        Asset::Movie { name, .. } => format!("movie {name}"),
        Asset::Reel { name, .. } => format!("film {name}"),
        Asset::Saved(slot) => format!("the picture of save {slot}"),
        other => format!("{other:?}"),
    }
}
