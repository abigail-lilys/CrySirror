// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::source_path::SourceFile;
use crysirror_core::service::AssetReader;
use crysirror_resource::DecodeContext;
use crysirror_yuris::{self as yuris, Config};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};

fn bounded(root: &SourcePath, name: &str) -> Result<Vec<u8>> {
    let path = root.join(name).canonicalize()?;
    ensure!(
        path.starts_with(root.canonicalize()?),
        "YU-RIS source escapes game root"
    );
    let mut data = Vec::new();
    SourceFile::open(path)?
        .take(65_537)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 65_536, "YU-RIS startup source too large");
    Ok(data)
}

fn collect_sources(
    root: &SourcePath,
    current: &str,
    depth: usize,
    extension: &str,
    entries: &mut usize,
    paths: &mut Vec<String>,
) -> Result<()> {
    ensure!(depth <= 7, "YU-RIS scenario nesting budget");
    let dir = root.join(current);
    ensure!(
        dir.canonicalize()?.starts_with(root.canonicalize()?),
        "YU-RIS scenario directory escapes game root"
    );
    for filename in listing(&dir)? {
        *entries += 1;
        ensure!(*entries <= 1024, "YU-RIS scenario discovery budget");
        let relative = format!("{current}/{filename}");
        let path = root.join(&relative);
        if path.is_dir() {
            collect_sources(root, &relative, depth + 1, extension, entries, paths)?;
        } else if filename.to_ascii_lowercase().ends_with(extension) && path.is_file() {
            ensure!(
                path.canonicalize()?.starts_with(root.canonicalize()?),
                "YU-RIS scenario file escapes game root"
            );
            paths.push(relative);
            ensure!(paths.len() <= 128, "YU-RIS scenario count budget");
        }
    }
    Ok(())
}

struct Reader(Mutex<SourceFile>);
impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("YPF source lock"))?
            .metadata()
            .map(|m| m.len())
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut f = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("YPF source lock"))?;
        f.seek(SeekFrom::Start(at))
            .and_then(|_| f.read(out))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

/// Cheap precheck for a self-contained executable: a 16-byte aligned
/// `YSER` block within the first MiB after the last PE section.
fn has_embedded_ypf(reader: &dyn AssetReader) -> Result<bool> {
    let read = |at: u64, n: usize| -> Result<Vec<u8>> {
        let mut buf = vec![0; n];
        let mut done = 0;
        while done < n {
            let got = reader.read_at(at + done as u64, &mut buf[done..])?;
            if got == 0 {
                break;
            }
            done += got;
        }
        buf.truncate(done);
        Ok(buf)
    };
    let le = |b: &[u8], i: usize| b.get(i..i + 4).map(|v| u32::from_le_bytes(v.try_into().unwrap()));
    let dos = read(0, 0x40)?;
    let Some(pe) = dos.starts_with(b"MZ").then(|| le(&dos, 0x3c)).flatten() else {
        return Ok(false);
    };
    let file = read(u64::from(pe), 24)?;
    if !file.starts_with(b"PE\0\0") || file.len() < 24 {
        return Ok(false);
    }
    let sections = usize::from(u16::from_le_bytes([file[6], file[7]])).min(96);
    let optional = u64::from(u16::from_le_bytes([file[20], file[21]]));
    let table = read(u64::from(pe) + 24 + optional, sections * 40)?;
    let overlay = table
        .chunks_exact(40)
        .filter_map(|r| Some(u64::from(le(r, 20)?) + u64::from(le(r, 16)?)))
        .max()
        .unwrap_or(0)
        .next_multiple_of(16);
    let head = read(overlay, 1 << 20)?;
    Ok(head.chunks_exact(16).any(|c| c.starts_with(b"YSER")))
}

const YBN_LIST: &str = "ysbin/yst_list.ybn";
const YBN_CONFIG: &str = "ysbin/yscfg.ybn";

/// Compiled `ysbin` scripts, loose or inside YPF packages. The compiled
/// script index must parse; a `.ypf` name or an executable alone is not
/// accepted as a YU-RIS project.
fn detect_compiled(dir: &SourcePath, name: &str) -> Result<Option<Plan>> {
    let root = dir.canonicalize()?;
    // A development-layout release keeps `ysbin` in the project folder named
    // by `system/ysconfig.txt` (usually `data`); that folder is the engine's
    // asset root, so the client's asset view is scoped to it.
    let mut prefix = String::new();
    if !dir.join(YBN_LIST).is_file() && dir.join("system/ysconfig.txt").is_file() {
        let folder = yuris::project_folder(&bounded(dir, "system/ysconfig.txt")?)?;
        if !folder.is_empty() && dir.join(&folder).join(YBN_LIST).is_file() {
            prefix = folder;
        }
    }
    let read_loose = |path: &str| -> Result<Option<Vec<u8>>> {
        let path = if prefix.is_empty() { path.to_owned() } else { format!("{prefix}/{path}") };
        let path = path.as_str();
        if !dir.join(path).is_file() {
            return Ok(None);
        }
        let full = dir.join(path).canonicalize()?;
        ensure!(full.starts_with(&root), "YU-RIS ysbin escapes game root");
        let mut data = Vec::new();
        SourceFile::open(full)?.take(16 * 1024 * 1024 + 1).read_to_end(&mut data)?;
        ensure!(data.len() <= 16 * 1024 * 1024, "YU-RIS ysbin index too large");
        Ok(Some(data))
    };
    let mut mounts = Vec::new();
    let mut list = read_loose(YBN_LIST)?;
    let mut config = read_loose(YBN_CONFIG)?;
    let mut evidence = list.as_ref().map(|_| if prefix.is_empty() { YBN_LIST.to_owned() } else { format!("{prefix}/{YBN_LIST}") });
    let format = crysirror_formats_arc::legacy_archive("yuris/ypf")
        .context("YU-RIS YPF shared format unavailable")?;
    let cx = DecodeContext::new(crysirror_core::state::ClientId(0));
    // Later mounts shadow earlier ones: base packages first, then the
    // engine's update1.ypf .. update9.ypf patches in ascending order.
    let update = |n: &str| {
        let n = n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase();
        n.strip_prefix("update")
            .and_then(|r| r.strip_suffix(".ypf"))
            .and_then(|d| d.parse::<u8>().ok())
            .filter(|d| (1..=9).contains(d))
    };
    let exe_format = crysirror_formats_arc::legacy_archive("yuris/ypf-exe")
        .context("YU-RIS executable YPF shared format unavailable")?;
    // The engine mounts every `.ypf` in the project root and in `pac/`
    // (the only subdirectory it scans). A package-less release carries
    // its base package in the program; installers and setup tools are
    // themselves YU-RIS programs with their own packages and are skipped.
    let mut packages = Vec::new();
    for folder in ["", "pac"] {
        let at = if folder.is_empty() { dir.to_path_buf() } else { dir.join(folder) };
        if !at.is_dir() {
            continue;
        }
        for n in listing(&at)? {
            if n.to_ascii_lowercase().ends_with(".ypf") && at.join(&n).is_file() {
                packages.push((if folder.is_empty() { n } else { format!("{folder}/{n}") }, false));
            }
        }
    }
    let tool = |n: &str| {
        let stem = n.to_ascii_lowercase();
        let stem = stem.trim_end_matches(".exe");
        ["inst", "install", "setup", "uninst", "unins000", "uninstall", "updchk"].contains(&stem)
    };
    if packages.is_empty() {
        for n in listing(dir)? {
            if n.to_ascii_lowercase().ends_with(".exe") && !tool(&n) && dir.join(&n).is_file() {
                let full = dir.join(&n).canonicalize()?;
                ensure!(full.starts_with(&root), "executable escapes game directory");
                if has_embedded_ypf(&Reader(Mutex::new(SourceFile::open(full)?)))? {
                    packages.push((n, true));
                }
            }
        }
    }
    packages.sort_by_key(|(n, exe)| (!exe, update(n), n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase()));
    for (source, exe) in packages {
        let full = dir.join(&source).canonicalize()?;
        ensure!(full.starts_with(&root), "YPF escapes game directory");
        let reader: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(SourceFile::open(full)?)));
        let Ok(archive) = (if exe { &exe_format } else { &format }).open(reader, &cx) else {
            continue;
        };
        for entry in archive.entries() {
            let path = entry.path.replace('\\', "/").to_ascii_lowercase();
            let slot = match path.as_str() {
                // A later package (an update) shadows the earlier copy.
                YBN_LIST => &mut list,
                YBN_CONFIG => &mut config,
                _ => continue,
            };
            *slot = Some(crysirror_resource::read_all(
                archive.open(entry.id, &cx)?.as_ref(),
                16 * 1024 * 1024,
            )?);
            if path == YBN_LIST {
                evidence = Some(format!("{source}:{}", entry.path));
            }
        }
        mounts.push(ArchiveMount {
            fallback: false,
            source,
            target: "".into(),
            options: json!({"format": if exe { "yuris/ypf-exe" } else { "yuris/ypf" }}),
        });
    }
    let Some(list) = list else {
        return Ok(None);
    };
    if !yuris::is_compiled_list(&list) {
        return Ok(None);
    }
    let canvas = yuris::compiled_canvas(&config.context("compiled YU-RIS project lacks ysbin/yscfg.ybn")?)?;
    let config = yuris::YstConfig {
        scripts: vec![],
        canvas,
        sound: true,
        compiled: Some("ysbin".into()),
    };
    config.validate()?;
    let mut project = project(name, canvas, yuris::YST_ENGINE_ID, serde_json::to_value(config)?);
    if !prefix.is_empty() {
        project["clients"][0]["asset_prefix"] = json!(prefix);
    }
    Ok(Some(Plan {
        engine: "YU-RIS (compiled ysbin)",
        project,
        evidence: evidence
            .into_iter()
            .map(|path| FileEvidence { path, identity: None })
            .collect(),
        profiles: Default::default(),
        mounts,
    }))
}

/// The 2003 generation: `pac/*.ypf` (version 118) holding `ysbin/yst.dat`
/// of script version 119. The engine reads a loose file first, then
/// `pac/update1.ypf`, then the named package; fallback mounts in that order
/// reproduce the lookup.
fn detect_ys119(dir: &SourcePath, name: &str) -> Result<Option<Plan>> {
    let pac = dir.join("pac");
    if !pac.is_dir() {
        return Ok(None);
    }
    let root = dir.canonicalize()?;
    let format = crysirror_formats_arc::legacy_archive("yuris/ypf")
        .context("YU-RIS YPF shared format unavailable")?;
    let cx = DecodeContext::new(crysirror_core::state::ClientId(0));
    let mut packages: Vec<String> = listing(&pac)?
        .into_iter()
        .filter(|n| n.to_ascii_lowercase().ends_with(".ypf") && pac.join(n).is_file())
        .collect();
    // update1.ypf shadows the base packages.
    packages.sort_by_key(|n| (!n.eq_ignore_ascii_case("update1.ypf"), n.to_ascii_lowercase()));
    let (mut yst, mut cfg, mut evidence, mut mounts) = (None, None, None, Vec::new());
    for source in packages {
        let full = pac.join(&source).canonicalize()?;
        ensure!(full.starts_with(&root), "YPF escapes game directory");
        let reader: Arc<dyn AssetReader> = Arc::new(Reader(Mutex::new(SourceFile::open(full)?)));
        let Ok(archive) = format.open(reader, &cx) else {
            continue;
        };
        for entry in archive.entries() {
            let path = entry.path.replace('\\', "/").to_ascii_lowercase();
            let slot = match path.as_str() {
                "ysbin/yst.dat" => &mut yst,
                "ysbin/yscfg.dat" => &mut cfg,
                _ => continue,
            };
            // The first (highest priority) package holding a file wins.
            if slot.is_none() {
                *slot = Some(crysirror_resource::read_all(archive.open(entry.id, &cx)?.as_ref(), 65_536)?);
                if path == "ysbin/yst.dat" {
                    evidence = Some(format!("pac/{source}:{}", entry.path));
                }
            }
        }
        mounts.push(ArchiveMount {
            fallback: true,
            source: format!("pac/{source}"),
            target: "".into(),
            options: json!({"format": "yuris/ypf"}),
        });
    }
    let (Some(yst), Some(cfg)) = (yst, cfg) else {
        return Ok(None);
    };
    let Some(config) = yuris::ys119_project(&yst, &cfg)? else {
        return Ok(None);
    };
    let canvas = config.canvas;
    Ok(Some(Plan {
        engine: "YU-RIS (2003 ysbin, script version 119)",
        project: project(name, canvas, yuris::YS119_ENGINE_ID, serde_json::to_value(config)?),
        evidence: evidence
            .into_iter()
            .map(|path| FileEvidence { path, identity: None })
            .collect(),
        profiles: Default::default(),
        mounts,
    }))
}

pub(super) fn detect(dir: &SourcePath, name: &str) -> Result<Option<Plan>> {
    if let Some(plan) = detect_ys119(dir, name)? {
        return Ok(Some(plan));
    }
    if let Some(plan) = detect_compiled(dir, name)? {
        return Ok(Some(plan));
    }
    // Original loose authoring structure. Archives and executable names alone
    // are not proof of a supported profile.
    let cfg = "system/ysconfig.txt";
    if !dir.join(cfg).is_file() {
        return detect_yst(dir, name);
    }
    let root = yuris::project_folder(&bounded(dir, cfg)?)?;
    let start = format!("{root}/script/system_start.yst");
    let scripts = format!("{root}/script/UserScript");
    if !dir.join(&start).is_file() || !dir.join(&scripts).is_dir() {
        return Ok(None);
    }
    let Some(profile) = yuris::bootstrap_profile(&bounded(dir, &start)?)? else {
        return Ok(None);
    };
    if !dir
        .join(format!("{root}/{}", profile.title_definition()))
        .is_file()
    {
        return Ok(None);
    }
    let mut paths = Vec::new();
    let mut entries = 0;
    collect_sources(dir, &scripts, 0, ".txt", &mut entries, &mut paths)?;
    paths.sort();
    let config = Config {
        root,
        scripts: paths,
        font: "default".into(),
        profile,
    };
    config.validate()?;
    Ok(Some(Plan {
        engine: "YU-RIS / ERIS (loose source)",
        project: project(
            name,
            yuris::CANVAS,
            yuris::ENGINE_ID,
            serde_json::to_value(config)?,
        ),
        evidence: vec![
            FileEvidence {
                path: cfg.into(),
                identity: None,
            },
            FileEvidence {
                path: start,
                identity: None,
            },
        ],
        profiles: Default::default(),
        mounts: vec![],
    }))
}

fn detect_yst(dir: &SourcePath, name: &str) -> Result<Option<Plan>> {
    let cfg = yuris::YST_PROJECT_CONFIG;
    let start = yuris::YST_SYSTEM_SOURCE;
    if !dir.join(cfg).is_file() || !dir.join(start).is_file() {
        return Ok(None);
    }
    let Some((canvas, sound)) =
        yuris::yst_project_settings(&bounded(dir, cfg)?, &bounded(dir, start)?)?
    else {
        return Ok(None);
    };
    let mut scripts = Vec::new();
    let mut entries = 0;
    collect_sources(dir, "script", 0, ".yst", &mut entries, &mut scripts)?;
    scripts.sort();
    let config = yuris::YstConfig {
        scripts,
        canvas,
        sound,
        compiled: None,
    };
    config.validate()?;
    Ok(Some(Plan {
        engine: "YU-RIS (standalone loose YST)",
        project: project(
            name,
            // Runtime requires an initial nonempty render target. The
            // monitor-sized VM does not execute or present until that
            // bootstrap target is replaced by admitted physical dimensions.
            if canvas == [0, 0] { [1, 1] } else { canvas },
            yuris::YST_ENGINE_ID,
            serde_json::to_value(config)?,
        ),
        evidence: [cfg, start]
            .into_iter()
            .map(|path| FileEvidence {
                path: path.into(),
                identity: None,
            })
            .collect(),
        profiles: Default::default(),
        mounts: vec![],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_ysbin_selects_the_yst_runtime_with_project_screen_size() {
        let tmp = tempfile::tempdir().unwrap();
        let ysbin = tmp.path().join("ysbin");
        std::fs::create_dir(&ysbin).unwrap();
        let mut list = b"YSTL".to_vec();
        for v in [495u32, 1, 0, 14] {
            list.extend_from_slice(&v.to_le_bytes());
        }
        list.extend_from_slice(b"script\\a.yst\0\0");
        list.extend_from_slice(&[0; 20]);
        std::fs::write(ysbin.join("yst_list.ybn"), &list).unwrap();
        let root = SourcePath::local(tmp.path());
        assert!(
            detect(&root, "g").is_err(),
            "a compiled index without yscfg.ybn must fail visibly"
        );
        let mut cfg = b"YSCF".to_vec();
        for v in [495u32, 0, 0, 1280, 720] {
            cfg.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(ysbin.join("yscfg.ybn"), &cfg).unwrap();
        let plan = detect(&root, "g").unwrap().unwrap();
        assert_eq!(plan.project["clients"][0]["adapter"], yuris::YST_ENGINE_ID);
        assert_eq!(plan.project["clients"][0]["config"]["compiled"], "ysbin");
        assert_eq!(plan.project["canvas"], json!([1280, 720]));
        std::fs::write(ysbin.join("yst_list.ybn"), b"YSTLnot an index").unwrap();
        assert!(detect(&root, "g").unwrap().is_none());
    }

    #[test]
    fn standalone_yst_uses_plain_bootstrap_and_native_canvas() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        std::fs::create_dir(p.join("config")).unwrap();
        std::fs::create_dir(p.join("script")).unwrap();
        std::fs::write(
            p.join(yuris::YST_PROJECT_CONFIG),
            b"SYSTEMMODE[RX=640 RY=480]
SYSTEMMODE[SOUND=1]",
        )
        .unwrap();
        let root = SourcePath::local(p);
        std::fs::write(
            p.join(yuris::YST_SYSTEM_SOURCE),
            b"#SOMETHING_ELSE
",
        )
        .unwrap();
        assert!(detect(&root, "sample").unwrap().is_none());
        std::fs::write(
            p.join(yuris::YST_SYSTEM_SOURCE),
            b"#SYSTEM_START
END[]",
        )
        .unwrap();
        let plan = detect(&root, "sample").unwrap().unwrap();
        assert_eq!(plan.project["clients"][0]["adapter"], yuris::YST_ENGINE_ID);
        assert_eq!(plan.project["canvas"], serde_json::json!([640, 480]));
        assert_eq!(
            plan.project["clients"][0]["config"]["scripts"],
            serde_json::json!(["script/system.yst"])
        );
        assert!(plan.mounts.is_empty());
    }

    #[test]
    fn loose_profile_requires_original_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for d in ["system", "game/script/UserScript", "game/script/UserDesign"] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        std::fs::write(
            p.join("system/ysconfig.txt"),
            b"PROJECTFOLDER[PROJECTFOLDER=\"./game\"]",
        )
        .unwrap();
        std::fs::write(
            p.join("game/script/UserDesign/タイトル画面設計.txt"),
            b"RETURN[]",
        )
        .unwrap();
        std::fs::write(
            p.join("game/script/UserScript/start.txt"),
            b"#SCENARIO_START",
        )
        .unwrap();
        let root = SourcePath::local(p);
        assert!(detect(&root, "sample").unwrap().is_none());
        std::fs::write(
            p.join("game/script/system_start.yst"),
            b"#SYSTEM_START\r\nGO[#=es.ERIS]\r\n",
        )
        .unwrap();
        let plan = detect(&root, "sample").unwrap().unwrap();
        assert_eq!(plan.project["clients"][0]["adapter"], yuris::ENGINE_ID);
        assert!(plan.mounts.is_empty());
        assert!(
            plan.project["clients"][0]["config"]
                .get("profile")
                .is_none()
        );
        std::fs::create_dir_all(p.join("game/script/UserScript/addon/sub")).unwrap();
        std::fs::write(
            p.join("game/script/UserScript/addon/sub/opt.TXT"),
            b"#ADDON",
        )
        .unwrap();
        let plan = detect(&root, "sample").unwrap().unwrap();
        assert_eq!(
            plan.project["clients"][0]["config"]["scripts"],
            serde_json::json!([
                "game/script/UserScript/addon/sub/opt.TXT",
                "game/script/UserScript/start.txt"
            ])
        );
    }

    #[test]
    fn beta3_uses_its_own_title_marker_and_never_falls_back_to_beta4() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        for d in [
            "system",
            "sample/script/UserScript",
            "sample/script/UserDefine",
            "sample/script/UserDesign",
        ] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        std::fs::write(
            p.join("system/ysconfig.txt"),
            b"PROJECTFOLDER[PROJECTFOLDER=\"./sample\"]",
        )
        .unwrap();
        std::fs::write(
            p.join("sample/script/system_start.yst"),
            b"#SYSTEM_START\nGOSUB[#=es.ERISMAIN]",
        )
        .unwrap();
        std::fs::write(
            p.join("sample/script/UserDesign/タイトル画面設計.txt"),
            b"RETURN[]",
        )
        .unwrap();
        std::fs::write(
            p.join("sample/script/UserScript/SCENARIO_START.txt"),
            b"#SCENARIO_START",
        )
        .unwrap();
        let root = SourcePath::local(p);
        assert!(detect(&root, "sample").unwrap().is_none());
        std::fs::write(
            p.join("sample/script/UserDefine/タイトル設計.txt"),
            b"RETURN[]",
        )
        .unwrap();
        let plan = detect(&root, "sample").unwrap().unwrap();
        assert_eq!(plan.project["clients"][0]["config"]["profile"], "eris092");
        #[cfg(unix)]
        {
            let elsewhere = tempfile::tempdir().unwrap();
            let script = elsewhere.path().join("outside.txt");
            std::fs::write(&script, b"#OUTSIDE").unwrap();
            std::os::unix::fs::symlink(script, p.join("sample/script/UserScript/escape.txt"))
                .unwrap();
            let error = detect(&root, "sample").err().unwrap();
            assert!(error.to_string().contains("escapes game root"));
        }
    }
}
