// SPDX-License-Identifier: MPL-2.0
//! Checks the files of an older game and says what this crate does not understand of
//! them, without any of the game's text.

use super::{
    engine::{Engine, Progress, Wait},
    functions::{self, Support},
    game::Game,
    program::{Argument, Source, Step},
};
use crate::{
    engine::{Request, Skip, Tune},
    scene::Asset,
    survey::{Played, label},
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
    /// The plain numbers that each argument takes.
    pub values: Vec<BTreeSet<i32>>,
}

#[derive(Clone, Debug, Default)]
pub struct Survey {
    pub scripts: usize,
    /// Scripts and what is wrong with them.
    pub broken: Vec<String>,
    pub calls: BTreeMap<u16, Calls>,
}

/// Reads all scripts from start to end.
pub fn scripts(game: &Game) -> Survey {
    let mut out = Survey::default();
    for name in game.scripts() {
        out.scripts += 1;
        let program = match game.program(&name) {
            Ok(Some(program)) => program,
            Ok(None) => continue,
            Err(error) => {
                out.broken.push(format!("{name}: {error:#}"));
                continue;
            }
        };
        for step in program.steps() {
            match step {
                Ok(Step::Function(number, arguments)) => out.add(&name, number, &arguments),
                Ok(_) => {}
                Err(error) => {
                    out.broken.push(format!("{error:#}"));
                    break;
                }
            }
        }
    }
    out
}

impl Survey {
    fn add(&mut self, script: &str, number: u16, arguments: &[Argument]) {
        let calls = self.calls.entry(number).or_default();
        calls.count += 1;
        if calls.count == 1 {
            calls.script = script.to_owned();
            calls.values = vec![BTreeSet::new(); arguments.len()];
        }
        for (values, argument) in calls.values.iter_mut().zip(arguments) {
            if let Argument::Number(Source::Value(value)) = argument
                && values.len() < VALUES
            {
                values.insert(*value);
            }
        }
    }

    /// The report for one game.
    pub fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        let broken = self.broken.len();
        writeln!(out, "scripts: {}, broken: {broken}", self.scripts)?;
        for broken in &self.broken {
            writeln!(out, "  {broken}")?;
        }
        writeln!(out, "functions: number name support calls first script")?;
        for (number, calls) in &self.calls {
            let Some(function) = functions::by_number(*number) else {
                continue;
            };
            let support = match function.support {
                Support::Known => "known",
                Support::Older => "not quite the original's",
                Support::Guessed => "guessed",
                Support::Ignored => "LEFT OUT",
            };
            let (name, count) = (function.name, calls.count);
            writeln!(out, "{number} {name} {support} {count} {}", calls.script)?;
            for (index, values) in calls.values.iter().enumerate() {
                if !values.is_empty() {
                    let values: Vec<_> = values.iter().map(i32::to_string).collect();
                    writeln!(out, "    argument {index}: {}", values.join(" "))?;
                }
            }
        }
        Ok(())
    }
}

/// Plays from the first day to the end, skipping, and loads all that it asks for. `round`
/// decides how the choices go. The progress is that of the plays before.
pub fn play(game: &Game, round: usize, progress: &mut Progress) -> Result<Played> {
    let mut out = Played::default();
    let mut seen = BTreeSet::new();
    let before = std::mem::take(progress);
    let mut engine = Engine::new(game, None, before, round as u64)?;
    engine.lenient = true;
    // Far more than a story; a loop without an end stops here too.
    for _ in 0..5_000_000u32 {
        engine.skip = Skip::All;
        engine.sounds.clear();
        engine.voices.clear();
        engine.films.clear();
        engine.music_on = false;
        if let Err(error) = engine.update(game, 17) {
            out.stopped = Some(format!("{error:#}"));
            break;
        }
        if engine.ended() {
            break;
        }
        let position = engine.position();
        let script = position.split(' ').next().unwrap_or_default();
        if !out.scripts.contains(script) {
            out.scripts.insert(script.to_owned());
        }
        for asset in engine.stage().wanted() {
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
                Request::Music { piece, .. } | Request::Stream(_, Tune::Play { piece, .. }) => {
                    (format!("music {piece}"), game.music(piece))
                }
                Request::Sound { sound, .. } | Request::Noise { sound, .. } => {
                    (format!("sound {sound}"), game.sound(sound))
                }
                Request::Voice(speech) => {
                    let name = Game::voice_name(speech.voice);
                    (format!("voice {name}"), game.voice(speech.voice))
                }
                Request::Movie(name) => {
                    if game.movie(&name).is_none() {
                        out.problems.insert(format!("missing: movie {name}"));
                    }
                    continue;
                }
                _ => continue,
            };
            match found {
                Ok(Some(_)) => {}
                Ok(None) => drop(out.problems.insert(format!("missing: {name}"))),
                Err(error) => drop(out.problems.insert(format!("{name}: {error:#}"))),
            }
        }
        // Another way through in every round.
        let way = |count: usize| (round >> (out.choices % 16)) % count.max(1);
        match engine.wait() {
            Some(Wait::Choice(_)) => {
                engine.choose(way(engine.choices().len()));
                out.choices += 1;
            }
            Some(Wait::Map) => {
                engine.visit(way(engine.meetings().len()));
                out.choices += 1;
            }
            Some(Wait::Movie) => engine.movie_done(),
            Some(_) => engine.go_on(),
            None => {}
        }
    }
    if !engine.ended() && out.stopped.is_none() {
        out.stopped = Some(format!("still running at {}", engine.position()));
    }
    out.problems.append(&mut engine.problems);
    *progress = engine.progress;
    // Those of the plays before are among them.
    out.lines = progress.read.values().map(|read| read.len() as u64).sum();
    Ok(out)
}

/// Whether it is a movie, which the host shows, and there.
fn plays(game: &Game, asset: &Asset) -> bool {
    matches!(asset, Asset::Movie { name, .. } if game.movie(name).is_some())
}
