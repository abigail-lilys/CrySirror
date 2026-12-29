// Localization pack support adapted from SpellingDragon, CrySirror PR #92.
//! Siglus localized scene selection. The caller owns path resolution and I/O.
//! A translation changes the active scene pack only, never the base identity.
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub const BASE: &str = "Scene.pck";
pub const PATCH: &str = "Scene-loc.pck";
/// Localized scene/config pairs in directory preference order.
pub const LOCALIZED_PAIRS: [(&str, &str); 2] = [
    ("SceneZH.pck", "GameexeZH.dat"),
    ("SceneEN.pck", "GameexeEN.dat"),
];
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct ScenePacks {
    pub base: PathBuf,
    pub active: PathBuf,
}

/// Match Windows filenames on case-sensitive providers. As in the native
/// resolver, prefer an exact match and reject an ambiguous folded name.
pub fn lookup<'a>(files: &'a [String], wanted: &str) -> Result<Option<&'a str>> {
    if let Some(exact) = files.iter().find(|file| file.as_str() == wanted) {
        return Ok(Some(exact));
    }
    let mut matches = files
        .iter()
        .filter(|file| file.eq_ignore_ascii_case(wanted));
    let first = matches.next();
    ensure!(
        matches.next().is_none(),
        "ambiguous Siglus pack name {wanted}"
    );
    Ok(first.map(String::as_str))
}

/// Resolve siblings through the same provider. Even explicit patch selections
/// require the base pack. A custom scene name opts out of this convention.
pub fn load<R: Read + Seek>(
    configured: &Path,
    mut lookup: impl FnMut(&Path) -> Result<Option<PathBuf>>,
    mut open: impl FnMut(&Path) -> Result<R>,
) -> Result<ScenePacks> {
    let leaf = configured
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid Siglus scene path")?;
    let explicit = leaf.eq_ignore_ascii_case(PATCH);
    let selected =
        lookup(configured)?.with_context(|| format!("Siglus scene pack {leaf} missing"))?;
    let (base, patch) = if explicit {
        (
            lookup(&selected.with_file_name(BASE))?
                .context("Siglus Scene-loc.pck requires the base Scene.pck")?,
            Some(selected),
        )
    } else if leaf.eq_ignore_ascii_case(BASE) {
        let patch =
            lookup(&selected.with_file_name(PATCH)).context("resolve Siglus Scene-loc.pck")?;
        (selected, patch)
    } else {
        (selected, None)
    };
    let active = if let Some(path) = patch {
        open(&path)
            .and_then(validate)
            .context("Siglus Scene-loc.pck override is invalid")?;
        path
    } else {
        base.clone()
    };
    Ok(ScenePacks { base, active })
}

/// Check the fixed 23-word pack header and the complete scene index before
/// switching packs. Stream only the index, even on a remote source.
pub fn validate(file: impl Read + Seek) -> Result<()> {
    inspect_index(file).map(|_| ())
}

/// Validate a localized release before handing the pair to the VM. Plain text
/// Gameexe files have no binary mode word. No scene payload is needed here.
pub fn validate_localized(
    file: impl Read + Seek,
    game: &[u8],
    has_title_key: bool,
) -> Result<()> {
    let protected_scene = inspect_index(file).context("invalid Siglus scene index")?;
    let protected_game = game.starts_with(&[0, 0, 0, 0, 1, 0, 0, 0]);
    ensure!(
        has_title_key || !(protected_scene || protected_game),
        "protected Siglus release requires an authorized key.toml for this edition"
    );
    Ok(())
}

/// Returns whether the pack header declares title-specific protection.
fn inspect_index(mut file: impl Read + Seek) -> Result<bool> {
    let len = file.seek(SeekFrom::End(0))?;
    ensure!(len <= MAX_BYTES as u64, "scene pack exceeds size limit");
    file.rewind()?;
    let mut header = [0u8; 92];
    file.read_exact(&mut header)
        .context("truncated scene pack header")?;
    let signed = &header[..8] == b"pack_scn";
    if signed {
        header.copy_within(8.., 0);
        file.read_exact(&mut header[84..])
            .context("truncated signed scene header")?;
    }
    let field = |i: usize| i32::from_le_bytes(header[4 * i..4 * i + 4].try_into().unwrap());
    let header_size = field(0);
    let header_end = header_size as i64 + if signed { 8 } else { 0 };
    ensure!(
        header_size >= 92 && header_end <= len as i64,
        "invalid scene header size"
    );
    let (index, count, data, scenes) = (field(17), field(18), field(19), field(20));
    ensure!(count >= 0 && scenes >= 0, "negative scene count");
    let count = count.max(scenes) as u64;
    ensure!(
        count > 0 && i64::from(index) >= header_end && index as u64 + count * 8 <= len,
        "invalid scene index"
    );
    ensure!(
        i64::from(data) >= header_end
            && data as u64 <= len
            && data as u64 >= index as u64 + count * 8,
        "invalid scene data offset"
    );
    file.seek(SeekFrom::Start(index as u64))?;
    let mut input = BufReader::new(file.take(count * 8));
    let mut populated = false;
    for i in 0..count {
        let mut pair = [0; 8];
        input.read_exact(&mut pair)?;
        let offset = i32::from_le_bytes(pair[..4].try_into().unwrap());
        let size = i32::from_le_bytes(pair[4..].try_into().unwrap());
        if size == 0 {
            continue;
        }
        ensure!(
            size > 0 && offset >= 0 && data as u64 + offset as u64 + size as u64 <= len,
            "scene {i} exceeds pack bounds"
        );
        populated = true;
    }
    ensure!(populated, "empty scene pack");
    Ok(field(21) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn pack(signature: bool) -> Vec<u8> {
        let mut bytes = if signature {
            b"pack_scn".to_vec()
        } else {
            vec![]
        };
        let start = bytes.len() as i32;
        let mut words = [0i32; 27];
        words[0] = 92;
        words[17..21].copy_from_slice(&[start + 92, 2, start + 108, 2]);
        // First scene absent, second populated.
        words[26] = 1;
        bytes.extend(words.into_iter().flat_map(i32::to_le_bytes));
        bytes.push(1);
        bytes
    }

    #[test]
    fn exact_spelling_precedes_unambiguous_case_folding() {
        let files = ["SCENE-LOC.PCK".into(), "scene-loc.pck".into()];
        assert!(lookup(&files, PATCH).is_err());
        assert_eq!(
            lookup(&files, "SCENE-LOC.PCK").unwrap(),
            Some("SCENE-LOC.PCK")
        );
        assert_eq!(lookup(&files[..1], PATCH).unwrap(), Some("SCENE-LOC.PCK"));
    }

    #[test]
    fn optional_signature_and_sparse_indices() {
        for signed in [false, true] {
            validate(Cursor::new(pack(signed))).unwrap();
        }
    }

    #[test]
    fn invalid_ranges_and_empty_packs_are_rejected() {
        for (word, value) in [
            (0, 91i32),
            (17, 88),
            (18, -1),
            (19, -1),
            (19, 92),
            (20, i32::MAX),
            (25, -1),
            (26, 0),
            (26, -1),
            (26, 2),
        ] {
            let mut data = pack(false);
            data[word * 4..word * 4 + 4].copy_from_slice(&value.to_le_bytes());
            assert!(
                validate(Cursor::new(data)).is_err(),
                "word {word} = {value}"
            );
        }
    }

    #[test]
    fn lookup_and_io_stay_with_selected_provider_and_folder() {
        let files = ["ep/scene.PCK", "ep/SCENE-loc.pck", "ep/Custom.pck"];
        let lookup = |p: &Path| {
            Ok(files
                .iter()
                .find(|n| p.as_os_str().eq_ignore_ascii_case(std::ffi::OsStr::new(*n)))
                .map(PathBuf::from))
        };
        let open = |p: &Path| {
            assert_eq!(p, Path::new(files[1]));
            Ok(Cursor::new(pack(false)))
        };
        for name in ["ep/Scene.pck", "ep/Scene-loc.pck"] {
            let packs = load(Path::new(name), lookup, open).unwrap();
            assert_eq!(packs.base, Path::new(files[0]));
            assert_eq!(packs.active, Path::new(files[1]));
        }
        let custom = load(
            Path::new(files[2]),
            lookup,
            |_| -> Result<Cursor<Vec<u8>>> { panic!("unexpected patch read") },
        )
        .unwrap();
        assert_eq!(custom.active, custom.base);
        assert!(
            load(
                Path::new(files[1]),
                |p| Ok((p == Path::new(files[1])).then(|| p.to_owned())),
                open
            )
            .is_err()
        );
        let err = load(
            Path::new(files[0]),
            lookup,
            |_| -> Result<Cursor<Vec<u8>>> { anyhow::bail!("provider unavailable") },
        )
        .unwrap_err();
        assert!(err.to_string().contains(PATCH));
        assert_eq!(err.root_cause().to_string(), "provider unavailable");
    }
}
