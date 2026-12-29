//! `system4_inspect GAME_DIR` checks an owned copy: which archives open, what
//! kinds of files they hold, and which native functions its program calls that
//! the player does not have. None of the game's text is printed, and nothing
//! is written.
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{AssetReader, ClientStorage, StorageMetadata};
use crysirror_core::{Error, Result as CoreResult};

/// The game folder, only for reading.
struct Disk(PathBuf);

struct DiskFile(Mutex<File>, u64);

fn failed(error: std::io::Error) -> Error {
    Error::Io(error.to_string())
}

impl AssetReader for DiskFile {
    fn len(&self) -> CoreResult<u64> {
        Ok(self.1)
    }
    fn read_at(&self, offset: u64, output: &mut [u8]) -> CoreResult<usize> {
        let mut file = self.0.lock().unwrap_or_else(|e| e.into_inner());
        file.seek(SeekFrom::Start(offset)).map_err(failed)?;
        file.read(output).map_err(failed)
    }
}

impl ClientStorage for Disk {
    fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
        fs::read(self.0.join(path.relative())).map_err(failed)
    }
    fn open_read(&self, path: &VfsPath) -> CoreResult<Arc<dyn AssetReader>> {
        let file = File::open(self.0.join(path.relative())).map_err(failed)?;
        let size = file.metadata().map_err(failed)?.len();
        Ok(Arc::new(DiskFile(Mutex::new(file), size)))
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
        Err(Error::Unsupported("the game folder is only read"))
    }
    fn remove(&self, _: &VfsPath) -> CoreResult<()> {
        Err(Error::Unsupported("the game folder is only read"))
    }
    fn list(&self, _: Mount, dir: &str) -> CoreResult<Vec<String>> {
        let entries = fs::read_dir(self.0.join(dir)).map_err(failed)?;
        entries
            .map(|e| {
                Ok(e.map_err(failed)?
                    .file_name()
                    .to_string_lossy()
                    .into_owned())
            })
            .collect()
    }
    fn metadata(&self, _: Mount, _: &str) -> CoreResult<Option<StorageMetadata>> {
        Ok(None)
    }
}

fn main() -> Result<()> {
    let folder = PathBuf::from(std::env::args_os().nth(1).context("system4_inspect GAME_DIR")?);
    // Later games keep everything one folder down.
    let inner = folder.join("GAMEDATA");
    let folder = if inner.is_dir() { inner } else { folder };
    print!("{}", crysirror_system4::survey::report(&Disk(folder))?);
    Ok(())
}
