//! `system35_inspect report GAME_DIR [STEPS [ENCODING [QUIRK]]]` checks an
//! owned copy: which files decode, and how far the script runs when keys are
//! pressed by chance, with every command that was left out. None of the game's
//! text is printed, and nothing is written.
//!
//! `system35_inspect extract GAME_DIR FAMILY NUMBER OUT` writes one entry as it
//! is stored, for example `G 12 picture.qnt`. Numbers start at one.
use std::fs;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use crysirror_core::state::ClientId;
use crysirror_system35::io::{GameFiles, Kind};
use crysirror_system35::services::Assets;
use crysirror_system35::{Config, survey};

const STEPS: usize = 200_000;
const RUNS: u32 = 4;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let open = |folder: &str| {
        Assets::open(Arc::new(survey::GameFolder(folder.into())), "", ClientId(0)).map(Rc::new)
    };
    match arguments[..] {
        ["report", folder, ref rest @ ..] => {
            let steps = rest
                .first()
                .map_or(Ok(STEPS), |s| s.parse())
                .context("STEPS")?;
            let mut config = Config::default();
            if let Some(encoding) = rest.get(1) {
                config.encoding = (*encoding).into();
            }
            if let Some(quirk) = rest.get(2) {
                config.quirk = Some((*quirk).into());
            }
            config.validate()?;
            let assets = open(folder)?;
            let mut out = String::new();
            survey::files(&assets, &mut out)?;
            print!("{out}");
            for seed in 1..=RUNS {
                let mut out = String::new();
                survey::play(
                    assets.clone(),
                    config.text()?,
                    config.known_quirk()?,
                    seed,
                    steps,
                    &mut out,
                )?;
                print!("{out}");
            }
        }
        ["extract", folder, family, number, out] => {
            let kind = match family.to_ascii_uppercase().as_str() {
                "S" => Kind::Scenario,
                "G" => Kind::Graphics,
                "W" => Kind::Wave,
                "M" => Kind::Midi,
                "D" => Kind::Data,
                "R" => Kind::Resource,
                "B" => Kind::Music,
                _ => bail!("FAMILY is one of S G W M D R B"),
            };
            let number: usize = number.parse().context("NUMBER")?;
            let no = number.checked_sub(1).context("numbers start at one")?;
            let data = open(folder)?.read(kind, no).context("no such entry")?;
            fs::write(out, data)?;
        }
        _ => bail!(
            "system35_inspect report GAME_DIR [STEPS [ENCODING [QUIRK]]] | extract GAME_DIR FAMILY NUMBER OUT"
        ),
    }
    Ok(())
}
