// SPDX-License-Identifier: MPL-2.0
//! Checks a game folder: decodes its files and plays through the story without a
//! screen. The report names files, instructions and places but holds no text of the game.

use crate::{
    adx,
    archive::Archives,
    engine::Engine,
    files::{Files, Mount, Store},
    input::Buttons,
    mo6tw, movie, picture,
    scene::character::Layout,
    script::Script,
    vars::*,
};
use anyhow::Result;
use crysirror_core::service::buttons as key;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    sync::Arc,
};

/// Examples that are listed of each kind of failure.
const EXAMPLES: usize = 5;
/// Frames between two keys.
const PACE: usize = 7;

/// Saves nothing, so that the player's own saves stay as they are.
struct Nowhere;

impl Store for Nowhere {
    fn load(&self, _: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn save(&mut self, _: &str, _: &[u8]) -> Result<()> {
        Ok(())
    }
}

/// What a file is, by its first bytes.
fn kind(data: &[u8]) -> String {
    match data {
        [b'D', b'D', b'S', b' ', ..] => {
            let code = data.get(84..88).unwrap_or_default();
            match code {
                [0, 0, 0, 0] => "DDS without compression".into(),
                _ => format!("DDS {}", code.escape_ascii()),
            }
        }
        [0x80, 0x00, ..] => match data.get(4) {
            Some(encoding) => format!("ADX of encoding {encoding}"),
            None => "ADX".into(),
        },
        [] => "empty".into(),
        _ => match picture::plain_mode(data) {
            Some(mode) => format!("plain picture of mode {mode:#x}"),
            None => format!("starting {}", data[..data.len().min(4)].escape_ascii()),
        },
    }
}

fn check(archives: &Arc<Archives>, mount: Mount, id: u32, data: &[u8]) -> Result<()> {
    match mount {
        Mount::Script => Script::new(id, data.to_vec())?.label_count().map(|_| ()),
        Mount::Background | Mount::Mask => picture::decode(data).map(|_| ()),
        // A sheet is followed by its layout.
        Mount::Character if data.starts_with(b"DDS ") => {
            let sheet = picture::decode(data)?;
            let layout = Layout::read(&archives.read(mount, id + 1)?)?;
            layout
                .states()
                .try_for_each(|state| layout.compose(&sheet, state).map(|_| ()))
        }
        _ if adx::is(data) => adx::decode(data).map(|_| ()),
        _ if data.starts_with(b"DDS ") => picture::decode(data).map(|_| ()),
        _ => Ok(()),
    }
}

/// What the archives hold and whether it decodes.
pub fn files(archives: &Arc<Archives>, out: &mut String) -> Result<()> {
    let known = if mo6tw::has_scripts(archives) {
        ""
    } else {
        "not "
    };
    writeln!(
        out,
        "the scripts are {known}those of Memories Off 6 ~T-Wave~"
    )?;
    for (mount, stem) in crate::archive::ARCHIVES {
        let ids = archives.ids(mount);
        let (mut kinds, mut failures) = (BTreeMap::<_, usize>::new(), Vec::new());
        for id in &ids {
            let result = if mount == Mount::Movie {
                archives.start(mount, *id, 128).map(|data| kind(&data))
            } else {
                archives.read(mount, *id).and_then(|data| {
                    check(archives, mount, *id, &data)?;
                    Ok(kind(&data))
                })
            };
            match result {
                Ok(kind) => *kinds.entry(kind).or_default() += 1,
                Err(error) => failures.push(format!("  {id}: {error:#}")),
            }
        }
        writeln!(
            out,
            "{stem}: {} files, {} do not decode",
            ids.len(),
            failures.len()
        )?;
        // Rare kinds are most likely the interesting ones, but there may be many.
        for (kind, count) in kinds.iter().take(40) {
            writeln!(out, "  {count} x {kind}")?;
        }
        for failure in failures.iter().take(EXAMPLES) {
            writeln!(out, "{failure}")?;
        }
    }
    Ok(())
}

/// Plays with keys pressed by chance, text skipped, and no sound or movies. `seed`
/// decides on the choices.
pub fn play(archives: &Arc<Archives>, seed: u32, frames: usize, out: &mut String) -> Result<()> {
    let mut engine = Engine::new(Box::new(archives.clone()), Box::new(Nowhere), seed)?;
    engine.config.skip_read = false;
    let mut random = seed | 1;
    let mut scripts = BTreeSet::new();
    let mut end = format!("still running after {frames} frames");
    for frame in 0..frames {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        let pressed = match random % 8 {
            _ if !frame.is_multiple_of(PACE) => 0,
            0 => key::UP,
            1 | 2 => key::DOWN,
            _ => key::ENTER,
        };
        let buttons = Buttons {
            down: pressed | key::CTRL,
            pressed,
            ..Default::default()
        };
        if let Err(error) = engine.update(buttons) {
            end = format!("stopped at frame {frame}: {error:#}");
            break;
        }
        if engine.quit {
            end = format!("ended at frame {frame}");
            break;
        }
        engine.sounds.requests.clear();
        engine.sounds.playing = Default::default();
        for request in std::mem::take(&mut engine.movies.requests) {
            if let movie::Request::Play { player, .. } = request {
                engine.movie_ended(player);
            }
        }
        scripts.extend(engine.vm.buffers.iter().flatten().map(|script| script.id));
    }
    let lines = engine.save.lines();
    writeln!(out, "run {seed}: {end}")?;
    writeln!(
        out,
        "  chapter {}, state {:#x}",
        engine.vars[SW_TITLE], engine.vars[SW_GAMESTATE]
    )?;
    writeln!(out, "  lines read: {} of {}", lines.seen, lines.all)?;
    writeln!(out, "  scripts: {scripts:?}")?;
    let seen = engine
        .vm
        .seen
        .iter()
        .map(|[group, code]| format!("{group:02X}-{code:02X}"));
    writeln!(
        out,
        "  instructions: {}",
        seen.collect::<Vec<_>>().join(" ")
    )?;
    for problem in &engine.problems {
        writeln!(out, "  {problem}")?;
    }
    Ok(())
}
