//! Checks an owned copy, as the survey of System 3.5 does. The report holds
//! numbers and names of commands, never text of the game.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::rc::Rc;

use anyhow::Result;
use crysirror_system35::io::{Encoding, SharedIo};
use crysirror_system35::services::Shared;
use crysirror_system35::survey::{Memory, drive, summary};

use crate::pictures::{self, Format};
use crate::script::read_through;
use crate::services::Assets;
use crate::title::{Game, Title};
use crate::{Engine, Files, music};

/// Failing pages that are listed by number.
const LISTED: usize = 20;

fn list(
    out: &mut String,
    name: &str,
    assets: &Assets,
    file: &str,
    check: impl Fn(&[u8]) -> Result<String, String>,
) -> Result<()> {
    let Some(v) = assets.volumes(file) else {
        return Ok(writeln!(out, "{name}: no {file}")?);
    };
    let (mut kinds, mut failures) = (BTreeMap::<String, usize>::new(), Vec::new());
    let mut total = 0;
    for page in v.pages() {
        total += 1;
        let data = v.read(page).ok_or_else(|| "cannot be read".to_owned());
        match data.and_then(|d| check(&d)) {
            Ok(kind) => *kinds.entry(kind).or_default() += 1,
            Err(e) => failures.push((page, e)),
        }
    }
    let [there, missing] = v.letters();
    write!(out, "{name}: {file}, volumes {there}")?;
    if !missing.is_empty() {
        write!(out, " (missing {missing})")?;
    }
    writeln!(out, ", {total} pages, {} failed", failures.len())?;
    for (kind, n) in kinds {
        writeln!(out, "  {kind}: {n}")?;
    }
    for (page, e) in failures.iter().take(LISTED) {
        writeln!(out, "  page {page}: {e}")?;
    }
    Ok(())
}

fn picture(title: &Title, data: &[u8]) -> Result<String, String> {
    // Any format that reads the page whole will do for a survey.
    let order = if title.version == 1 {
        [Format::Gl3, Format::Vsp, Format::Vsp200, Format::Pms]
    } else {
        [Format::Vsp, Format::Pms, Format::Gl3, Format::Vsp200]
    };
    let own = title.game == Game::GakuenSenki;
    let whole = |f: Format| pictures::decode(f, data, own).is_some_and(|p| !p.cut);
    order
        .into_iter()
        .find(|&f| whole(f))
        .map(|f| format!("{f:?}"))
        .ok_or_else(|| "no picture format fits".into())
}

/// Archives and formats of a game. Gives the title that was named or found.
pub fn files(
    assets: &Assets,
    title: Option<&'static Title>,
    encoding: Encoding,
    out: &mut String,
) -> Result<&'static Title> {
    let found = assets.identify(encoding);
    let title = match (title, &found) {
        (Some(title), _) => title,
        (None, Ok(found)) => found.title,
        (None, Err(_)) => return found.map(|f| f.title),
    };
    writeln!(out, "title: {}, System {}", title.id, title.version)?;
    match found {
        Ok(f) => {
            let how = if f.listed { "listed" } else { "guessed" };
            let ([one, two, three], tried) = f.fits;
            writeln!(
                out,
                "by its files: {} ({how}); {one}, {two} and {three} of {tried} pages read as System 1, 2 and 3",
                f.title.id
            )?;
        }
        Err(e) => writeln!(out, "by its files: {e}")?,
    }
    if crate::is_incomplete(title.game) {
        writeln!(
            out,
            "this title uses commands that nobody has described yet"
        )?;
    }
    list(out, "scenario", assets, title.scenario(), |d| {
        let (count, whole) = read_through(title, encoding, &d.into());
        if whole {
            Ok("read to the end".into())
        } else {
            Err(format!("unknown command after {count} commands"))
        }
    })?;
    list(out, "pictures", assets, "ACG.DAT", |d| picture(title, d))?;
    list(out, "music", assets, "AMUS.DAT", |d| {
        let s = music::score(d).ok_or("no tune")?;
        Ok(if s.loop_start.is_some() {
            "repeats"
        } else {
            "ends"
        }
        .into())
    })?;
    for (name, file) in [
        ("sounds", "AWAV.DAT"),
        ("sounds", "AMSE.DAT"),
        ("maps", "AMAP.DAT"),
    ] {
        if assets.volumes(file).is_some() {
            list(out, name, assets, file, |_| Ok("data".into()))?;
        }
    }
    for name in [title.words(), "GAIJI.DAT", "playlist.txt"] {
        let there = if assets.loose(name).is_some() {
            "present"
        } else {
            "absent"
        };
        writeln!(out, "{name}: {there}")?;
    }
    Ok(title)
}

/// Run the script for `steps` of 16 ms without a window.
pub fn play(
    assets: Rc<Assets>,
    title: &'static Title,
    encoding: Encoding,
    seed: u32,
    steps: usize,
    out: &mut String,
) -> Result<()> {
    let io = SharedIo::default();
    let options = assets.options(title, encoding, seed);
    let pages = assets
        .volumes(title.scenario())
        .map_or(0, |v| v.pages().count());
    let engine = Engine::new(
        io.clone(),
        assets,
        Rc::new(Memory::default()),
        Rc::new(Shared),
        options,
    );
    let end = drive(&io, &mut engine.start(), seed, steps);
    summary(&io, seed, pages, end, out)
}
