//! Checks an owned copy without running it: which archives open, what the
//! program calls, and which of it the player does not have. The report holds
//! numbers and names of functions, never text of the game.
mod known;

use crate::code_page::CodePage;
use crate::{
    ain::Program,
    assets::{Assets, Class, Volume, classify, format},
    bootstrap::{Bootstrap, Document},
};
use anyhow::{Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
    state::ClientId,
};
use std::{collections::BTreeMap, fmt::Write};

const FILE_LIMIT: u64 = 512 * 1024 * 1024;

/// Calls of native functions the player does not answer, with how many places
/// of the script make them.
pub fn missing(program: &Program) -> Result<BTreeMap<(String, String), usize>> {
    let original = program;
    let mut program = original.clone();
    let engines = crate::library::unify(&mut program);
    let mut found: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut pc = 0;
    while (pc as usize) < program.code.len() {
        let at = program.instruction(pc)?;
        pc = at.next;
        let &[library, function] = at.arguments.as_slice() else {
            continue;
        };
        if at.name != "CALLHLL" {
            continue;
        }
        let index = usize::try_from(library).context("no such library")?;
        let library = program.libraries.get(index).context("no such library")?;
        let function = usize::try_from(function)
            .ok()
            .and_then(|i| library.functions.get(i))
            .context("no such function")?;
        if function.name == b"VIEW_SetOffsetPos" {
            // The Stoat stub cannot move the view. Report its original name.
            if engines.get(&index) != Some(&crate::library::SpriteEngine::Chipmunk)
                || function.return_kind != 0
                || !matches!(function.arguments.as_slice(), [(_, 10), (_, 10)])
            {
                let name = String::from_utf8_lossy(&original.libraries[index].name).into_owned();
                *found.entry((name, "VIEW_SetOffsetPos".into())).or_default() += 1;
            }
            continue;
        }
        let [library, function] =
            [&library.name, &function.name].map(|n| String::from_utf8_lossy(n).into_owned());
        let answered = known::KNOWN
            .iter()
            .any(|(l, names)| *l == library && names.split_whitespace().any(|n| n == function));
        if !answered {
            *found.entry((library, function)).or_default() += 1;
        }
    }
    Ok(found)
}

/// What an entry is by its first bytes.
fn kind(head: &[u8]) -> String {
    match head {
        [b'Q', b'N', b'T', ..] => "QNT".into(),
        [b'A', b'J', b'P', ..] => "AJP".into(),
        [b'P', b'M', ..] => "PMS".into(),
        [b'B', b'M', ..] => "BMP".into(),
        [0xff, 0xd8, ..] => "JPEG".into(),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', ..] => "WebP".into(),
        [b'R', b'I', b'F', b'F', ..] => "WAVE".into(),
        [b'O', b'g', b'g', b'S', ..] => "Ogg".into(),
        [a, b, c, d, ..] if [a, b, c].iter().all(|c| c.is_ascii_alphanumeric()) => {
            let last = if d.is_ascii_graphic() {
                *d as char
            } else {
                ' '
            };
            format!("{}{}{}{last}", *a as char, *b as char, *c as char)
                .trim_end()
                .into()
        }
        _ => "other".into(),
    }
}

fn read(storage: &dyn ClientStorage, name: &str) -> Result<Vec<u8>> {
    let reader = storage.open_asset(&VfsPath::new(Mount::Asset, name)?)?;
    crysirror_resource::read_all(reader.as_ref(), FILE_LIMIT)
}

/// The report on the game in this folder.
pub fn report(storage: &dyn ClientStorage) -> Result<String> {
    let mut out = String::new();
    let names = storage.list(Mount::Asset, "")?;
    let find = |wanted: &str| names.iter().find(|n| n.eq_ignore_ascii_case(wanted));
    let ini = ["System40.ini", "AliceStart.ini"]
        .into_iter()
        .find_map(find)
        .context("no System40.ini or AliceStart.ini here")?;
    let settings = Bootstrap::from_document(&Document::parse(&read(storage, ini)?)?)?;
    let [w, h] = settings.canvas;
    writeln!(
        out,
        "settings: {ini}, {w} x {h}, {} mixers",
        settings.mixers.len()
    )?;

    let code = find(&settings.program).context("the program that the settings name is not here")?;
    let mut volumes = Vec::new();
    for name in &names {
        if let Some((class, volume)) = classify(code, name) {
            writeln!(out, "archive {name}: {class:?}, {}", format(name))?;
            volumes.push(Volume {
                class,
                volume,
                source: name.clone(),
                mount: format!("{class:?}{volume}"),
            });
        }
    }
    for name in names
        .iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".afa"))
    {
        if classify(code, name).is_none() {
            writeln!(out, "archive {name}: not used")?;
        }
    }
    match Assets::load(ClientId(0), storage, &volumes, Default::default()) {
        Err(error) => writeln!(out, "archives do not open: {error:#}")?,
        Ok(assets) => entries(&assets, &mut out)?,
    }

    let program = match Program::parse(&read(storage, code)?) {
        Ok(program) => program,
        Err(error) => {
            writeln!(out, "program does not open: {error:#}")?;
            return Ok(out);
        }
    };
    writeln!(
        out,
        "program: version {}, {} functions, {} bytes of code",
        program.version,
        program.functions.len(),
        program.code.len()
    )?;
    writeln!(
        out,
        "  texts are in {}",
        if program.code_page == CodePage::Gbk {
            "GBK"
        } else {
            "Shift-JIS"
        }
    )?;
    if let Err(error) = program.validate_code_layout() {
        writeln!(out, "  the code does not decode: {error:#}")?;
        return Ok(out);
    }
    let missing = missing(&program)?;
    writeln!(
        out,
        "native functions that are called and not supported: {}",
        missing.len()
    )?;
    for ((library, function), places) in missing {
        writeln!(out, "  {library}.{function}: {places} places")?;
    }
    Ok(out)
}

fn entries(assets: &Assets, out: &mut String) -> Result<()> {
    let cx = crysirror_resource::DecodeContext::new(ClientId(0));
    for class in [
        Class::Cg,
        Class::Sound,
        Class::Voice,
        Class::Music,
        Class::Data,
        Class::Flat,
        Class::Pact,
        Class::Flash,
    ] {
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        for number in assets.numbers(class) {
            let kind = match assets.open(class, number, &cx) {
                Ok(Some(entry)) => {
                    let mut head = [0; 12];
                    let size = entry.read_at(0, &mut head).unwrap_or(0);
                    kind(&head[..size])
                }
                _ => "cannot be read".into(),
            };
            *kinds.entry(kind).or_default() += 1;
        }
        let kinds = kinds
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>();
        if !kinds.is_empty() {
            writeln!(out, "{class:?} entries: {}", kinds.join(", "))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ain::{HllFunction, Library};

    #[test]
    fn only_chipmunk_with_integer_offsets_can_move_the_view() {
        let mut program = Program {
            version: 5,
            ..Default::default()
        };
        for (name, kind) in [
            ("SACT2", 10),
            ("StoatSpriteEngine", 10),
            ("ChipmunkSpriteEngine", 10),
            ("ChipmunkSpriteEngine", 47),
        ] {
            program.code.extend([0x5a, 0]);
            program
                .code
                .extend((program.libraries.len() as i32).to_le_bytes());
            program.code.extend(0i32.to_le_bytes());
            program.libraries.push(Library {
                name: name.into(),
                functions: vec![HllFunction {
                    name: b"VIEW_SetOffsetPos".to_vec(),
                    return_kind: 0,
                    arguments: vec![(vec![], 10), (vec![], kind)],
                }],
            });
        }
        let expected = ["SACT2", "StoatSpriteEngine", "ChipmunkSpriteEngine"]
            .map(|name| ((name.into(), "VIEW_SetOffsetPos".into()), 1));
        assert_eq!(missing(&program).unwrap(), expected.into());
    }

    #[test]
    fn only_called_functions_are_reported() {
        let library = |name: &str, functions: &[&str]| Library {
            name: name.into(),
            functions: functions
                .iter()
                .map(|f| HllFunction {
                    name: (*f).into(),
                    return_kind: 0,
                    arguments: vec![],
                })
                .collect(),
        };
        let mut code = Vec::new();
        for (l, f) in [(0u32, 0u32), (1, 1), (1, 1), (1, 0)] {
            code.extend([0x5a, 0]);
            code.extend(l.to_le_bytes());
            code.extend(f.to_le_bytes());
        }
        let program = Program {
            version: 5,
            code,
            libraries: vec![
                library("StoatSpriteEngine", &["SP_SetPos", "None"]),
                library("Timer", &["Get", "Stop"]),
            ],
            ..Default::default()
        };
        let found = missing(&program).unwrap();
        assert_eq!(found, [(("Timer".into(), "Stop".into()), 2)].into());
    }
    #[test]
    fn known_names_are_written_once() {
        for (library, names) in known::KNOWN {
            let mut names = names.split_whitespace().collect::<Vec<_>>();
            let all = names.len();
            names.sort_unstable();
            names.dedup();
            assert!(all > 0 && names.len() == all, "{library}");
        }
    }
    #[test]
    fn entries_are_told_by_their_first_bytes() {
        assert_eq!(kind(b"QNT\0"), "QNT");
        assert_eq!(kind(b"RIFF\0\0\0\0WEBP"), "WebP");
        assert_eq!(
            (kind(b"ACX\0"), kind(b"ab"), kind(&[1, 2, 3, 4])),
            ("ACX".into(), "other".into(), "other".into())
        );
    }
}
