// SPDX-License-Identifier: MPL-2.0
//! elf's AI5WIN and AIWIN: a script archive `MES.ARC` (or one of its other names) with
//! scripts of the engine in it, or its settings beside loose scripts. The adapter opens the
//! archives itself, so nothing is mounted.
use std::sync::Arc;

use super::*;
use crysirror_ai5win::{ENGINE_ID, services};
use crysirror_core::service::AssetReader;

/// Reuse the root listing for unsuccessful probes, including remote sources.
/// Only enumerate a subdirectory after confirming it belongs to this game.
pub(super) fn opener(
    dir: &SourcePath,
    names: &[String],
) -> impl Fn(&str) -> Option<Arc<dyn AssetReader>> + 'static {
    let dir = dir.clone();
    let names = names.to_vec();
    move |name| {
        let mut parts = name.split(['/', '\\']);
        let first = find(&names, parts.next()?)?;
        let root = dir.canonicalize().ok()?;
        let mut path = root.join(first).canonicalize().ok()?;
        if !path.starts_with(&root) {
            return None;
        }
        for part in parts {
            let children = listing(&path).ok()?;
            path = path.join(find(&children, part)?).canonicalize().ok()?;
            if !path.starts_with(&root) {
                return None;
            }
        }
        if !path.is_file() {
            return None;
        }
        Some(
            crate::source_path::SourceFile::open(path)
                .ok()?
                .into_reader(),
        )
    }
}

pub(super) fn detect(dir: &SourcePath, names: &[String], name: &str) -> Result<Option<Plan>> {
    let Some(found) = services::identify(names, opener(dir, names)) else {
        if find(names, "AI6WIN.INI").is_some()
            && crysirror_ai5win::survey::is_ai6win(
                services::listed(names, opener(dir, names)).as_ref(),
            )
        {
            anyhow::bail!(
                "Unrecognised AI6WIN edition. Use ai5win_inspect report to check its archives."
            );
        }
        return Ok(None);
    };
    let ai6 = found.game == crysirror_ai5win::profile::Game::WordsWorth;
    let nanpa = found.program.as_deref() == Some("nanpa2.exe");
    let evidence = [
        found
            .ini_name
            .as_deref()
            .unwrap_or(if nanpa { "nanpa2.exe" } else { "MES.ARC" }),
        "MES.ARC",
        "MES.DAT",
    ];
    let evidence = evidence.iter().find_map(|n| find(names, n));
    let mut config = json!({});
    if nanpa {
        config["title"] = json!("nanpa2");
    }
    if found.chinese {
        config["encoding"] = json!("gbk");
    }
    let (width, height) = found.profile.view;
    Ok(Some(Plan {
        engine: if ai6 {
            "elf AI6WIN"
        } else if nanpa {
            "elf AI5 (NANPA2)"
        } else {
            "elf AI5WIN"
        },
        project: project(name, [width as u32, height as u32], ENGINE_ID, config),
        evidence: evidence
            .map(|path| FileEvidence {
                path: path.clone(),
                identity: None,
            })
            .into_iter()
            .collect(),
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
pub(super) fn boot_fixture(archive: Vec<u8>, engine: &str) -> Result<()> {
    use crysirror_core::{service::InputFrame, state::ClientId};
    use crysirror_runtime::Runtime;
    use std::time::{Duration, Instant};
    let game = tempfile::tempdir()?;
    let saves = tempfile::tempdir()?;
    std::fs::write(game.path().join("MES.ARC"), &archive)?;
    let plan = super::detect(game.path())?;
    assert_eq!(plan.project["clients"][0]["adapter"], engine);
    let rt = Runtime::with_asset_root(
        serde_json::from_value(plan.project.clone())?,
        game.path(),
        saves.path(),
        crate::core::adapter_registry()?,
    )?;
    let mut core = crate::core::bootstrap(rt, &plan)?;
    let rt = core.rt();
    crate::core::settle_vm_preparations(rt)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while rt.host.engine.layers.get(ClientId(1), 1).is_none() {
        rt.tick(16, InputFrame::default())?;
        ensure!(
            Instant::now() < deadline,
            "{engine} fixture did not produce a layer"
        );
        std::thread::yield_now();
    }
    assert_eq!(std::fs::read(game.path().join("MES.ARC"))?, archive);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_use_the_supplied_listing_and_match_nested_names() -> Result<()> {
        let game = tempfile::tempdir()?;
        let dir = SourcePath::local(game.path());
        std::fs::create_dir(game.path().join("ElfImage"))?;
        std::fs::write(game.path().join("ElfImage/MES.ARC"), b"test")?;
        assert!(opener(&dir, &[])("elfimage/mes.arc").is_none());
        let open = opener(&dir, &listing(&dir)?);
        assert_eq!(open(r"elfimage\mes.arc").unwrap().len()?, 4);
        assert!(open("ElfImage/../MES.ARC").is_none());
        Ok(())
    }

    /// An archive with one entry of one byte, whose keys are zero.
    fn archive(name: &str) -> Vec<u8> {
        let mut out = 1u32.to_le_bytes().to_vec();
        let mut field = name.as_bytes().to_vec();
        field.resize(12, 0);
        out.extend(field);
        out.extend(1u32.to_le_bytes());
        out.extend(24u32.to_le_bytes());
        out.push(0);
        out
    }

    #[test]
    fn player_identifies_and_runs_ai5win() -> Result<()> {
        boot_fixture(archive("START.MES"), ENGINE_ID)
    }

    #[test]
    fn nanpa2_requires_a_matching_loose_layout() -> Result<()> {
        let game = tempfile::tempdir()?;
        let dir = SourcePath::local(game.path());
        let data = game.path().join("Data");
        std::fs::create_dir(&data)?;
        std::fs::write(game.path().join("NANPA2.EXE"), b"MZ")?;
        std::fs::write(data.join("elf.gp4"), [])?;
        std::fs::write(data.join("Mouse.dat"), [])?;
        let names = listing(&dir)?;
        std::fs::write(data.join("Start.MES"), [0, 0, 0, 0])?;
        assert!(detect(&dir, &names, "game")?.is_none());
        std::fs::write(data.join("Start.MES"), [2, 0, 13, 64, 54, 3, 48, 3, 0])?;
        let plan = detect(&dir, &names, "game")?.unwrap();
        assert_eq!(plan.project["canvas"], json!([640, 400]));
        assert_eq!(
            plan.project["clients"][0]["config"],
            json!({"title":"nanpa2"})
        );
        Ok(())
    }

    #[test]
    fn localized_yuno_prefers_chinese_settings_and_archive() -> Result<()> {
        let game = tempfile::tempdir()?;
        let dir = SourcePath::local(game.path());
        std::fs::write(game.path().join("AI5WIN.INI"), b"[CONFIG]\nTITLE=YU-NO\n")?;
        // GBK, with full-width Latin letters in the translated title.
        std::fs::write(game.path().join("AI5CHS.INI"),
            b"[CONFIG]\nTITLE=\xd4\xda\xca\xc0\xbd\xe7\xbe\xa1\xcd\xb7\xb8\xe8\xb3\xaa\xc1\xb5\xc7\xfa\xb5\xc4\xc9\xd9\xc5\xae\xa3\xd9\xa3\xd5\x2d\xa3\xce\xa3\xcf\n[FILE]\nbARCMES=1\nARCMESNAME=vMES.ARC\n")?;
        std::fs::write(game.path().join("vMES.ARC"), archive("START.MES"))?;
        let names = listing(&dir)?;
        let found = services::identify(&names, opener(&dir, &names)).unwrap();
        assert_eq!(found.game, crysirror_ai5win::profile::Game::Yuno);
        let plan = detect(&dir, &names, "game")?.unwrap();
        assert_eq!(plan.project["clients"][0]["config"]["encoding"], "gbk");
        Ok(())
    }

    #[test]
    fn script_archives_are_claimed_and_nothing_else() -> Result<()> {
        let settings = "[CONFIG]\r\nTITLE=ISAKU\r\n".as_bytes().to_vec();
        let cases: [(&[(&str, Vec<u8>)], bool); 5] = [
            (
                &[
                    ("mes.arc", archive("START.MES")),
                    ("AI5WIN.INI", settings.clone()),
                ],
                true,
            ),
            (&[("mes.arc", archive("START.MES"))], true),
            (&[("AI5WIN.INI", settings)], false),
            (&[("mes.arc", archive("START.TXT"))], false),
            (&[("mes.arc", b"some other data".to_vec())], false),
        ];
        for (files, claimed) in cases {
            let folder = tempfile::tempdir()?;
            for (file, data) in files {
                std::fs::write(folder.path().join(file), data)?;
            }
            let dir = SourcePath::local(folder.path());
            let plan = detect(&dir, &listing(&dir)?, "game")?;
            assert_eq!(plan.is_some(), claimed, "{}", files[0].0);
            let Some(plan) = plan else { continue };
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], ENGINE_ID);
            let config: crysirror_ai5win::Config =
                serde_json::from_value(client["config"].clone())?;
            config.validate()?;
            assert_eq!(plan.evidence.len(), 1);
        }
        Ok(())
    }
}
