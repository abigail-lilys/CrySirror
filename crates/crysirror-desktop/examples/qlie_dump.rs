// SPDX-License-Identifier: MPL-2.0
//! Export the effective QLIE asset catalog through the player's normal mounts.
//! GAME can be a directory or the chosen executable in a multi-title folder.
//! A filter starting with a dot matches a suffix. Other filters match substrings.
//! See AAAA1111-Lab/CrySirror e5fa5ffc and CrySirror issue 24.
//!
//! cargo run --release -p crysirror-desktop --example qlie_dump -- GAME OUT [FILTER]
use anyhow::{Context, Result, ensure};
use cap_std::{ambient_authority, fs::Dir};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, HostServices},
    state::ClientId,
};
use crysirror_launch::{core, detect, source_path::SourcePath};
use crysirror_resource::DecodeContext;
use crysirror_runtime::{Runtime, vfs};
use std::{collections::BTreeSet, path::Path};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{Arc, Mutex},
};
struct Reader(Mutex<File>);
impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        let f = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("lock"))?;
        f.metadata()
            .map(|m| m.len())
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut f = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("lock"))?;
        f.seek(SeekFrom::Start(at))
            .and_then(|_| f.read(out))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}
fn matches_filter(path: &str, filter: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    if filter.starts_with('.') && !filter.contains(['/', '\\']) {
        lower.ends_with(filter)
    } else {
        lower.contains(filter)
    }
}

fn write_asset(out: &Dir, name: &str, reader: &dyn AssetReader) -> Result<()> {
    let path = VfsPath::new(Mount::Asset, name)?;
    let bytes = crysirror_resource::read_all(reader, vfs::MAX_FILE)?;
    vfs::write_atomic(out, path.relative(), &bytes)?;
    Ok(())
}

fn export(game: &Path, plan: detect::Plan, out: &Dir, filter: &str) -> Result<()> {
    ensure!(
        plan.engine == "QLIE",
        "detected {} instead of QLIE",
        plan.engine
    );
    let assets = plan
        .project
        .pointer("/clients/0/config/assets")
        .and_then(|v| v.as_object())
        .context("QLIE catalog missing")?;
    // Several normalized aliases may identify a single physical asset.
    let mut paths = BTreeSet::new();
    for value in assets.values() {
        let name = value.as_str().context("invalid QLIE asset name")?;
        if matches_filter(name, filter) {
            paths.insert(name);
        }
    }
    let scratch = tempfile::tempdir()?;
    let runtime = Runtime::with_asset_root(
        serde_json::from_value(plan.project.clone())?,
        game,
        scratch.path(),
        core::adapter_registry()?,
    )?;
    // Mount each declared profile, then EVB and loose overrides, without
    // advancing the script clock or opening the player's real save folder.
    let mut mounted = core::bootstrap(runtime, &plan)?;
    let storage = mounted.rt().host.storage(ClientId(1))?;
    for name in paths {
        let path = VfsPath::new(Mount::Asset, name)?;
        let reader = storage
            .open_asset(&path)
            .with_context(|| format!("open {name}"))?;
        write_asset(out, name, reader.as_ref())?;
    }
    Ok(())
}

// Retain the original archive-only workflow for directories without a
// startup script. A detected game always uses the mount plan above.
fn dump_packs(game: &Path, out: &Dir, filter: &str) -> Result<()> {
    let format = crysirror_formats_arc::legacy_archive("qlie/pack").context("qlie/pack")?;
    let mut cx = DecodeContext::new(ClientId(1));
    cx.limits.max_entry_size = 1024 * 1024 * 1024;
    let mut parameters = serde_json::json!({});
    let exe = std::fs::read_dir(&game)?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_ascii_lowercase().ends_with(".exe") && !n.contains("設定"))
        .max_by_key(|n| game.join(n).metadata().map(|m| m.len()).unwrap_or(0));
    if let Some(exe) = exe {
        parameters["executable"] = exe.into();
    }
    if game.join("DLL/key.fkey").exists() {
        parameters["fkey"] = "DLL/key.fkey".into();
    }
    cx.parameters.insert("qlie/pack".into(), parameters);
    let root = Dir::open_ambient_dir(game, ambient_authority())?;
    cx.resolver = Some(Arc::new(
        move |name: &str| -> Result<Arc<dyn AssetReader>> {
            Ok(Arc::new(Reader(Mutex::new(
                root.open(VfsPath::new(Mount::Asset, name)?.relative())?
                    .into_std(),
            ))))
        },
    ));
    let pack_dir = if game.join("GameData").is_dir() {
        game.join("GameData").canonicalize()?
    } else {
        game.to_path_buf()
    };
    ensure!(pack_dir.starts_with(game), "pack folder outside game");
    let mut packs: Vec<_> = std::fs::read_dir(pack_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pack"))
        })
        .collect();
    ensure!(!packs.is_empty() && packs.len() <= 128, "QLIE pack count");
    packs.sort();
    let mut opened = false;
    for pack in packs {
        let input = pack.canonicalize()?;
        ensure!(input.starts_with(game), "pack outside game");
        let source = Arc::new(Reader(Mutex::new(File::open(input)?)));
        if format.probe(source.as_ref())?.confidence == 0 {
            continue;
        }
        cx.source_name = Some(
            pack.strip_prefix(game)?
                .to_str()
                .context("pack filename")?
                .replace('\\', "/"),
        );
        let archive = format.open(source, &cx)?;
        opened = true;
        for e in archive.entries() {
            let path = e.path.replace('\\', "/");
            if matches_filter(&path, filter) {
                write_asset(out, &path, archive.open(e.id, &cx)?.as_ref())?;
            }
        }
    }
    ensure!(opened, "no recognized QLIE archive");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let input = PathBuf::from(args.get(1).context("GAME")?).canonicalize()?;
    let (game, entry) = if input.is_file() {
        let name = input
            .file_name()
            .and_then(|v| v.to_str())
            .context("entry filename")?;
        ensure!(
            name.to_ascii_lowercase().ends_with(".exe"),
            "select a game folder or EXE"
        );
        (input.parent().context("game folder")?, Some(name))
    } else {
        (input.as_path(), None)
    };
    let filter = args
        .get(3)
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let plan = detect::detect_source_with_entry(&SourcePath::local(game), entry);
    let destination = PathBuf::from(args.get(2).context("OUT")?);
    std::fs::create_dir_all(&destination)?;
    let destination = destination.canonicalize()?;
    ensure!(
        !destination.starts_with(game) && !game.starts_with(&destination),
        "separate GAME and OUT folders required"
    );
    let out = Dir::open_ambient_dir(destination, ambient_authority())?;
    match plan {
        Ok(plan) => export(game, plan, &out, &filter),
        Err(error) if entry.is_none() => {
            eprintln!("No launch plan ({error:#}), checking standalone packs");
            dump_packs(game, &out, &filter)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extension_filter_is_exact() {
        assert!(matches_filter("Script/Intro.S", ".s"));
        assert!(!matches_filter("intro.s.bak", ".s"));
        assert!(matches_filter("Script/Intro.S", "intro"));
        assert!(matches_filter("intro.s", ""));
    }

    #[test]
    fn exports_only_matching_assets_through_the_player() {
        let game = tempfile::tempdir().unwrap();
        std::fs::write(game.path().join("startup.s"), b"; start").unwrap();
        std::fs::write(game.path().join("readme.txt"), b"extra").unwrap();
        let root = tempfile::tempdir().unwrap();
        let out = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        let plan = detect::Plan {
            engine: "QLIE",
            project: serde_json::json!({
                "schema":2, "name":"fixture", "content_revision":"1",
                "assets":"game", "canvas":[320,180],
                "clients":[{"name":"game","game":"fixture","adapter":"qlie",
                    "config":{"script":"startup.s","canvas":[320,180],
                        "assets":{"startup.s":"startup.s","readme.txt":"readme.txt"}}}]
            }),
            profiles: Default::default(),
            mounts: vec![],
            evidence: vec![],
        };
        export(game.path(), plan, &out, ".s").unwrap();
        assert_eq!(out.read("startup.s").unwrap(), b"; start");
        assert!(!out.exists("readme.txt"));
    }

    #[test]
    fn output_is_scoped_and_atomic() {
        let root = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        let reader = crysirror_core::service::MemoryAssetReader(Arc::from(b"sample".as_slice()));
        for name in ["../escape.s", "/elsewhere.s", "drive:/bad.s"] {
            assert!(write_asset(&dir, name, &reader).is_err());
        }
        write_asset(&dir, "scripts/intro.s", &reader).unwrap();
        assert_eq!(dir.read("scripts/intro.s").unwrap(), b"sample");
    }
}
