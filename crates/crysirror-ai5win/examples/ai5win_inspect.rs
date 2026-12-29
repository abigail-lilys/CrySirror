//! `ai5win_inspect report GAME_DIR [STEPS [ENCODING [TITLE]]]` checks an owned
//! copy: which title it is, which files decode, and how far the script runs
//! when keys are pressed by chance, with every call that was left out. None
//! of the game's text is printed, and nothing is written.
//!
//! `ai5win_inspect extract GAME_DIR ARCHIVE NAME OUT` writes one entry as it
//! is stored, for example `MES.ARC START.MES start.bin`.
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use crysirror_ai5win::files::{Archive, Folder};
use crysirror_ai5win::services::Assets;
use crysirror_ai5win::{Config, survey};
use crysirror_system35::io::Encoding;
use crysirror_system35::survey::GameFolder;

const STEPS: usize = 200_000;
const RUNS: u32 = 4;

fn open(folder: &str, encoding: Encoding) -> Result<Rc<dyn Folder>> {
    Assets::open(Arc::new(GameFolder(folder.into())), "", encoding)
}

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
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
            config.title = rest.get(2).map(|t| (*t).into());
            let (game, encoding) = (config.game()?, config.text()?);
            let mut source = open(folder, encoding)?;
            if game.is_none() && survey::is_ai6win(source.as_ref()) {
                let mut out = String::new();
                survey::files(source, None, &mut out)?;
                print!("{out}");
                return Ok(());
            }
            let mut encoding = encoding;
            if rest.get(1).is_none()
                && crysirror_ai5win::services::open(source.clone(), game)?
                    .0
                    .chinese
            {
                encoding = Encoding::Gbk;
                source = open(folder, encoding)?;
            }
            let folder = source;
            let mut out = String::new();
            survey::files(folder.clone(), game, &mut out)?;
            print!("{out}");
            for seed in 1..=RUNS {
                let mut out = String::new();
                survey::play(folder.clone(), game, encoding, seed, steps, &mut out)?;
                print!("{out}");
            }
        }
        ["extract", folder, archive, name, out] => {
            let folder = open(folder, Encoding::Sjis)?;
            let archive = Archive::open(folder.as_ref(), archive).context("no such archive")?;
            let entry = archive
                .index
                .find(name.as_bytes())
                .context("no such entry")?;
            std::fs::write(
                out,
                archive.read(entry).context("the entry cannot be read")?,
            )?;
        }
        _ => bail!(
            "ai5win_inspect report GAME_DIR [STEPS [ENCODING [TITLE]]] | extract GAME_DIR ARCHIVE NAME OUT"
        ),
    }
    Ok(())
}
