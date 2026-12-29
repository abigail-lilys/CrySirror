//! `system3_inspect report GAME_DIR [STEPS [ENCODING [TITLE]]]` checks an owned
//! copy: which title it is, which files decode, and how far the script runs
//! when keys are pressed by chance, with every command that was left out. None
//! of the game's text is printed, and nothing is written.
//!
//! `system3_inspect extract GAME_DIR FILE NUMBER OUT` writes one entry as it is
//! stored, for example `ACG.DAT 12 picture`. Numbers start at one.
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use crysirror_system3::services::Assets;
use crysirror_system3::{Config, Files, survey};
use crysirror_system35::survey::GameFolder;

const STEPS: usize = 200_000;
const RUNS: u32 = 4;

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let open = |folder: &str| Assets::open(Arc::new(GameFolder(folder.into())), "").map(Rc::new);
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
            if let Some(title) = rest.get(2) {
                config.title = Some((*title).into());
            }
            let (title, encoding) = (config.known_title()?, config.text()?);
            let assets = open(folder)?;
            let mut out = String::new();
            let title = survey::files(&assets, title, encoding, &mut out)?;
            print!("{out}");
            for seed in 1..=RUNS {
                let mut out = String::new();
                survey::play(assets.clone(), title, encoding, seed, steps, &mut out)?;
                print!("{out}");
            }
        }
        ["extract", folder, file, number, out] => {
            let number: usize = number.parse().context("NUMBER")?;
            let data = open(folder)?.page(file, number).context("no such entry")?;
            std::fs::write(out, data)?;
        }
        _ => bail!(
            "system3_inspect report GAME_DIR [STEPS [ENCODING [TITLE]]] | extract GAME_DIR FILE NUMBER OUT"
        ),
    }
    Ok(())
}
