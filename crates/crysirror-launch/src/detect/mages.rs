// SPDX-License-Identifier: MPL-2.0
//! The MAGES. engine: a folder with an archive for each kind of file, of which the
//! scripts are those of the known game. The scripts archive's index and a few scripts are
//! read and nothing else. Archives stay as they are; the adapter reads parts of them.
use super::*;
use crysirror_core::state::ClientId;
use crysirror_mages::{adapter, archive, mo6tw};

struct Folder {
    dir: SourcePath,
    names: Vec<String>,
}

impl archive::Folder for Folder {
    fn names(&self) -> Result<Vec<String>> {
        Ok(self.names.clone())
    }

    fn open(&self, path: &str) -> Result<archive::Reader> {
        let path = self.dir.join(path).canonicalize()?;
        ensure!(
            path.starts_with(self.dir.canonicalize()?),
            "MAGES. file escapes the game folder"
        );
        Ok(crate::source_path::SourceFile::open(path)?.into_reader())
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(scripts) = archive::scripts(names) else {
        return Ok(None);
    };
    let folder = Folder {
        dir: dir.clone(),
        names: names.to_vec(),
    };
    // Other engines' games have CPK archives too, and other games this engine.
    match archive::Archives::open_scripts(Box::new(folder), ClientId(1)) {
        Ok(archives) if mo6tw::has_scripts(&archives) => {}
        _ => return Ok(None),
    }
    Ok(Some(Plan {
        engine: "MAGES.",
        project: project(
            name,
            adapter::CANVAS,
            adapter::ENGINE_ID,
            json!({"root": ""}),
        ),
        evidence: vec![FileEvidence {
            path: scripts.clone(),
            identity: None,
        }],
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_headers_identify_the_title_without_reading_script_bodies() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        let dir = SourcePath::local(root);
        std::fs::create_dir(root.join("Script"))?;
        let list = (0..193)
            .map(|id| format!("{id}.scx\r\n"))
            .collect::<String>();
        std::fs::write(root.join("Script.cls"), list)?;
        for name in ["BG", "CHARA", "MASK", "SYSTEM", "BGM", "SE"] {
            std::fs::write(root.join(format!("{name}.CPK")), [])?;
        }
        let names = listing(&dir)?;
        let chapter = |id: usize, count: u32| -> Result<()> {
            let mut data = b"SC3\0".to_vec();
            data.extend(20u32.to_le_bytes());
            data.extend((20 + 4 * count).to_le_bytes());
            data.extend(16u32.to_le_bytes());
            data.resize(20 + 4 * count as usize, 0);
            std::fs::write(root.join(format!("Script/{id}.scx")), data)?;
            Ok(())
        };
        for id in mo6tw::STORY.step_by(16) {
            chapter(id, 1 + u32::from(mo6tw::LINES[id]))?;
        }
        assert!(detect(&dir, &names, "game")?.is_none());
        for id in mo6tw::STORY.step_by(16).take(7) {
            chapter(id, u32::from(mo6tw::LINES[id]))?;
        }
        let plan = detect(&dir, &names, "game")?.unwrap();
        assert_eq!(plan.project["clients"][0]["adapter"], adapter::ENGINE_ID);
        assert_eq!(plan.evidence[0].path, "Script.cls");
        Ok(())
    }

    #[test]
    fn known_scripts_are_claimed_and_nothing_else() -> Result<()> {
        let list = |count| {
            (0..count)
                .map(|id| format!("{id}.scx\r\n"))
                .collect::<String>()
        };
        let cases: [(&str, &str, &str, bool); 6] = [
            ("Script.cls", &list(193), "SE.CPK", false),
            // Another game's scripts, an archive too few, and another engine's archive.
            ("SCRIPT.cls", &list(150), "SE.CPK", false),
            ("SCRIPT.cls", &list(193), "SE.dat", false),
            ("SCRIPT.CPK", "PACK", "SE.CPK", false),
            ("SCRIPT.CPK", "CPK ", "SE.CPK", false),
            ("SCRIPT.CPK", "", "SE.CPK", false),
        ];
        for (scripts, content, sounds, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::write(folder.path().join(scripts), content)?;
            // Their content does not matter and is not read.
            for other in [
                "BG.CPK",
                "CHARA.CPK",
                "MASK.CPK",
                "SYSTEM.CPK",
                "BGM.CPK",
                sounds,
            ] {
                std::fs::write(folder.path().join(other), b"")?;
            }
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(
                plan.is_some(),
                claimed,
                "{scripts} {sounds} {}",
                content.len()
            );
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], adapter::ENGINE_ID);
            serde_json::from_value::<adapter::Config>(client["config"].clone())?.validate()?;
            assert_eq!(plan.evidence[0].path, scripts);
        }
        Ok(())
    }
}
