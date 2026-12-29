//! Checks an owned copy, as the survey of System 3.5 does. The report holds
//! numbers and names of calls, never text of the game.

mod ai6win;
pub use ai6win::is_ai6win;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::rc::Rc;

use anyhow::Result;
use crysirror_system35::io::{Encoding, SharedIo};
use crysirror_system35::services::Shared;
use crysirror_system35::survey::{Memory, drive, summary};

use crate::Engine;
use crate::files::{Files, Folder, Kind};
use crate::formats::picture;
use crate::profile::Game;
use crate::services;
use crate::title::{self, Found};

/// Failing files that are listed by name.
const LISTED: usize = 20;

/// Archives and formats of a game.
pub fn files(folder: Rc<dyn Folder>, chosen: Option<Game>, out: &mut String) -> Result<()> {
    if chosen.is_none() && is_ai6win(folder.as_ref()) {
        return ai6win::report(folder.as_ref(), out);
    }
    let (found, files) = services::open(folder, chosen)?;
    if found.program.as_deref() == Some("nanpa2.exe") {
        return nanpa_files(&files, out);
    }
    writeln!(out, "title: {}, by {}", title::id(found.game), found.by)?;
    writeln!(
        out,
        "settings: {}, program: {}",
        found.ini_name.as_deref().unwrap_or("none"),
        found.program.as_deref().unwrap_or("none")
    )?;
    writeln!(out, "packing: {:?}", files.packing)?;
    for name in &files.absent {
        writeln!(out, "named in the settings, but not there: {name}")?;
    }
    for kind in Kind::ALL {
        for a in files.archives(kind) {
            let mut endings = BTreeMap::<String, usize>::new();
            for e in &a.index.entries {
                let name = String::from_utf8_lossy(&e.name).into_owned();
                let end = name.rsplit_once('.').map_or("none", |n| n.1);
                *endings.entry(end.into()).or_default() += 1;
            }
            let list: Vec<String> = endings.iter().map(|(e, n)| format!("{e} {n}")).collect();
            writeln!(
                out,
                "{kind:?}: {}, {:?}, {}",
                a.name,
                a.index.scheme,
                list.join(", ")
            )?;
        }
    }
    pictures(&files, out)?;
    scripts(&files, &found, out)
}

fn pictures(files: &Files, out: &mut String) -> Result<()> {
    let (mut kinds, mut failed) = (BTreeMap::<String, usize>::new(), Vec::new());
    for a in files.archives(Kind::Picture) {
        for e in &a.index.entries {
            let name = String::from_utf8_lossy(&e.name).into_owned();
            let Some(data) = a.read(e) else {
                failed.push(format!("{name}: cannot be read"));
                continue;
            };
            let Some(kind) = picture::Kind::of(&name, &data) else {
                continue;
            };
            match picture::decode(kind, &data, false) {
                Ok(_) => *kinds.entry(format!("{kind:?}")).or_default() += 1,
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
    }
    let list: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {n}")).collect();
    writeln!(
        out,
        "pictures that decode: {}; {} failed",
        list.join(", "),
        failed.len()
    )?;
    for f in failed.iter().take(LISTED) {
        writeln!(out, "  {f}")?;
    }
    Ok(())
}

/// Scripts begin with a statement when they are unpacked the right way.
fn scripts(files: &Files, found: &Found, out: &mut String) -> Result<()> {
    let (mut right, mut wrong) = (0, 0);
    for a in files.archives(Kind::Script) {
        for e in a.index.entries.iter().filter(|e| e.name.ends_with(b".MES")) {
            let first = files.script(&e.name).and_then(|d| d.first().copied());
            // Titles with tables have one in front.
            let whole = first.is_some_and(|b| found.profile.tables || !(0x38..0xfe).contains(&b));
            if whole { right += 1 } else { wrong += 1 }
        }
    }
    writeln!(
        out,
        "scripts that begin with a statement: {right}; others {wrong}"
    )?;
    Ok(())
}

/// Run the script for `steps` of 16 ms without a window.
pub fn play(
    folder: Rc<dyn Folder>,
    chosen: Option<Game>,
    encoding: Encoding,
    seed: u32,
    steps: usize,
    out: &mut String,
) -> Result<()> {
    let io = SharedIo::default();
    let (found, files) = services::open(folder, chosen)?;
    let options = title::options(&found, &files, encoding, seed);
    let scripts = if found.program.as_deref() == Some("nanpa2.exe") {
        files
            .names()
            .iter()
            .filter(|s| s.to_ascii_uppercase().ends_with(".MES"))
            .count()
    } else {
        files
            .archives(Kind::Script)
            .iter()
            .map(|a| a.index.entries.len())
            .sum()
    };
    let engine = Engine::new(
        io.clone(),
        files,
        Rc::new(Memory::default()),
        Rc::new(Shared),
        options,
    );
    let end = drive(&io, &mut engine.start(), seed, steps);
    summary(&io, seed, scripts, end, out)
}

fn nanpa_files(files: &Files, out: &mut String) -> Result<()> {
    use crate::formats::{nanpa, u16_at};
    let mut totals = BTreeMap::<String, usize>::new();
    let mut failures = Vec::new();
    for path in files.names().into_iter().filter(|n| n.starts_with("DATA/")) {
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_uppercase();
        let check = |data: &[u8]| -> Option<()> {
            if ext == "MES" {
                let at = u16_at(data, 0)? as usize;
                return ((2..data.len()).contains(&at) && data.last() == Some(&0)).then_some(());
            }
            let d = nanpa::unpack(data)?;
            let mut at = 0;
            if ext == "ANI" {
                at = u16_at(&d, 0)? as usize + 2;
            }
            nanpa::picture(d.get(at..)?)?;
            Some(())
        };
        if !matches!(ext.as_str(), "GP4" | "ANI" | "MES") {
            continue;
        }
        if files.loose(&path).as_deref().and_then(check).is_some() {
            *totals.entry(ext).or_default() += 1;
        } else {
            failures.push(path)
        }
    }
    anyhow::ensure!(
        !totals.is_empty() || !failures.is_empty(),
        "no loose AI5 resources listed"
    );
    writeln!(out, "title: nanpa2, loose AI5 (Big5)")?;
    writeln!(
        out,
        "MES headers, GP4 pictures and ANI sheets: {totals:?}, {} failed",
        failures.len()
    )?;
    for name in failures.iter().take(LISTED) {
        writeln!(out, "  {name}")?;
    }
    Ok(())
}
