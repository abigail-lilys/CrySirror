// SPDX-License-Identifier: MPL-2.0
//! Offline transfer into a fresh local player's state root. The importer runs
//! before any window, VM, or save cache exists. Only the adapter interprets
//! save bytes, and only the host chooses the destination.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const TOTAL_LIMIT: u64 = 1024 * 1024 * 1024;

fn collect(source: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        let thumb = matches!(ext, "png" | "bmp")
            && stem.len() == 4
            && stem.bytes().all(|byte| byte.is_ascii_digit());
        if !thumb && ext != "sav" {
            continue;
        }
        ensure!(
            entry.file_type()?.is_file(),
            "expected a regular file: {name}"
        );
        ensure!(files.len() < 30_003, "too many Siglus save files");
        ensure!(
            files.insert(name.clone(), entry.path()).is_none(),
            "ambiguous Siglus save name: {name}"
        );
    }
    ensure!(
        files.keys().any(|n| n.ends_with(".sav")),
        "no Siglus saves found"
    );
    Ok(files)
}

fn check_thumbnail(name: &str, data: &[u8]) -> Result<()> {
    let format = if name.ends_with(".png") {
        image::ImageFormat::Png
    } else {
        image::ImageFormat::Bmp
    };
    let reader = image::io::Reader::with_format(Cursor::new(data), format);
    let (w, h) = reader.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 16_777_216,
        "thumbnail dimensions"
    );
    let mut reader = image::io::Reader::with_format(Cursor::new(data), format);
    let mut limits = image::io::Limits::default();
    limits.max_alloc = Some(FILE_LIMIT);
    reader.limits(limits);
    reader.decode()?;
    Ok(())
}

/// Import a selected native save folder. Returns the number of files,
/// including paired thumbnails. The caller passes the new `play --data-dir`.
pub fn import(source: &Path, state: &Path) -> Result<usize> {
    let source = source.canonicalize().context("Siglus save source")?;
    let parent = state.parent().context("missing data directory parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let parent = parent.canonicalize().context("data directory parent")?;
    let state = parent.join(state.file_name().context("missing data directory name")?);
    ensure!(
        !parent.starts_with(&source),
        "destination inside Siglus save source"
    );
    ensure!(
        fs::symlink_metadata(&state).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "choose a new data directory, existing saves cannot be replaced"
    );

    let files = collect(&source)?;
    let staging = tempfile::Builder::new()
        .prefix(".crysirror-siglus-")
        .tempdir_in(&parent)?;
    let target = staging
        .path()
        .join(crate::detect::INSTALLED_GAME)
        .join("save");
    fs::create_dir_all(&target)?;
    let mut total = 0;
    let mut count = 0;
    for (name, path) in &files {
        let is_save = name.ends_with(".sav");
        if !is_save && !files.contains_key(&format!("{}.sav", &name[..4])) {
            continue;
        }
        let path = path.canonicalize()?;
        ensure!(
            path.parent() == Some(&source),
            "save escapes source: {name}"
        );
        let file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        ensure!(
            size <= FILE_LIMIT && size <= TOTAL_LIMIT - total,
            "Siglus save size limit: {name}"
        );
        let mut data = Vec::new();
        file.take(size + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == size,
            "save changed during import: {name}"
        );
        if is_save {
            crysirror_siglus_integrated::validate_native_save(name, &data)
        } else {
            check_thumbnail(name, &data)
        }
        .with_context(|| format!("invalid Siglus save file {name}"))?;
        fs::write(target.join(name), &data)?;
        count += 1;
        total += size;
    }
    // Exclusive creation prevents another import or a pre-existing game
    // from being replaced. The session sees the entire client tree at once.
    fs::create_dir(&state).context("reserve a fresh data directory")?;
    if let Err(error) = fs::rename(staging.path(), state.join("siglus")) {
        let _ = fs::remove_dir(&state);
        return Err(error).context("publish Siglus saves");
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_broken_files_and_preserves_existing_state() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("savedata_zh");
        let state = root.path().join("state");
        fs::create_dir(&source)?;
        for name in [
            "0000.sav",
            "read.sav",
            "global.sav",
            "config.sav",
            "other.sav",
        ] {
            fs::write(source.join(name), [0u8; 16])?;
            let error = import(&source, &state).unwrap_err();
            assert!(error.to_string().contains(name), "{error:#}");
            assert!(!state.exists());
            assert_eq!(fs::read_dir(root.path())?.count(), 1);
            fs::remove_file(source.join(name))?;
        }
        fs::create_dir(&state)?;
        fs::write(state.join("other"), b"preserve")?;
        assert!(import(&source, &state).is_err());
        assert_eq!(fs::read(state.join("other"))?, b"preserve");
        assert!(import(&source, &source.join("nested")).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_slots() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("savedata_zh");
        fs::create_dir(&source)?;
        fs::write(root.path().join("external"), b"outside")?;
        std::os::unix::fs::symlink(root.path().join("external"), source.join("0000.sav"))?;
        let err = import(&source, &root.path().join("state")).unwrap_err();
        assert!(err.to_string().contains("regular file"));
        Ok(())
    }

    #[test]
    #[ignore = "isolated copy of Summer Pockets savedata_zh"]
    fn summer_pockets_import_preserves_native_bytes_and_stages_all_files() -> Result<()> {
        let fixture =
            PathBuf::from(std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("save fixture")?);
        let root = tempfile::tempdir()?;
        let source = root.path().join("savedata_zh");
        let state = root.path().join("state");
        fs::create_dir(&source)?;
        let names = ["0000.png", "0000.sav", "config.sav", "read.sav"];
        for name in names {
            fs::copy(fixture.join(name), source.join(name))?;
        }
        fs::write(source.join("window.ini"), b"ignore")?;
        assert_eq!(import(&source, &state)?, names.len());
        let target = state.join("siglus/local-installed/save");
        assert_eq!(fs::read_dir(&target)?.count(), names.len());
        for name in names {
            assert!(fs::read(target.join(name))? == fs::read(fixture.join(name))?);
        }
        assert!(import(&source, &state).is_err());
        let second = root.path().join("second");
        for name in names {
            let path = source.join(name);
            let data = fs::read(&path)?;
            fs::write(&path, &data[..data.len() / 2])?;
            let err = import(&source, &second).unwrap_err();
            assert!(err.to_string().contains(name), "{err:#}");
            assert!(!second.exists());
            fs::write(&path, data)?;
        }
        assert_eq!(fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }
}
