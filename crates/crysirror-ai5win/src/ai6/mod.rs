//! AI6WIN stack scripts, Windows 10 edition of WORDS WORTH. The interpreter
//! shares the elf host, archives and graphics, but has its own PC, operand
//! stack, frames and native services. Mappings here come from MES call sites.
mod dungeon;
mod machine;
mod native;

use crate::files::{Archive, Files, Folder, Kind, Packing, read_all};
use crate::formats::archive::Scheme;
use crate::ini::Ini;
use crate::profile::Game;
use crate::title::Found;
pub(crate) use machine::run;
use std::rc::Rc;

pub(crate) fn filename<'a>(ini: &'a Ini, section: &str, key: &str) -> Option<&'a str> {
    let s = std::str::from_utf8(ini.get(section, key)?).ok()?;
    (!s.is_empty() && s.is_ascii() && !s.contains(['/', '\\', ':']) && s != "." && s != "..")
        .then_some(s)
}

pub(crate) fn settings(folder: &dyn Folder) -> Option<Ini> {
    let file = folder.open("AI6WIN.INI")?;
    if file.len() > 1024 * 1024 {
        return None;
    }
    let ini = Ini::read(&read_all(file.as_ref())?);
    let scripts = Archive::open(folder, filename(&ini, "SCRIPT", "FILE")?)?;
    let start = filename(&ini, "SCRIPT", "STARTUP")?;
    if scripts.index.scheme != Scheme::Counted || !start.to_ascii_uppercase().ends_with(".MES") {
        return None;
    }
    scripts.index.find(start.as_bytes())?;
    Some(ini)
}

pub(crate) fn identify(folder: &dyn Folder) -> Option<Found> {
    let ini = settings(folder)?;
    if ini.number("DISPLAY", "WIDTH") != Some(640) || ini.number("DISPLAY", "HEIGHT") != Some(480) {
        return None;
    }
    let has = |section: &str, entries: &[&[u8]]| -> Option<()> {
        let arc = Archive::open(folder, filename(&ini, section, "FILE")?)?;
        for name in entries {
            arc.index.find(name)?;
        }
        (arc.index.scheme == Scheme::Counted).then_some(())
    };
    has(
        "SCRIPT",
        &[
            b"MAIN.MES",
            b"LIBLARY.LIB",
            b"FLOOR05.MES",
            b"NONO_START1.MES",
        ],
    )?;
    has("LAYER", &[b"TITLE.AKB", b"TITLE_BT.AKB"])?;
    has("DATA", &[b"FL5.MP"])?;
    let game = Game::WordsWorth;
    Some(Found {
        game,
        profile: crate::games::profile(game),
        name: "WORDS WORTH".into(),
        ini,
        ini_name: Some("AI6WIN.INI".into()),
        program: Some("AI6WIN.EXE".into()),
        chinese: false,
        by: "AI6WIN startup, floor and title resources",
    })
}
pub(crate) fn open(folder: Rc<dyn Folder>, ini: &Ini) -> Files {
    let mut files = Files::open(folder, &Ini::default());
    for (section, kind) in [
        ("SCRIPT", Kind::Script),
        ("LAYER", Kind::Picture),
        ("DATA", Kind::Data),
        ("MUSIC", Kind::Music),
        ("EFFECT", Kind::Effect),
        ("VOICE", Kind::Voice),
        ("MOVIE", Kind::Movie),
    ] {
        if let Some(name) = filename(ini, section, "FILE") {
            files.replace(kind, 0, name);
        }
    }
    files.packing = Packing {
        scripts: ini.number("SCRIPT", "ENCODE") == Some(1),
        data: ini.number("DATA", "ENCODE") == Some(1),
        ..Packing::default()
    };
    files.effects_in_music = false;
    files.picture_endings = &["akb"];
    files
}
