// SPDX-License-Identifier: MPL-2.0
use super::{Plan, SourcePath, find, project, with_ext};
use anyhow::{Result, ensure};
use serde_json::json;
use std::path::Path;

pub(super) fn detect(
    dir: &SourcePath,
    names: &[String],
    title: &str,
    entry: Option<&str>,
) -> Result<Option<Plan>> {
    // A user can select the application bundle itself. Never follow its
    // Resources or Data symlinks outside the selected storage root.
    if entry.is_none() && find(names, "Contents").is_some() {
        let data = "Contents/Data";
        if let Some(size) = legacy_standalone(dir, &dir.join(data), true)? {
            return Ok(Some(Plan {
                engine: "Unity",
                project: project(
                    title,
                    size,
                    "unity",
                    json!({"data_dir":data, "backend":"mono", "canvas":size}),
                ),
                evidence: Vec::new(),
                profiles: Default::default(),
                mounts: Vec::new(),
            }));
        }
    }
    let mut candidates = Vec::new();
    let executables = with_ext(names, "exe")
        .map(|exe| (exe, true))
        .chain(with_ext(names, "x86_64").map(|exe| (exe, false)));
    for (exe, windows) in
        executables.filter(|(exe, _)| entry.is_none_or(|s| s.eq_ignore_ascii_case(exe)))
    {
        let Some(stem) = Path::new(exe).file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(data) = find(names, &format!("{stem}_Data")) else {
            continue;
        };
        let root = dir.join(data);
        if !root.join("globalgamemanagers").is_file() {
            if windows && let Some(size) = legacy_standalone(dir, &root, false)? {
                candidates.push((exe, data, "mono", Some(size)));
            }
            continue;
        }
        if !root.join("level0").is_file() {
            continue;
        }
        if !windows
            && (!dir.join("UnityPlayer.so").is_file()
                || !root.join("Managed/UnityEngine.CoreModule.dll").is_file()
                || dir.join("GameAssembly.so").is_file()
                || root
                    .join("il2cpp_data/Metadata/global-metadata.dat")
                    .is_file())
        {
            continue;
        }
        let backend = if windows
            && dir.join("GameAssembly.dll").is_file()
            && root
                .join("il2cpp_data/Metadata/global-metadata.dat")
                .is_file()
        {
            "il2cpp"
        } else if ["Assembly-CSharp.dll", "UnityEngine.CoreModule.dll", "UnityEngine.dll"]
            .iter()
            .any(|name| root.join(&format!("Managed/{name}")).is_file())
        {
            // Projects whose scripts all sit in assembly definitions ship no
            // Assembly-CSharp.
            "mono"
        } else {
            continue;
        };
        candidates.push((exe, data, backend, None));
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    ensure!(
        candidates.len() == 1,
        "multiple Unity players found ({}), select the game executable",
        candidates
            .iter()
            .map(|(e, _, _, _)| e.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let (_, data, backend, historical_size) = candidates[0];
    let size = if let Some(size) = historical_size {
        size
    } else {
        let managers = dir.join(data).join("globalgamemanagers").canonicalize()?;
        ensure!(
            managers.starts_with(dir.canonicalize()?),
            "Unity settings outside game root"
        );
        let source = crate::source_path::SourceFile::open(managers)?.into_reader();
        let managers = crysirror_unity::SerializedFile::open(source)?;
        crysirror_unity::player_settings::screen_size(&managers)?.unwrap_or([1280, 720])
    };
    Ok(Some(Plan {
        engine: "Unity",
        project: project(
            title,
            size,
            "unity",
            json!({"data_dir": data, "backend": backend, "canvas":size}),
        ),
        evidence: Vec::new(),
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

fn legacy_standalone(dir: &SourcePath, data: &SourcePath, mac: bool) -> Result<Option<[u32; 2]>> {
    let main = data.join("mainData");
    let framework = if mac {
        dir.join("Contents/Resources/UnityEngine.dll")
    } else {
        data.join("Managed/UnityEngine.dll")
    };
    let corlib = data.join("Managed/mscorlib.dll");
    if !main.is_file() || !framework.is_file() {
        return Ok(None);
    }
    let root = dir.canonicalize()?;
    let confined = |path: SourcePath| {
        let path = path.canonicalize()?;
        ensure!(
            path.starts_with(&root),
            "Unity mainData path outside game root"
        );
        Ok(path)
    };
    use crate::source_path::SourceFile;
    use std::io::{Read, Seek, SeekFrom};
    let mut main = SourceFile::open(confined(main)?)?;
    if mac || !corlib.is_file() {
        // Only the pre-versioned players use the intrinsic core library.
        let mut format = [0; 4];
        main.seek(SeekFrom::Start(8))?;
        match main.read_exact(&mut format) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(()) if !matches!(u32::from_be_bytes(format), 5 | 6) => return Ok(None),
            Ok(()) => main.rewind()?,
        }
    } else {
        confined(corlib)?;
    }
    crysirror_unity::player::probe_historical_standalone(
        SourceFile::open(confined(framework)?)?.into_reader(),
        main.into_reader(),
    )
}

#[test]
#[ignore = "UNITY_EARLY_BOOT generated by crysirror-unity/tests/fixtures/early/build.py"]
fn detect_pre_versioned_player() -> Result<()> {
    let root = std::env::var("UNITY_EARLY_BOOT")?;
    let dir = SourcePath::from_input(Path::new(&root))?;
    let names = if Path::new(&root).join("Contents").is_dir() {
        vec!["Contents".to_owned()]
    } else {
        vec!["Early.exe".to_owned(), "Early_Data".to_owned()]
    };
    let plan = detect(&dir, &names, "Early", None)?.unwrap();
    assert_eq!(plan.engine, "Unity");
    assert!(detect(&dir, &names, "Early", Some("another.exe"))?.is_none());
    Ok(())
}
