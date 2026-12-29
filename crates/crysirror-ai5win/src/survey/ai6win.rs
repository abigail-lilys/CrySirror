//! Resource inspection for the counted-archive AI6WIN layout. The archive
//! scheme alone is ambiguous (the animated edition of Kisaku also uses it).
use super::*;
use crate::files::Archive;
use crate::formats::{archive::Scheme, lzss};

use anyhow::{Context, ensure};

use crate::ai6::{filename, settings};

/// Recognise the script archive and startup entry without claiming an AI5WIN VM.
pub fn is_ai6win(folder: &dyn Folder) -> bool {
    settings(folder).is_some()
}

pub(super) fn report(folder: &dyn Folder, out: &mut String) -> Result<()> {
    let ini = settings(folder).context("invalid AI6WIN startup settings")?;
    writeln!(
        out,
        "AI6WIN resources only, {}x{}, startup {}",
        ini.number("DISPLAY", "WIDTH").unwrap_or_default(),
        ini.number("DISPLAY", "HEIGHT").unwrap_or_default(),
        filename(&ini, "SCRIPT", "STARTUP").unwrap_or_default()
    )?;
    for section in [
        "SCRIPT", "DATA", "LAYER", "MUSIC", "EFFECT", "VOICE", "MOVIE",
    ] {
        if ini.get(section, "FILE").is_none() {
            continue;
        }
        let name = filename(&ini, section, "FILE").context("invalid AI6WIN archive name")?;
        let a = Archive::open(folder, name).with_context(|| format!("cannot read {name}"))?;
        ensure!(
            a.index.scheme == Scheme::Counted,
            "unexpected index for {name}"
        );
        let source = folder.open(name).context("missing archive")?;
        let mut totals = BTreeMap::<String, usize>::new();
        for e in &a.index.entries {
            let path = String::from_utf8_lossy(&e.name);
            let extension = path
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            let label = match section {
                "SCRIPT" | "DATA" => {
                    let raw = a.read(e).with_context(|| format!("cannot read {path}"))?;
                    let size = e.full as usize;
                    ensure!(size <= 64 * 1024 * 1024, "oversized {path}");
                    if ini.number(section, "ENCODE") == Some(1) {
                        let (decoded, read) = lzss::unpack(&raw, size + 1);
                        ensure!(
                            decoded.len() == size && read == raw.len(),
                            "invalid LZSS size in {path}"
                        );
                    } else {
                        ensure!(size == raw.len(), "unexpected stored length in {path}");
                    }
                    extension
                }
                "LAYER" => {
                    let raw = a.read(e).with_context(|| format!("cannot read {path}"))?;
                    ensure!(raw.starts_with(b"AKB "), "unknown layer format in {path}");
                    picture::decode(picture::Kind::Akb, &raw, false)
                        .map_err(|s| anyhow::anyhow!("{path}: {s}"))?;
                    "AKB".to_owned()
                }
                _ => {
                    let mut head = [0; 4];
                    ensure!(
                        e.size >= 4 && source.read_at(e.at.into(), &mut head),
                        "short header in {path}"
                    );
                    match &head {
                        b"OggS" | b"RIFF" | b"VSD1" => String::from_utf8_lossy(&head).into_owned(),
                        _ => anyhow::bail!("unknown media header in {path}"),
                    }
                }
            };
            *totals.entry(label).or_default() += 1;
        }
        let check = match section {
            "SCRIPT" | "DATA" => "lengths",
            "LAYER" => "decoded",
            _ => "headers",
        };
        writeln!(
            out,
            "{name} ({} {check}): {totals:?}",
            a.index.entries.len()
        )?;
    }
    Ok(())
}
