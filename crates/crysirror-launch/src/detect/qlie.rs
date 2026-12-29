//! Original FilePack bootstrap. Reads indexes and engine settings only; no
//! installer, external extractor, generated scenario or Windows DLL is run.
use super::*;
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_resource::{ArchiveFormat, DecodeContext};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
struct Reader(Mutex<crate::source_path::SourceFile>);
impl AssetReader for Reader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("QLIE reader lock"))?
            .metadata()
            .map(|m| m.len())
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        let mut f = self
            .0
            .lock()
            .map_err(|_| crysirror_core::Error::Invalid("QLIE reader lock"))?;
        f.seek(SeekFrom::Start(at))
            .and_then(|_| f.read(out))
            .map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}
pub(super) fn detect(
    dir: &SourcePath,
    names: &[String],
    name: &str,
    explicit_exe: Option<&str>,
) -> Result<Option<Plan>> {
    let prefix = find(names, "GameData").map(String::as_str).unwrap_or("");
    let capability = dir.canonicalize()?;
    let root = dir.join(prefix).canonicalize()?;
    ensure!(
        root.starts_with(&capability),
        "QLIE resource root escapes selected game"
    );
    if !root.is_dir() {
        return Ok(None);
    }
    let local = listing(&root)?;
    let format =
        crysirror_formats_arc::legacy_archive("qlie/pack").context("QLIE shared format missing")?;
    let mut primary = with_ext(&local, "pack").cloned().collect::<Vec<_>>();
    // Native dataN then update/patch archives, with numeric comparison.
    primary.sort_by_key(|s| pack_sort_key(s));
    let mut pack_sources: Vec<(SourcePath, String)> = primary
        .into_iter()
        .map(|file| {
            let relative = if prefix.is_empty() {
                file.clone()
            } else {
                format!("{prefix}/{file}")
            };
            (root.join(&file), relative)
        })
        .collect();
    if !prefix.is_empty() {
        let mut root_packs = with_ext(names, "pack").cloned().collect::<Vec<_>>();
        root_packs.sort_by_key(|s| pack_sort_key(s));
        for file in root_packs {
            pack_sources.push((dir.join(&file), file));
        }
    }
    ensure!(pack_sources.len() <= 128, "QLIE archive count budget");
    if pack_sources.is_empty() {
        return Ok(None);
    }
    let mut mounts = Vec::new();
    let mut assets = std::collections::BTreeMap::new();
    let mut settings = None;
    let mut legacy_settings = None;
    let mut cx = DecodeContext::new(ClientId(1));
    cx.limits.max_entry_size = 1024 * 1024 * 1024;
    // Key companions remain scoped resources, not bytes serialized into the
    // launch plan. The same profile is retained by every runtime mount.
    let mut parameters = json!({});
    let executable = selected_executable(dir, names, explicit_exe)?;
    let lane_feedback_only = executable
        .as_deref()
        .is_some_and(|e| is_qlie_lane_feedback_only(dir, &capability, e));
    if lane_feedback_only {
        parameters["basic"] = true.into();
    } else {
        if let Some(executable) = &executable {
            parameters["executable"] = executable.clone().into();
        }
        let fkey = find(names, "key.fkey").cloned().or_else(|| {
            let dll = find(names, "DLL")?;
            let files = listing(&dir.join(dll)).ok()?;
            find(&files, "key.fkey").map(|file| format!("{dll}/{file}"))
        });
        if let Some(fkey) = fkey {
            parameters["fkey"] = fkey.into();
        } else if executable.is_none() {
            // No companion fkey and no executable key source: the native engine
            // falls back to its default (basic) cipher for encrypted entries.
            // A plain embedded pack_keyfile still takes precedence; an encrypted
            // one that cannot be decoded keeps entries Unsupported (see pack()).
            parameters["basic"] = true.into();
        }
    }
    cx.parameters.insert("qlie/pack".into(), parameters.clone());
    let resolver_root = capability.clone();
    cx.resolver = Some(Arc::new(move |name: &str| -> Result<Arc<dyn AssetReader>> {
        let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, name)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let full = resolver_root.join(path.relative()).canonicalize()?;
        ensure!(full.starts_with(&resolver_root), "QLIE key companion escapes game root");
        Ok(Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(full)?))))
    }));
    for (candidate_path, relative_source) in pack_sources {
        let full = candidate_path.canonicalize()?;
        ensure!(
            full.starts_with(&capability),
            "QLIE archive escapes capability root"
        );
        let source = Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(
            full,
        )?)));
        if format.probe(source.as_ref())?.confidence == 0 {
            continue;
        }
        cx.source_name = Some(relative_source.clone());
        let archive = format.open(source, &cx)?;
        for e in archive.entries() {
            let path = e.path.replace('\\', "/");
            let logical = crysirror_qlie::program::canonical(&path)?;
            ensure!(assets.len() < 65536, "QLIE resource catalog limit");
            insert_asset_with_encoding_aliases(&mut assets, logical.clone(), path);
            if logical == "system/etc/game.txt" {
                settings = Some(crysirror_qlie::program::decode_text(
                    &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                )?);
            } else if logical == "system/etc/game.dat" {
                // Older FilePack3.0 titles use the same CP932 INI payload
                // under game.dat. The archive cipher already decoded it.
                legacy_settings = Some(crysirror_qlie::program::decode_text(
                    &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                )?);
            }
        }
        mounts.push(ArchiveMount {
            fallback: false,
            source: relative_source,
            target: "".into(),
            options: json!({"format":"qlie/pack","profile":"game"}),
        });
    }
    if mounts.is_empty() {
        return Ok(None);
    }
    if let Some(evb_format) = crysirror_formats_arc::legacy_archive("evb/container") {
        let mut evb_candidates: Vec<String> = with_ext(names, "exe")
            .filter(|n| !is_tool_exe(n))
            .chain(with_ext(names, "evb"))
            .cloned()
            .collect();
        ensure!(evb_candidates.len() <= 128, "QLIE overlay count budget");
        evb_candidates.sort_by_key(|s| s.to_ascii_lowercase());
        for file in evb_candidates {
            let full = dir.join(&file).canonicalize()?;
            ensure!(
                full.starts_with(&capability),
                "QLIE EVB container escapes capability root"
            );
            let source = Arc::new(Reader(Mutex::new(crate::source_path::SourceFile::open(
                full,
            )?)));
            if evb_format.probe(source.as_ref())?.confidence == 0 {
                continue;
            }
            cx.source_name = Some(file.clone());
            let archive = evb_format.open(source, &cx)?;
            for e in archive.entries() {
                let path = e.path.replace('\\', "/");
                let lower = path.to_ascii_lowercase();
                if [".exe", ".dll", ".bat", ".cmd", ".pdb", ".rar", ".zip", ".7z"]
                    .iter()
                    .any(|ext| lower.ends_with(ext))
                {
                    continue;
                }
                let Ok(logical) = crysirror_qlie::program::canonical(&path) else {
                    continue;
                };
                ensure!(assets.len() < 65536, "QLIE resource catalog limit");
                insert_asset_with_encoding_aliases(&mut assets, logical.clone(), path);
                if logical == "system/etc/game.txt" {
                    settings = Some(crysirror_qlie::program::decode_text(
                        &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                    )?);
                } else if logical == "system/etc/game.dat" {
                    legacy_settings = Some(crysirror_qlie::program::decode_text(
                        &crysirror_resource::read_all(archive.open(e.id, &cx)?.as_ref(), 65536)?,
                    )?);
                }
            }
            mounts.push(ArchiveMount {
                fallback: false,
                source: file,
                target: "".into(),
                options: json!({"format":"evb/container","profile":"game"}),
            });
        }
    }
    // FilePack enumerates packed assets only. Native movie loaders also open
    // loose files below the installed Movie directory; keep actual names for
    // storage (notably macOS NFD) and composed/case-folded lookup keys.
    let mut movie_dirs = Vec::new();
    if let Some(movie) = find(names, "Movie") {
        movie_dirs.push(movie.clone());
    }
    if !prefix.is_empty() {
        if let Some(movie) = find(&local, "Movie") {
            movie_dirs.push(format!("{prefix}/{movie}"));
        }
    }
    for movie in movie_dirs {
        catalog_movies(dir, &movie, &mut assets)?;
    }
    // Only DiskVfs can mount the catalog. Keep remote assets on their provider.
    let (loose_overrides, loose_fonts) = if dir.is_remote() {
        (Vec::new(), Default::default())
    } else {
        let loose_overrides = catalog_loose_overrides(dir, names, &mut assets)?;
        let loose_fonts = catalog_loose_fonts(dir, names, &capability)?;
        if let Some(actual) = assets.get("system/etc/game.txt") {
            if let Some(text) = read_loose_text(dir, &capability, actual)? {
                settings = Some(text);
            }
        }
        if let Some(actual) = assets.get("system/etc/game.dat") {
            if let Some(text) = read_loose_text(dir, &capability, actual)? {
                legacy_settings = Some(text);
            }
        }
        (loose_overrides, loose_fonts)
    };
    ensure!(
        assets.contains_key("startup.s"),
        "QLIE original startup.s missing"
    );
    let settings = settings.or(legacy_settings)
        .context("QLIE original system/etc/game.txt or game.dat missing")?;
    let values = settings
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect::<std::collections::BTreeMap<_, _>>();
    let width = values
        .get("screenwidth")
        .context("QLIE ScreenWidth")?
        .parse::<u32>()?;
    let height = values
        .get("screenheight")
        .context("QLIE ScreenHeight")?
        .parse::<u32>()?;
    ensure!(
        (1..=8192).contains(&width) && (1..=8192).contains(&height),
        "QLIE screen geometry"
    );
    let mut proj = project(
        name,
        [width, height],
        "qlie",
        json!({
            "script":"startup.s",
            "assets":assets,
            "canvas":[width,height],
            "executable":executable,
            "loose_overrides":loose_overrides,
        }),
    );
    if !loose_fonts.is_empty() {
        proj["fonts"] = json!(loose_fonts);
    }
    Ok(Some(Plan {
        engine: "QLIE",
        project: proj,
        mounts,
        profiles: std::collections::BTreeMap::from([(
            "game".into(),
            json!({"limits":{"max_entry_size":1024u64*1024*1024},"parameters":{"qlie/pack":parameters}}),
        )]),
        evidence: Vec::new(),
    }))
}

fn pack_sort_key(file: &str) -> (bool, u32, String) {
    let lower = file.to_ascii_lowercase();
    let number = lower
        .strip_prefix("data")
        .and_then(|rest| rest.strip_suffix(".pack"))
        .and_then(|digits| digits.parse::<u32>().ok());
    (number.is_none(), number.unwrap_or(0), lower)
}

fn safe_font_alias(stem: &str, index: usize, existing: &std::collections::BTreeMap<String, String>) -> String {
    let mut alias = String::with_capacity(stem.len());
    for b in stem.bytes() {
        if b.is_ascii_alphanumeric() {
            alias.push((b as char).to_ascii_lowercase());
        } else if matches!(b, b'-' | b'_') {
            alias.push(b as char);
        } else if matches!(b, b' ' | b'.') {
            alias.push('-');
        }
    }
    let valid_base = !alias.is_empty()
        && alias.len() <= 128
        && alias != "default"
        && !alias.starts_with("__font")
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let base = if valid_base {
        alias
    } else {
        format!("qlie-patch-font-{index}")
    };
    if !existing.contains_key(&base) {
        return base;
    }
    format!("qlie-patch-font-{index}")
}

fn catalog_loose_fonts(
    dir: &SourcePath,
    names: &[String],
    capability: &SourcePath,
) -> Result<std::collections::BTreeMap<String, String>> {
    let mut candidates = Vec::new();
    for entry_name in names {
        if entry_name.starts_with('.') {
            continue;
        }
        let lower = entry_name.to_ascii_lowercase();
        if matches!(lower.as_str(), "font" | "fonts") {
            let sub = dir.join(entry_name);
            if let Ok(full_sub) = sub.canonicalize() {
                if full_sub.starts_with(capability) && full_sub.is_dir() {
                    if let Ok(sub_names) = listing(&full_sub) {
                        for file in sub_names {
                            candidates.push(format!("{entry_name}/{file}"));
                        }
                    }
                }
            }
        } else {
            candidates.push(entry_name.clone());
        }
    }
    let mut fonts = std::collections::BTreeMap::new();
    for relative in candidates {
        if fonts.len() >= 8 {
            break;
        }
        let lower = relative.to_ascii_lowercase();
        if !lower.ends_with(".ttf") && !lower.ends_with(".otf") && !lower.ends_with(".ttc") {
            continue;
        }
        let Ok(full) = dir.join(&relative).canonicalize() else {
            continue;
        };
        if !full.starts_with(capability) {
            continue;
        }
        let Ok(meta) = full.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
            continue;
        }
        let Ok(mut file) = crate::source_path::SourceFile::open(full) else {
            continue;
        };
        let mut header = [0u8; 4];
        if std::io::Read::read_exact(&mut file, &mut header).is_err() {
            continue;
        }
        if !matches!(&header, [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"ttcf" | b"true") {
            continue;
        }
        let file_name = relative.rsplit('/').next().unwrap_or(&relative);
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if stem.is_empty() || stem.eq_ignore_ascii_case("default") || stem.to_ascii_lowercase().starts_with("__font") {
            continue;
        }
        let alias = safe_font_alias(stem, fonts.len(), &fonts);
        fonts.insert(alias, relative);
    }
    Ok(fonts)
}

/// Fully extracted commercial installs can carry thousands of loose
/// directories and files. The catalog itself admits 65536 entries, and the
/// walk is already bounded by depth and canonical containment, so these limits
/// only need to stop pathological trees rather than ordinary large installs.
const CATALOG_DEPTH_LIMIT: usize = 16;
const MOVIE_DIRECTORY_LIMIT: usize = 4_096;
const MOVIE_FILE_LIMIT: usize = 16_384;
const LOOSE_DIRECTORY_LIMIT: usize = 16_384;
const LOOSE_FILE_LIMIT: usize = 65_536;

fn catalog_movies(
    dir: &SourcePath,
    movie: &str,
    assets: &mut std::collections::BTreeMap<String, String>,
) -> Result<()> {
    let capability = dir.canonicalize()?;
    let mut pending = vec![(movie.to_owned(), 0)];
    let mut visited = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeMap::new();
    while let Some((relative, depth)) = pending.pop() {
        ensure!(
            depth <= CATALOG_DEPTH_LIMIT && visited.len() < MOVIE_DIRECTORY_LIMIT,
            "QLIE movie directory budget"
        );
        let directory = dir.join(&relative).canonicalize()?;
        ensure!(directory.starts_with(&capability), "QLIE movie directory escapes game root");
        ensure!(visited.insert(directory.to_string()), "QLIE cyclic movie directory");
        for entry in directory.read_dir()? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("QLIE non-Unicode movie filename"))?;
            let actual = format!("{relative}/{name}");
            let full = dir.join(&actual).canonicalize()?;
            ensure!(full.starts_with(&capability), "QLIE movie file escapes game root");
            let metadata = full.metadata()?;
            if metadata.is_dir() {
                pending.push((actual, depth + 1));
            } else if metadata.is_file() {
                ensure!(files.len() < MOVIE_FILE_LIMIT, "QLIE movie file count budget");
                let logical = crysirror_qlie::program::canonical(&actual)?;
                ensure!(!files.contains_key(&logical), "QLIE ambiguous normalized movie filename: {logical}");
                files.insert(logical, actual);
            }
        }
    }
    for (logical, actual) in files {
        ensure!(assets.len() < 65536, "QLIE resource catalog limit");
        assets.entry(logical).or_insert(actual);
    }
    Ok(())
}

fn catalog_loose_overrides(
    dir: &SourcePath,
    names: &[String],
    assets: &mut std::collections::BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let capability = dir.canonicalize()?;
    let mut visited = std::collections::BTreeSet::new();
    let mut files = std::collections::BTreeMap::new();
    let mut pending = Vec::new();
    for entry_name in names {
        if entry_name.starts_with('.') {
            continue;
        }
        let full = dir.join(entry_name).canonicalize()?;
        ensure!(
            full.starts_with(&capability),
            "QLIE loose asset escapes game root"
        );
        let metadata = full.metadata()?;
        if metadata.is_dir() {
            if matches!(
                entry_name.to_ascii_lowercase().as_str(),
                "gamedata" | "dll" | "savedata" | "pcsavedata" | "movie"
            ) {
                continue;
            }
            pending.push((entry_name.clone(), 0usize));
        } else if metadata.is_file() {
            let logical = crysirror_qlie::program::canonical(entry_name)?;
            if assets.contains_key(&logical) {
                ensure!(
                    files.len() < LOOSE_FILE_LIMIT,
                    "QLIE loose override file count budget"
                );
                ensure!(
                    !files.contains_key(&logical),
                    "QLIE ambiguous normalized loose filename: {logical}"
                );
                files.insert(logical, entry_name.clone());
            }
        }
    }
    while let Some((relative, depth)) = pending.pop() {
        ensure!(
            depth <= CATALOG_DEPTH_LIMIT && visited.len() < LOOSE_DIRECTORY_LIMIT,
            "QLIE loose override directory budget"
        );
        let directory = dir.join(&relative).canonicalize()?;
        ensure!(
            directory.starts_with(&capability),
            "QLIE loose override directory escapes game root"
        );
        ensure!(visited.insert(directory.to_string()), "QLIE cyclic loose override directory");
        for entry in directory.read_dir()? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("QLIE non-Unicode loose filename"))?;
            if name.starts_with('.') {
                continue;
            }
            let actual = format!("{relative}/{name}");
            let full = dir.join(&actual).canonicalize()?;
            ensure!(
                full.starts_with(&capability),
                "QLIE loose asset escapes game root"
            );
            let metadata = full.metadata()?;
            if metadata.is_dir() {
                pending.push((actual, depth + 1));
            } else if metadata.is_file() {
                ensure!(
                    files.len() < LOOSE_FILE_LIMIT,
                    "QLIE loose override file count budget"
                );
                let logical = crysirror_qlie::program::canonical(&actual)?;
                ensure!(
                    !files.contains_key(&logical),
                    "QLIE ambiguous normalized loose filename: {logical}"
                );
                files.insert(logical, actual);
            }
        }
    }
    let mut loose = Vec::with_capacity(files.len());
    for (logical, actual) in files {
        ensure!(assets.len() < 65536, "QLIE resource catalog limit");
        loose.push(actual.clone());
        insert_asset_with_encoding_aliases(assets, logical, actual);
    }
    loose.sort();
    Ok(loose)
}

fn insert_asset_with_encoding_aliases(
    assets: &mut std::collections::BTreeMap<String, String>,
    logical: String,
    actual: String,
) {
    if !logical.is_ascii() {
        for alt in [
            crysirror_qlie::program::sjis_filename(&logical),
            crysirror_qlie::program::gbk_filename(&logical),
        ]
        .into_iter()
        .flatten()
        {
            if let Ok(alt_key) = crysirror_qlie::program::canonical(&alt) {
                if alt_key != logical && assets.contains_key(&alt_key) {
                    assets.insert(alt_key, actual.clone());
                }
            }
        }
    }
    assets.insert(logical, actual);
}

fn read_loose_text(
    dir: &SourcePath,
    capability: &SourcePath,
    relative: &str,
) -> Result<Option<String>> {
    let candidate = dir.join(relative);
    let Ok(full) = candidate.canonicalize() else {
        return Ok(None);
    };
    ensure!(
        full.starts_with(capability),
        "QLIE loose asset escapes game root"
    );
    if !full.metadata()?.is_file() {
        return Ok(None);
    }
    let source = Reader(Mutex::new(crate::source_path::SourceFile::open(full)?));
    Ok(Some(crysirror_qlie::program::decode_text(
        &crysirror_resource::read_all(&source, 65536)?,
    )?))
}

fn is_tool_exe(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "support", "setup", "config", "uninst", "launcher", "update", "crash",
        "エンジン設定",
    ]
    .iter()
    .any(|t| lower.contains(t))
}

fn read_pe_bytes(dir: &SourcePath, capability: &SourcePath, name: &str) -> Option<Vec<u8>> {
    let full = dir.join(name).canonicalize().ok()?;
    if !full.starts_with(capability) {
        return None;
    }
    let file = crate::source_path::SourceFile::open(full).ok()?;
    let source = Reader(Mutex::new(file));
    let bytes = crysirror_resource::read_all(
        &source,
        crysirror_resource::pe::MAX_PE_BYTES as u64,
    )
    .ok()?;
    crysirror_resource::pe::PeData::parse(&bytes).ok()?;
    Some(bytes)
}

fn has_icon_key_in_pe_bytes(bytes: &[u8]) -> bool {
    let Ok(pe) = crysirror_resource::pe::PeData::parse(bytes) else {
        return false;
    };
    let Ok(resources) = pe.raw_resources(
        &crysirror_resource::pe::PeResourceName::Id(10),
        &|| Ok(()),
    ) else {
        return false;
    };
    const COMPONENT: &[u8] = b"\x06TImage\x0cIconKeyImage";
    resources.into_iter().any(|r| {
        matches!(
            r.name,
            crysirror_resource::pe::PeResourceName::Name(ref n)
                if n.eq_ignore_ascii_case("TFORM1")
        ) && r.bytes.starts_with(b"TPF0")
            && r.bytes.windows(COMPONENT.len()).any(|w| w == COMPONENT)
    })
}

fn has_qlie_icon_key(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    read_pe_bytes(dir, capability, name)
        .is_some_and(|bytes| has_icon_key_in_pe_bytes(&bytes))
}

fn has_qlie_engine_markers(bytes: &[u8]) -> bool {
    bytes.windows(4).any(|w| w == b"1PC\xff")
        && (bytes.windows(10).any(|w| w == b"HashVer1.3")
            || bytes.windows(10).any(|w| w == b"HashVer1.4")
            || bytes.windows(11).any(|w| w == b"FilePackVer"))
}

fn has_qlie_engine_markers_file(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    read_pe_bytes(dir, capability, name).is_some_and(|bytes| has_qlie_engine_markers(&bytes))
}

fn is_qlie_lane_feedback_only(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    let Some(bytes) = read_pe_bytes(dir, capability, name) else {
        return false;
    };
    has_qlie_engine_markers(&bytes)
        && bytes
            .windows(4)
            .any(|w| w == &0xFEC9_753Eu32.to_le_bytes())
        && !bytes
            .windows(4)
            .any(|w| w == &0x0085_F532u32.to_le_bytes())
        && !has_icon_key_in_pe_bytes(&bytes)
}

fn is_evb_exe(dir: &SourcePath, capability: &SourcePath, name: &str) -> bool {
    let Some(evb_format) = crysirror_formats_arc::legacy_archive("evb/container") else {
        return false;
    };
    let Ok(full) = dir.join(name).canonicalize() else {
        return false;
    };
    if !full.starts_with(capability) {
        return false;
    }
    let Ok(file) = crate::source_path::SourceFile::open(full) else {
        return false;
    };
    let source = Reader(Mutex::new(file));
    evb_format
        .probe(&source)
        .is_ok_and(|probe| probe.confidence > 0)
}

fn selected_executable(
    dir: &SourcePath,
    names: &[String],
    explicit_exe: Option<&str>,
) -> Result<Option<String>> {
    let Some(selected) = explicit_exe else {
        return Ok(qlie_main_exe(dir, names));
    };
    let actual = find(names, selected).context("QLIE executable missing")?;
    let file = dir.join(actual).canonicalize()?;
    ensure!(
        file.starts_with(&dir.canonicalize()?) && file.metadata()?.is_file(),
        "invalid QLIE executable"
    );
    Ok(Some(actual.clone()))
}

fn qlie_main_exe(dir: &SourcePath, names: &[String]) -> Option<String> {
    let exes: Vec<&String> = with_ext(names, "exe")
        .filter(|n| !is_tool_exe(n))
        .collect();
    if let Some(e) = exes.iter().find(|e| {
        find(names, &format!("{e}.sig")).is_some() || find(names, &format!("{e}.emb")).is_some()
    }) {
        return Some((*e).clone());
    }
    if exes.len() <= 1 {
        return exes.first().map(|e| (*e).clone());
    }
    let sized: Vec<(String, u64)> = exes
        .into_iter()
        .map(|e| {
            let len = dir.join(e).metadata().map(|m| m.len()).unwrap_or(0);
            (e.clone(), len)
        })
        .collect();
    let max_pe = crysirror_resource::pe::MAX_PE_BYTES as u64;
    if let Ok(capability) = dir.canonicalize() {
        if let Some((best, _)) = sized
            .iter()
            .filter(|(n, len)| {
                *len <= max_pe
                    && !is_evb_exe(dir, &capability, n)
                    && has_qlie_icon_key(dir, &capability, n)
            })
            .min_by_key(|(_, len)| *len)
        {
            return Some(best.clone());
        }
        if let Some((best, _)) = sized
            .iter()
            .filter(|(n, len)| {
                *len <= max_pe
                    && !is_evb_exe(dir, &capability, n)
                    && has_qlie_engine_markers_file(dir, &capability, n)
            })
            .min_by_key(|(_, len)| *len)
        {
            return Some(best.clone());
        }
    }
    if let Some((best, _)) = sized
        .iter()
        .filter(|(_, len)| *len <= max_pe)
        .max_by_key(|(_, len)| *len)
    {
        return Some(best.clone());
    }
    sized.into_iter().max_by_key(|(_, len)| *len).map(|(n, _)| n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        path::{Mount, VfsPath},
        service::ClientStorage,
        state::ClientId,
        vfs::MemoryProvider,
    };
    use crysirror_runtime::vfs::DiskVfs;

    #[test]
    fn loose_override_catalog_replaces_pack_spelling_and_skips_host_dirs() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        std::fs::create_dir_all(p.join("script/extras")).unwrap();
        std::fs::write(p.join("script/extras/list.txt"), b"").unwrap();
        std::fs::write(p.join("script/patch.s"), b"\\end\n").unwrap();
        std::fs::write(p.join("startup.s"), b"\\end\n").unwrap();
        std::fs::write(p.join("Readme.txt"), b"readme").unwrap();
        std::fs::write(p.join("ERRORLOG.txt"), b"err").unwrap();
        std::fs::write(p.join("game.exe"), b"MZ").unwrap();
        std::fs::create_dir_all(p.join("DLL")).unwrap();
        std::fs::write(p.join("DLL/Copyright.txt"), b"c").unwrap();
        std::fs::create_dir_all(p.join("GameData/System")).unwrap();
        std::fs::write(p.join("GameData/System/config.txt"), b"cfg").unwrap();
        std::fs::create_dir_all(p.join("SaveData")).unwrap();
        std::fs::write(p.join("SaveData/SavePath.txt"), b"save").unwrap();
        std::fs::create_dir_all(p.join(".hidden")).unwrap();
        std::fs::write(p.join(".hidden/ignore.txt"), b"hid").unwrap();

        let source = SourcePath::local(p);
        let names = listing(&source).unwrap();
        let mut assets = std::collections::BTreeMap::from([
            (
                "script/extras/list.txt".to_owned(),
                "Script/DVDMediaCheck/list.txt".to_owned(),
            ),
            ("startup.s".to_owned(), "Startup.s".to_owned()),
        ]);
        let loose = catalog_loose_overrides(&source, &names, &mut assets).unwrap();
        assert_eq!(
            loose,
            vec![
                "script/extras/list.txt",
                "script/patch.s",
                "startup.s",
            ]
        );

        assert_eq!(
            assets.get("script/extras/list.txt").map(String::as_str),
            Some("script/extras/list.txt")
        );
        assert_eq!(
            assets.get("script/patch.s").map(String::as_str),
            Some("script/patch.s")
        );
        assert_eq!(assets.get("startup.s").map(String::as_str), Some("startup.s"));
        for excluded in [
            "readme.txt",
            "errorlog.txt",
            "game.exe",
            "dll/copyright.txt",
            "gamedata/system/config.txt",
            "savedata/savepath.txt",
            ".hidden/ignore.txt",
        ] {
            assert!(!assets.contains_key(excluded), "unexpected catalog entry: {excluded}");
        }
    }

    #[test]
    fn loose_files_overlay_prefers_loose_then_higher_pack_then_lower_pack() {
        let assets_dir = tempfile::tempdir().unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(assets_dir.path().join("script/extras")).unwrap();
        std::fs::write(assets_dir.path().join("script/extras/list.txt"), b"").unwrap();

        let mut fs = DiskVfs::new(assets_dir.path(), state_dir.path()).unwrap();
        fs.register(ClientId(1), "qlie", "test").unwrap();

        let mut data0 = MemoryProvider::new();
        data0.insert("script/extras/list.txt", b"pack0".to_vec()).unwrap();
        data0.insert("shared.txt", b"from_pack0".to_vec()).unwrap();
        data0.insert("only0.txt", b"only0".to_vec()).unwrap();

        let mut data1 = MemoryProvider::new();
        data1.insert("script/extras/list.txt", b"pack1".to_vec()).unwrap();
        data1.insert("shared.txt", b"from_pack1".to_vec()).unwrap();

        // Mount data0 then data1 via normal mount_provider (LIFO), then LooseFiles on top.
        fs.mount_provider(ClientId(1), "", Arc::new(data0)).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(data1)).unwrap();
        fs.mount_loose_files(
            ClientId(1),
            vec!["script/extras/list.txt".to_owned()],
        )
        .unwrap();

        let storage = fs.storage(ClientId(1)).unwrap();
        let list_path = VfsPath::new(Mount::Asset, "script/extras/list.txt").unwrap();
        assert!(storage.read(&list_path).unwrap().is_empty());
        assert_eq!(storage.open_asset(&list_path).unwrap().len().unwrap(), 0);
        assert!(storage.serving_container(&list_path).is_none());
        assert_eq!(
            storage.read(&VfsPath::new(Mount::Asset, "shared.txt").unwrap()).unwrap(),
            b"from_pack1"
        );
        assert_eq!(
            storage.read(&VfsPath::new(Mount::Asset, "only0.txt").unwrap()).unwrap(),
            b"only0"
        );
        assert_eq!(
            storage.metadata(Mount::Asset, "script/nonexistent.txt").unwrap(),
            None
        );
    }

    #[test]
    fn explicit_executable_uses_installed_spelling_and_never_silently_falls_back() {
        let game = tempfile::tempdir().unwrap();
        std::fs::write(game.path().join("Other.exe"), [1; 16]).unwrap();
        std::fs::write(game.path().join("Game.EXE"), [2; 8]).unwrap();
        let dir = SourcePath::local(game.path());
        let names = listing(&dir).unwrap();
        assert_eq!(
            selected_executable(&dir, &names, Some("game.exe")).unwrap().as_deref(),
            Some("Game.EXE")
        );
        assert!(selected_executable(&dir, &names, Some("missing.exe")).is_err());
    }

    #[test]
    fn qlie_main_exe_skips_oversized_packed_exe_and_prefers_in_budget_candidate() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        std::fs::write(p.join("native_game.exe"), vec![0u8; 1000]).unwrap();
        let oversized = std::fs::File::create(p.join("packed_cn.exe")).unwrap();
        oversized
            .set_len(crysirror_resource::pe::MAX_PE_BYTES as u64 + 1024)
            .unwrap();
        std::fs::write(p.join("UnInstall.exe"), vec![0u8; 2000]).unwrap();

        let source = SourcePath::local(p);
        let names = listing(&source).unwrap();
        assert_eq!(qlie_main_exe(&source, &names).as_deref(), Some("native_game.exe"));
    }

    #[test]
    fn pack_sort_key_orders_data_numeric_before_named_and_handles_a_prefix() {
        let mut names = vec![
            "patch.pack",
            "ata.pack",
            "data10.pack",
            "Data2.pack",
            "data0.pack",
            "a_extra.pack",
        ];
        names.sort_by_key(|s| pack_sort_key(s));
        assert_eq!(
            names,
            vec![
                "data0.pack",
                "Data2.pack",
                "data10.pack",
                "a_extra.pack",
                "ata.pack",
                "patch.pack",
            ]
        );
    }

    #[test]
    fn catalog_loose_fonts_registers_valid_headers_and_skips_invalid_or_default() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        let capability = SourcePath::local(p).canonicalize().unwrap();
        std::fs::create_dir_all(p.join("Fonts")).unwrap();
        std::fs::write(p.join("default.ttf"), b"\x00\x01\x00\x00test").unwrap();
        std::fs::write(p.join("CustomFont.otf"), b"OTTOtest").unwrap();
        std::fs::write(p.join("Fonts/patch_sc.ttc"), b"ttf\0").unwrap(); // invalid header
        std::fs::write(p.join("Fonts/PatchCJK.ttc"), b"ttcftest").unwrap();
        std::fs::write(p.join("Fonts/中文字体.ttf"), b"\x00\x01\x00\x00cjk").unwrap();

        let source = SourcePath::local(p);
        let names = listing(&source).unwrap();
        let fonts = catalog_loose_fonts(&source, &names, &capability).unwrap();
        assert_eq!(fonts.get("customfont").map(String::as_str), Some("CustomFont.otf"));
        assert!(!fonts.contains_key("default"));
        assert!(!fonts.values().any(|v| v == "default.ttf"));
        assert_eq!(fonts.get("patchcjk").map(String::as_str), Some("Fonts/PatchCJK.ttc"));
        assert!(!fonts.values().any(|v| v.ends_with("patch_sc.ttc")));
        assert!(fonts.values().any(|v| v.ends_with("中文字体.ttf")));
        assert_eq!(fonts.len(), 3);
    }

    #[test]
    fn insert_asset_with_encoding_aliases_overrides_cp932_entry_with_gbk_mojibake_overlay() {
        let mut assets = std::collections::BTreeMap::from([(
            "scenario/本編/w00_op_01.s".to_owned(),
            "scenario/本編/w00_op_01.s".to_owned(),
        )]);
        insert_asset_with_encoding_aliases(
            &mut assets,
            "scenario/杮曇/w00_op_01.s".to_owned(),
            "scenario/杮曇/w00_op_01.s".to_owned(),
        );
        assert_eq!(
            assets.get("scenario/本編/w00_op_01.s").map(String::as_str),
            Some("scenario/杮曇/w00_op_01.s")
        );
        assert_eq!(
            assets.get("scenario/杮曇/w00_op_01.s").map(String::as_str),
            Some("scenario/杮曇/w00_op_01.s")
        );
    }

    #[test]
    fn qlie_main_exe_prefers_native_engine_markers_and_detects_lane_feedback_only() {
        let make_pe = |payload: &[u8]| -> Vec<u8> {
            let mut pe = vec![0u8; 0x200 + payload.len().max(0x200)];
            pe[0..2].copy_from_slice(b"MZ");
            pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            pe[0x80..0x84].copy_from_slice(b"PE\0\0");
            pe[0x84..0x86].copy_from_slice(&0x014cu16.to_le_bytes()); // x86
            pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // 1 section
            pe[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes()); // SizeOfOptionalHeader
            pe[0x96..0x98].copy_from_slice(&0x0102u16.to_le_bytes()); // EXECUTABLE_IMAGE | 32BIT
            let opt = 0x98usize;
            pe[opt..opt + 2].copy_from_slice(&0x010bu16.to_le_bytes()); // PE32
            pe[opt + 0x1c..opt + 0x20].copy_from_slice(&0x0040_0000u32.to_le_bytes());
            pe[opt + 0x20..opt + 0x24].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[opt + 0x24..opt + 0x28].copy_from_slice(&0x200u32.to_le_bytes());
            pe[opt + 0x38..opt + 0x3c].copy_from_slice(&0x2000u32.to_le_bytes());
            pe[opt + 0x3c..opt + 0x40].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfHeaders
            let sec = opt + 0xe0;
            pe[sec..sec + 5].copy_from_slice(b".text");
            let raw_len = payload.len().max(0x200) as u32;
            pe[sec + 8..sec + 12].copy_from_slice(&raw_len.to_le_bytes());
            pe[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
            pe[sec + 16..sec + 20].copy_from_slice(&raw_len.to_le_bytes());
            pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
            pe[0x200..0x200 + payload.len()].copy_from_slice(payload);
            pe
        };

        let root = tempfile::tempdir().unwrap();
        let p = root.path();

        let mut lf_payload = Vec::new();
        lf_payload.extend_from_slice(b"1PC\xff");
        lf_payload.extend_from_slice(b"HashVer1.3");
        lf_payload.extend_from_slice(&0xFEC9_753Eu32.to_le_bytes());

        let mut mt_payload = lf_payload.clone();
        mt_payload.extend_from_slice(&0x0085_F532u32.to_le_bytes());

        let mut wrapper_payload = vec![0u8; 4096];
        wrapper_payload[..4].copy_from_slice(b"NOPE");

        std::fs::write(p.join("エンジン設定.exe"), make_pe(&lf_payload)).unwrap();
        std::fs::write(p.join("native.exe"), make_pe(&lf_payload)).unwrap();
        std::fs::write(p.join("mt.exe"), make_pe(&mt_payload)).unwrap();
        std::fs::write(p.join("wrapper.exe"), make_pe(&wrapper_payload)).unwrap();

        let source = SourcePath::local(p);
        let capability = source.canonicalize().unwrap();
        // Exclude mt.exe to simulate a folder with tool + native + larger wrapper.
        let names = vec![
            "エンジン設定.exe".to_owned(),
            "native.exe".to_owned(),
            "wrapper.exe".to_owned(),
        ];
        assert_eq!(qlie_main_exe(&source, &names).as_deref(), Some("native.exe"));
        assert!(is_qlie_lane_feedback_only(&source, &capability, "native.exe"));
        assert!(!is_qlie_lane_feedback_only(&source, &capability, "mt.exe"));
        assert!(!is_qlie_lane_feedback_only(&source, &capability, "wrapper.exe"));
    }
}

#[cfg(test)]
mod pack_tests {
    use super::*;
    #[test]
    fn play_detection_reads_encrypted_settings_and_keeps_the_mount_profile() {
        // FilePack 1.0 without an executable or key companion.
        let game = tempfile::tempdir().unwrap();
        let mut payload = Vec::new();
        let mut table = Vec::new();
        for (name, plain) in [
            ("startup.s", b"; start".as_slice()),
            ("system/etc/game.txt", b"ScreenWidth=672\r\nScreenHeight=432\r\n".as_slice()),
        ] {
            let mut data = plain.to_vec();
            crysirror_resource::lane_feedback::encrypt(&mut data, 0);
            let n = data.len() as u32;
            let seed = (0xc4u8 ^ 0x3e).wrapping_add(name.len() as u8);
            table.extend((name.len() as u16).to_le_bytes());
            table.extend(name.bytes().enumerate().map(|(index, byte)| {
                let i = (index + 1) as u8;
                byte ^ (i ^ seed).wrapping_add(i)
            }));
            table.extend((payload.len() as u64).to_le_bytes());
            for word in [n, n, 0, 1, 0] { table.extend(word.to_le_bytes()); }
            payload.extend(data);
        }
        let offset = payload.len() as u64;
        payload.extend(table);
        payload.extend(b"FilePackVer1.0\0\0");
        payload.extend(2u32.to_le_bytes());
        payload.extend(offset.to_le_bytes());
        std::fs::write(game.path().join("data1.pack"), payload).unwrap();
        let plan = crate::detect::detect(game.path()).unwrap();
        assert_eq!(plan.engine, "QLIE");
        assert_eq!(plan.mounts.len(), 1);
        let profile = plan.mounts[0].options["profile"].as_str().unwrap();
        assert_eq!(plan.profiles[profile]["parameters"]["qlie/pack"]["basic"], true);
        assert_eq!(
            plan.project["clients"][0]["config"]["canvas"],
            serde_json::json!([672, 432])
        );
    }
}
