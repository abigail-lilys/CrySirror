// SPDX-License-Identifier: MPL-2.0
//! Leaf's engines with `LSCR` scripts and, older, with `LF` scripts: a scripts archive with
//! a script that marks a known game. The archive's index and that script are read and
//! nothing else. Archives stay as they are; the adapter reads parts of them.
use super::*;
use crysirror_leaf::{
    adapter,
    files::{Files, Place},
    lf, resources,
};
use std::io::{Read, Seek, SeekFrom};

const SCRIPTS: [&str; 2] = ["script.pak", "ck-gal.pak"];
/// The archive of the older games, next to the program or in a folder of archives.
const OLDER: &str = "sdt.pak";

/// The scripts archives of a game folder.
struct Folder {
    dir: SourcePath,
    paths: Vec<String>,
}

impl Folder {
    fn path(&self, name: &str) -> Result<SourcePath> {
        let path = self.dir.join(name).canonicalize()?;
        ensure!(
            path.starts_with(self.dir.canonicalize()?),
            "Leaf archive escapes the game folder"
        );
        Ok(path)
    }
}

impl Files for Folder {
    fn paths(&self) -> &[String] {
        &self.paths
    }

    fn size(&self, name: &str) -> Result<Option<u64>> {
        let path = self.path(name)?;
        Ok(if path.is_file() {
            Some(path.metadata()?.len())
        } else {
            None
        })
    }

    fn read(&self, name: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let mut file = crate::source_path::SourceFile::open(self.path(name)?)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0; length];
        file.read_exact(&mut data)?;
        Ok(data)
    }
}

/// Use the same archive search order as Leaf's Store. Only list known
/// subdirectories, and verify their capability boundary before listing.
pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let mut scripts = Vec::new();
    let mut older = Vec::new();
    let mut collect = |prefix: &str, files: &[String]| {
        for wanted in SCRIPTS {
            if let Some(path) = find(files, wanted) {
                scripts.push(format!("{prefix}{path}"));
            }
        }
        if let Some(path) = find(files, OLDER) {
            older.push(format!("{prefix}{path}"));
        }
    };
    collect("", names);
    for sub in ["pak", "ic"] {
        if let Some(folder) = find(names, sub).filter(|f| dir.join(f).is_dir()) {
            let path = dir.join(folder).canonicalize()?;
            ensure!(
                path.starts_with(dir.canonicalize()?),
                "Leaf folder escapes the game folder"
            );
            collect(&format!("{folder}/"), &listing(&path)?);
        }
    }
    let folder = |paths| Folder {
        dir: dir.clone(),
        paths,
    };
    let found = if let Ok(Some((profile, store))) = resources::detect(Box::new(folder(scripts))) {
        profile.starts.iter().find_map(|(_, id)| {
            ["script", "ck-gal"].into_iter().find_map(|archive| {
                match store.find(archive, &format!("{id}.bnr"))? {
                    Place::Packed { archive, .. } => Some((archive.to_owned(), adapter::CANVAS)),
                    Place::Loose(_) => None,
                }
            })
        })
    } else if let Ok(Some((profile, store))) = lf::game::detect(Box::new(folder(older))) {
        match store.find("sdt", &format!("{}.sdt", profile.mark)) {
            Some(Place::Packed { archive, .. }) => {
                Some((archive.to_owned(), adapter::OLDER_CANVAS))
            }
            _ => None,
        }
    } else {
        None
    };
    let Some((scripts, canvas)) = found else {
        return Ok(None);
    };
    let config = json!({"root": "", "font": "default"});
    Ok(Some(Plan {
        engine: "Leaf",
        project: project(name, canvas, adapter::ENGINE_ID, config),
        evidence: vec![FileEvidence {
            path: scripts,
            identity: None,
        }],
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn nested_archives_cannot_escape_the_game_folder() -> Result<()> {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        std::fs::write(outside.path().join("script.pak"), b"outside")?;
        symlink(outside.path(), root.path().join("IC"))?;
        let dir = SourcePath::local(root.path());
        assert!(detect(&dir, &listing(&dir)?, "game").is_err());
        assert!(crysirror_leaf::files::Folder::open(root.path()).is_err());
        std::fs::remove_file(root.path().join("IC"))?;
        symlink(
            outside.path().join("script.pak"),
            root.path().join("script.pak"),
        )?;
        let folder = crysirror_leaf::files::Folder::open(root.path())?;
        assert!(folder.read("script.pak", 0, 1).is_err());
        Ok(())
    }

    /// A `KCAP` archive of files that are not packed.
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = b"KCAP".to_vec();
        out.extend([0; 8]);
        out.extend((files.len() as u32).to_le_bytes());
        let mut offset = 16 + files.len() * 44;
        for (name, data) in files {
            let mut entry = [0; 44];
            entry[4..4 + name.len()].copy_from_slice(name.as_bytes());
            entry[36..40].copy_from_slice(&(offset as u32).to_le_bytes());
            entry[40..].copy_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend(entry);
            offset += data.len();
        }
        files.iter().for_each(|(_, data)| out.extend(*data));
        out
    }

    #[test]
    fn known_games_are_claimed_and_nothing_else() -> Result<()> {
        let known = archive(&[("1001.bnr", b"LSCR")]);
        let cases: [(&[u8], &str, bool); 8] = [
            (&known, "Script.PAK", true),
            (&archive(&[("2001.BNR", b"LSCR")]), "script.pak", true),
            (&known, "ck-gal.pak", true),
            // Another game, another program, another archive.
            (&archive(&[("0001.bnr", b"LSCR")]), "script.pak", false),
            (&archive(&[("1001.bnr", b"SCR\0")]), "script.pak", false),
            (&known, "data.pak", false),
            // Empty, and an index that is cut off.
            (b"", "script.pak", false),
            (&known[..24], "script.pak", false),
        ];
        for (scripts, path, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::write(folder.path().join(path), scripts)?;
            // Its size does not matter and it is not read.
            std::fs::write(folder.path().join("grp.pak"), b"KCAP")?;
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{path} {scripts:x?}");
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], adapter::ENGINE_ID);
            serde_json::from_value::<adapter::Config>(client["config"].clone())?.validate()?;
            assert_eq!(plan.evidence[0].path, path);
        }
        Ok(())
    }

    #[test]
    fn introductory_chapter_under_ic_is_detected_with_its_own_evidence() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        std::fs::create_dir(root.join("IC"))?;
        std::fs::write(
            root.join("IC/Script.PAK"),
            archive(&[("1001.bnr", b"LSCR")]),
        )?;
        std::fs::write(root.join("Script.PAK"), archive(&[("0001.bnr", b"LSCR")]))?;
        let dir = SourcePath::local(root);
        let plan = detect(&dir, &listing(&dir)?, "game")?.unwrap();
        assert_eq!(plan.evidence[0].path, "IC/Script.PAK");
        assert_eq!(plan.project["canvas"], json!(adapter::CANVAS));
        Ok(())
    }

    /// An archive as the older games have it.
    fn older_archive(name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = b"KCAP".to_vec();
        let mut entry = [0; 36];
        entry[4..4 + name.len()].copy_from_slice(name.as_bytes());
        entry[28..32].copy_from_slice(&44_u32.to_le_bytes());
        entry[32..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend(1_u32.to_le_bytes());
        out.extend(entry);
        out.extend(data);
        out
    }

    #[test]
    fn older_games_have_their_own_size() -> Result<()> {
        let mut script = b"L\0F\0".to_vec();
        script.resize(1100, 0);
        let known = older_archive("EV_0301MORNING.sdt", &script);
        let cases: [(&[u8], &str, bool); 6] = [
            (&known, "SDT.PAK", true),
            (&known, "pak/sdt.pak", true),
            (&known, "pak/script.pak", false),
            // Another game with this engine, and another engine.
            (&older_archive("00001.sdt", &script), "sdt.pak", false),
            (
                &older_archive("EV_0301MORNING.sdt", b"SCR"),
                "sdt.pak",
                false,
            ),
            (&known[..30], "sdt.pak", false),
        ];
        for (scripts, path, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::create_dir(folder.path().join("pak"))?;
            std::fs::write(folder.path().join(path), scripts)?;
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{path}");
            let Some(plan) = plan else { continue };
            assert_eq!(plan.evidence[0].path, path);
            assert_eq!(plan.project["canvas"], json!([800, 600]));
        }
        Ok(())
    }
}
