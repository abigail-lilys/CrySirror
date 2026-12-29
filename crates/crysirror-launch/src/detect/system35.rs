// SPDX-License-Identifier: MPL-2.0
//! AliceSoft System 3.5 to 3.9: a scenario archive `*SA.ALD` whose first entry is a page
//! of these engines. System 4 games are recognised before. The adapter opens the
//! archives itself, so nothing is mounted.
use super::*;
use crysirror_system35::{ENGINE_ID, io::Kind, layout};

const CANVAS: [u32; 2] = [640, 480];

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    for root in std::iter::once("").chain(find(names, "GAMEDATA").map(String::as_str)) {
        let folder = dir.join(root).canonicalize()?;
        ensure!(
            folder.starts_with(dir.canonicalize()?),
            "System 3.5 game folder escapes the selected one"
        );
        if !folder.is_dir() {
            continue;
        }
        let Some(files) = layout::Layout::scan(listing(&folder)?.iter().map(String::as_str)) else {
            continue;
        };
        let Some(scenario) = files
            .volumes
            .iter()
            .find(|v| v.kind == Kind::Scenario && v.number == 0)
        else {
            continue;
        };
        let path = folder.join(&scenario.name).canonicalize()?;
        ensure!(
            path.starts_with(&folder),
            "System 3.5 scenario archive escapes the game folder"
        );
        let reader = crate::source_path::SourceFile::open(path)?.into_reader();
        if !layout::has_scenario(|at, out| {
            crysirror_resource::read_exact_at(reader.as_ref(), at, out).is_ok()
        }) {
            continue;
        }
        let evidence = if root.is_empty() {
            scenario.name.clone()
        } else {
            format!("{root}/{}", scenario.name)
        };
        return Ok(Some(Plan {
            engine: "AliceSoft System 3.5",
            project: project(name, CANVAS, ENGINE_ID, json!({"root": root})),
            evidence: vec![FileEvidence {
                path: evidence,
                identity: None,
            }],
            profiles: Default::default(),
            mounts: Vec::new(),
        }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive with one entry of the given first bytes.
    fn archive(tag: &[u8]) -> Vec<u8> {
        let mut data = vec![1, 0, 0, 2, 0, 0, 3, 0, 0];
        data.resize(256, 0);
        data.extend([1, 1, 0]);
        data.resize(512, 0);
        data.extend(32u32.to_le_bytes());
        data.extend(16u32.to_le_bytes());
        data.resize(512 + 32, 0);
        data.extend_from_slice(tag);
        data.resize(768, 0);
        data
    }

    #[test]
    fn system39_loose_data_file_does_not_hide_the_scenario() -> Result<()> {
        let folder = tempfile::tempdir()?;
        std::fs::write(folder.path().join("sampleSA.ALD"), archive(b"S380"))?;
        std::fs::write(folder.path().join("DATA"), [0, 0, 21, 0])?;
        let plan = super::super::detect(folder.path())?;
        assert_eq!(plan.project["clients"][0]["adapter"], ENGINE_ID);
        Ok(())
    }

    #[test]
    fn scenario_archives_are_claimed_and_nothing_else() -> Result<()> {
        let cases: [(&str, &[u8], bool); 6] = [
            ("鬼畜王SA.ALD", b"S350", true),
            ("ADISK.ALD", b"S360", true),
            ("GAMEDATA/ransa.ald", b"S380", true),
            ("gameSA.ald", b"\0\0\0\0", false),
            ("gameGA.ald", b"S350", false),
            ("gameSB.ald", b"S350", false),
        ];
        for (file, tag, claimed) in cases {
            let folder = tempfile::tempdir()?;
            std::fs::create_dir(folder.path().join("GAMEDATA"))?;
            std::fs::write(folder.path().join(file), archive(tag))?;
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{file}");
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], ENGINE_ID);
            let config: crysirror_system35::Config =
                serde_json::from_value(client["config"].clone())?;
            config.validate()?;
            assert_eq!(config.root, file.rsplit_once('/').map_or("", |f| f.0));
            assert_eq!(plan.evidence[0].path, file);
        }
        // An archive cut short is no game.
        assert!(!layout::has_scenario(|_, _| false));
        Ok(())
    }
}
