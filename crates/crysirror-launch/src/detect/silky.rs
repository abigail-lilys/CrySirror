use super::*;
use crysirror_silky::fuyukuru;
use std::io::Read;

fn reviewed_file(dir: &SourcePath, name: &str, limit: u64) -> Result<Vec<u8>> {
    let file = dir.join(name).canonicalize()?;
    ensure!(
        file.starts_with(dir.canonicalize()?),
        "Silky file escapes source root"
    );
    let mut file = crate::source_path::SourceFile::open(file)?;
    let mut data = Vec::new();
    file.by_ref().take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Silky metadata budget");
    Ok(data)
}

fn check_archive(root: &SourcePath, source: &str) -> Result<()> {
    let file = root.join(source).canonicalize()?;
    ensure!(file.starts_with(root), "Silky archive escapes source root");
    ensure!(file.is_file(), "Silky archive is not a file: {source}");
    Ok(())
}

pub(super) fn detect(
    dir: &SourcePath,
    names: &[String],
    name: &str,
    selected: Option<&str>,
) -> Result<Option<Plan>> {
    let Some(executable) = ["kimaten_patch.exe", fuyukuru::JAPANESE, fuyukuru::RETAIL]
        .into_iter()
        .filter(|wanted| selected.is_none_or(|s| s.eq_ignore_ascii_case(wanted)))
        .find_map(|wanted| find(names, wanted))
    else {
        return Ok(None);
    };
    let root = dir.canonicalize()?;
    let bytes = reviewed_file(dir, executable, 8 << 20)?;
    let second = fuyukuru::matches_name(executable);
    let profile = if second {
        fuyukuru::verify(executable, &bytes)?;
        for file in ["upd_jp.arc", "update.arc"] {
            if let Some(found) = find(names, file) {
                ensure!(
                    reviewed_file(dir, found, 4)? == [0; 4],
                    "unreviewed Silky overlay {found}"
                );
            }
        }
        fuyukuru::PROFILE
    } else {
        crysirror_silky::verify_executable(&bytes)?;
        "kimaten-patch-title"
    };

    let mut mounts = Vec::new();
    for stem in [
        "script", "layer", "data", "music", "effect", "voice", "movie",
    ] {
        let archive = format!("{stem}.arc");
        if !second && stem == "movie" && find(names, &archive).is_none() {
            continue;
        }
        let source =
            find(names, &archive).with_context(|| format!("Silky title requires {archive}"))?;
        check_archive(&root, source)?;
        let source = if second
            && stem == "script"
            && fuyukuru::needs_update(&reviewed_file(dir, source, 4 << 20)?)?
        {
            ensure!(
                executable.eq_ignore_ascii_case(fuyukuru::JAPANESE),
                "official 1.01 script.arc required"
            );
            let update = reviewed_file(dir, fuyukuru::UPDATE, 4 << 20)
                .context("reviewed Fuyukuru 1.01 replacement script.arc required")?;
            ensure!(
                !fuyukuru::needs_update(&update)?,
                "expected 1.01 replacement"
            );
            fuyukuru::UPDATE.to_owned()
        } else {
            source.clone()
        };
        mounts.push(ArchiveMount {
            source,
            target: format!("silky/{stem}"),
            fallback: false,
            options: json!({"format":"silky/arc"}),
        });
    }
    let mut project = project(
        name,
        [1280, 720],
        "silky",
        json!({"profile":profile,"executable":executable}),
    );
    if second {
        project["clients"][0]["game"] = json!("silky-fuyukuru-101");
    }
    Ok(Some(Plan {
        engine: "Silky",
        project,
        profiles: Default::default(),
        mounts,
        evidence: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_metadata_is_bounded_and_cannot_leave_the_installation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = tmp.path().join("game");
        std::fs::create_dir(&game)?;
        std::fs::write(tmp.path().join("script.arc"), [0; 4])?;
        std::fs::write(game.join("update.arc"), [0; 5])?;
        let root = SourcePath::local(&game);
        assert!(reviewed_file(&root, "../script.arc", 4).is_err());
        assert!(reviewed_file(&root, "update.arc", 4).is_err());
        assert_eq!(reviewed_file(&root, "update.arc", 5)?, [0; 5]);
        Ok(())
    }

    #[test]
    fn directory_cannot_stand_in_for_a_required_archive() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = tmp.path();
        std::fs::create_dir(game.join("voice.arc"))?;
        let root = SourcePath::local(game).canonicalize()?;
        assert!(check_archive(&root, "voice.arc").is_err());
        std::fs::write(tmp.path().join("data.arc"), [0; 4])?;
        check_archive(&root, "data.arc")?;
        Ok(())
    }

    #[test]
    fn unknown_second_image_is_not_a_profile() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for file in [fuyukuru::JAPANESE, fuyukuru::RETAIL] {
            std::fs::write(tmp.path().join(file), b"start.mes")?;
            assert!(
                detect(
                    &SourcePath::local(tmp.path()),
                    &[file.into()],
                    "test",
                    Some(file)
                )
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the external Japanese installation with official replacement"]
    fn reviewed_installation_selects_one_script_archive() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("FUYUKURU_INSTALL").unwrap());
        let names = std::fs::read_dir(&root)?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>>>()?;
        let dir = SourcePath::local(&root);
        for selected in [None, Some(fuyukuru::JAPANESE)] {
            let plan = detect(&dir, &names, "test", selected)?.unwrap();
            assert_eq!(plan.project["clients"][0]["game"], "silky-fuyukuru-101");
            assert_eq!(plan.mounts.len(), 7);
            assert_eq!(plan.mounts[0].source, fuyukuru::UPDATE);
        }
        assert!(detect(&dir, &names, "test", Some(fuyukuru::RETAIL)).is_err());
        Ok(())
    }

    #[test]
    fn explicit_other_selection_declines_and_a_filename_alone_cannot_match() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = SourcePath::local(tmp.path());
        let names = vec!["kimaten_patch.exe".to_string()];
        assert!(detect(&dir, &[], "test", None)?.is_none());
        assert!(detect(&dir, &names, "test", Some("other.exe"))?.is_none());
        std::fs::write(tmp.path().join(&names[0]), b"<StartUp>start.mes</StartUp>")?;
        assert!(detect(&dir, &names, "test", Some("KIMATEN_PATCH.EXE")).is_err());
        Ok(())
    }
}
