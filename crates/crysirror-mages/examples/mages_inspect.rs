// SPDX-License-Identifier: MPL-2.0
//! `mages_inspect report GAME_DIR [FRAMES]` checks an owned copy: which files there are
//! and whether they decode, and how far the story runs when keys are pressed by chance,
//! with the instructions that it used and everything that was left out. None of the
//! game's text is printed, and nothing is written to the game folder.
//!
//! `mages_inspect extract GAME_DIR ARCHIVE NUMBER OUT` writes one file, unpacked, for
//! example `BG 12 bg.dds`.
use anyhow::{Context, Result, bail};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_mages::{
    archive::{ARCHIVES, Archives, Folder, Reader},
    files::Files,
    survey,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Frames of each run: more than the whole story takes when text is skipped.
const FRAMES: usize = 1_000_000;
const RUNS: u32 = 4;

struct Disk(PathBuf);

struct DiskFile(Mutex<File>, u64);

impl Folder for Disk {
    fn names(&self) -> Result<Vec<String>> {
        let entries = std::fs::read_dir(&self.0).with_context(|| self.0.display().to_string())?;
        entries
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect()
    }

    fn open(&self, path: &str) -> Result<Reader> {
        let path = self.0.join(path);
        let file = File::open(&path).with_context(|| path.display().to_string())?;
        let size = file.metadata()?.len();
        Ok(Arc::new(DiskFile(Mutex::new(file), size)))
    }
}

impl AssetReader for DiskFile {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.1)
    }

    fn read_at(&self, offset: u64, output: &mut [u8]) -> crysirror_core::Result<usize> {
        let failed = |error: std::io::Error| crysirror_core::Error::Io(error.to_string());
        let mut file = self.0.lock().unwrap_or_else(|error| error.into_inner());
        file.seek(SeekFrom::Start(offset)).map_err(failed)?;
        file.read(output).map_err(failed)
    }
}

fn open(folder: &str) -> Result<Arc<Archives>> {
    let archives = Archives::open(Box::new(Disk(folder.into())), ClientId(0))?;
    Ok(Arc::new(archives))
}

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["report", folder, ref rest @ ..] => {
            let frames = match rest {
                [] => FRAMES,
                [frames, ..] => frames.parse().context("FRAMES")?,
            };
            let archives = open(folder)?;
            let mut out = String::new();
            survey::files(&archives, &mut out)?;
            print!("{out}");
            for seed in 1..=RUNS {
                let mut out = String::new();
                survey::play(&archives, seed, frames, &mut out)?;
                print!("{out}");
            }
        }
        ["extract", folder, archive, number, out] => {
            let (mount, _) = ARCHIVES
                .into_iter()
                .find(|(_, stem)| stem.eq_ignore_ascii_case(archive))
                .context("no such archive")?;
            let data = open(folder)?.read(mount, number.parse()?)?;
            std::fs::write(out, data)?;
        }
        _ => bail!("mages_inspect report GAME_DIR [FRAMES] | extract GAME_DIR ARCHIVE NUMBER OUT"),
    }
    Ok(())
}
