// SPDX-License-Identifier: MPL-2.0
//! Type trees for player files built without them: harvested from the
//! installation's own AssetBundles (scanned until every class and script
//! the player files use is covered), then derived from managed metadata
//! for scripts no bundle carries.
use crate::{SerializedFile, TreeRegistry, bundle::Bundle, class_id, managed_gen::Generator};
use anyhow::{Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use std::collections::{HashSet, VecDeque};

const MAX_SCANNED_FILES: usize = 200_000;

pub(crate) fn player_file_names(storage: &dyn ClientStorage, data_dir: &str) -> Result<Vec<String>> {
    let mut names: Vec<String> = storage
        .list(Mount::Asset, data_dir)?
        .into_iter()
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            ((l.starts_with("level") && l[5..].chars().all(|c| c.is_ascii_digit()))
                || l.ends_with(".assets")
                || matches!(l.as_str(), "maindata" | "globalgamemanagers"))
                && !l.ends_with(".ress")
        })
        .collect();
    names.sort();
    Ok(names)
}

const BUILTIN_RESOURCES: &str = "Resources/unity default resources";

/// A serialized file's external reference as a data-directory path: the
/// player names its built-in resources `library/…`, stored under `Resources/`.
fn external_path(name: &str) -> String {
    match name.get(..8) {
        Some(prefix) if prefix.eq_ignore_ascii_case("library/") => format!("Resources/{}", &name[8..]),
        _ => name.to_owned(),
    }
}

/// Transform, Mesh, AnimationClip, TrailRenderer, RenderSettings, Light,
/// LineRenderer and ParticleSystem contain every value type scripts share
/// with engine classes: vectors, bounds, curves, gradients.
pub(crate) const LAYOUTS_WITH_VALUE_TYPES: [i32; 8] = [4, 43, 74, 96, 104, 108, 120, 198];

struct Wanted {
    script: [u8; 16],
    file: String,
    sample: i64,
    script_file_id: i32,
    script_path_id: i64,
}

pub(crate) fn build(
    storage: &dyn ClientStorage,
    data_dir: &str,
    cancel: &dyn Fn() -> Result<()>,
    log: &mut Vec<String>,
) -> Result<TreeRegistry> {
    discover(storage, data_dir, cancel, log, None)
}

pub(crate) struct ScriptSample {
    pub script: [u8; 16],
    pub class: String,
    pub assembly: String,
    pub file: String,
    pub path_id: i64,
}

pub(crate) fn discover(
    storage: &dyn ClientStorage,
    data_dir: &str,
    cancel: &dyn Fn() -> Result<()>,
    log: &mut Vec<String>,
    mut deferred: Option<&mut Vec<ScriptSample>>,
) -> Result<TreeRegistry> {
    let mut registry = TreeRegistry::default();
    let mut classes = HashSet::new();
    let mut wanted: Vec<Wanted> = Vec::new();
    let open = |name: &str| -> Result<SerializedFile> {
        let p = VfsPath::new(Mount::Asset, &format!("{data_dir}/{name}"))?;
        SerializedFile::open(storage.open_asset(&p)?).with_context(|| format!("Unity file {name}"))
    };
    // The built-in resources contribute only their MonoBehaviours (the
    // IMGUI `GameSkin` GUISkin); their engine classes have fixed layouts.
    let mut sources: Vec<(String, bool)> = player_file_names(storage, data_dir)?.into_iter().map(|n| (n, false)).collect();
    sources.push((BUILTIN_RESOURCES.to_owned(), true));
    for (name, builtin) in sources {
        cancel()?;
        let Ok(file) = open(&name) else { continue };
        if !builtin {
            registry.record_player_script_hashes(&file);
            registry.add(&file);
        }
        for info in &file.objects {
            if file.tree(info).is_some() {
                continue;
            }
            if builtin && info.class_id != class_id::MONO_BEHAVIOUR {
                continue;
            }
            if info.class_id != class_id::MONO_BEHAVIOUR {
                classes.insert(info.class_id);
                continue;
            }
            let Some(script) = info.type_index.and_then(|i| file.types.get(i)).and_then(|t| t.script_id) else { continue };
            if wanted.iter().any(|w| w.script == script) {
                continue;
            }
            let Ok(b) = file.bytes(info) else { continue };
            if b.len() < 28 {
                continue;
            }
            wanted.push(Wanted {
                script,
                file: name.clone(),
                sample: info.path_id,
                script_file_id: i32::from_le_bytes(b[16..20].try_into()?),
                script_path_id: i64::from_le_bytes(b[20..28].try_into()?),
            });
        }
    }
    // MonoScript itself must decode to name the generated scripts.
    classes.insert(class_id::MONO_SCRIPT);
    let covered = |r: &TreeRegistry| {
        classes.iter().all(|&c| r.lookup(c, None).is_some()) && wanted.iter().all(|w| r.lookup(class_id::MONO_BEHAVIOUR, Some(w.script)).is_some())
    };
    // Breadth-first over the installation, bundles first found nearest the root.
    let managed = format!("{data_dir}/Managed").to_ascii_lowercase();
    let mut pending = VecDeque::from([String::new()]);
    let (mut scanned, mut bundles) = (0usize, 0usize);
    while let Some(dir) = pending.pop_front() {
        if covered(&registry) {
            break;
        }
        cancel()?;
        let Ok(names) = storage.list(Mount::Asset, &dir) else { continue };
        for n in names {
            let path = if dir.is_empty() { n.clone() } else { format!("{dir}/{n}") };
            let lower = path.to_ascii_lowercase();
            if lower == managed || lower.ends_with(".dll") || lower.ends_with(".exe") || lower.ends_with(".ress") {
                continue;
            }
            let Some(meta) = storage.metadata(Mount::Asset, &path)? else { continue };
            if meta.is_directory {
                pending.push_back(path);
                continue;
            }
            scanned += 1;
            if scanned > MAX_SCANNED_FILES {
                break;
            }
            if meta.size.unwrap_or(0) < 64 {
                continue;
            }
            let vfs = VfsPath::new(Mount::Asset, &path)?;
            let Ok(reader) = storage.open_asset(&vfs) else { continue };
            let mut head = [0u8; 8];
            if reader.read_at(0, &mut head).ok() != Some(8) || &head[..7] != b"UnityFS" {
                continue;
            }
            let Ok(bundle) = Bundle::open(reader) else { continue };
            bundles += 1;
            for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
                if let Ok(f) = SerializedFile::open(bundle.reader(node)) {
                    registry.add(&f);
                }
            }
            if covered(&registry) {
                break;
            }
        }
    }
    log.push(format!(
        "type trees: {bundles} bundles of {scanned} files scanned, registry {:?} (classes, scripts)",
        registry.len()
    ));
    // Built-in layouts for the rest, admitted when they decode a sample.
    let mut samples: std::collections::HashMap<i32, (String, i64)> = std::collections::HashMap::new();
    let mut version = String::new();
    for name in player_file_names(storage, data_dir)? {
        let Ok(file) = open(&name) else { continue };
        if version.is_empty() {
            version = file.unity_version.clone();
        }
        for info in &file.objects {
            if file.tree(info).is_none() && classes.contains(&info.class_id) && registry.lookup(info.class_id, None).is_none() {
                samples.entry(info.class_id).or_insert_with(|| (name.clone(), info.path_id));
            }
        }
    }
    if let Ok(file) = open(BUILTIN_RESOURCES) {
        for info in &file.objects {
            if info.class_id != class_id::MONO_BEHAVIOUR && file.tree(info).is_none() && registry.lookup(info.class_id, None).is_none() {
                samples.entry(info.class_id).or_insert_with(|| (BUILTIN_RESOURCES.to_owned(), info.path_id));
            }
        }
    }
    let mut admitted = Vec::new();
    let mut rejected = Vec::new();
    for (class, tree) in crate::layouts::for_classes(&version, |id| samples.contains_key(&id)) {
        let Some((file, path_id)) = samples.get(&class) else { continue };
        let fits = open(file).ok().and_then(|f| {
            let info = f.object(*path_id)?;
            let bytes = f.bytes(info).ok()?;
            Some(tree.decode(&bytes).is_ok())
        });
        if fits == Some(true) {
            registry.insert_class(class, tree);
            admitted.push(class);
        } else {
            rejected.push(class);
        }
    }
    if !admitted.is_empty() || !rejected.is_empty() {
        log.push(format!("type trees: built-in layouts for {version}: admitted {admitted:?}, rejected {rejected:?}"));
    }
    let mut uncovered: Vec<i32> = classes.iter().copied().filter(|&c| registry.lookup(c, None).is_none()).collect();
    if !uncovered.is_empty() {
        uncovered.sort_unstable();
        log.push(format!("type trees: player classes without a tree: {uncovered:?}"));
    }
    // A harvested tree must decode the player's own data; bundles may carry
    // another revision of a script under the same id.
    let mut mismatched = 0;
    let mut missing: Vec<&Wanted> = Vec::new();
    let mut opened: std::collections::HashMap<String, SerializedFile> = std::collections::HashMap::new();
    for w in &wanted {
        let Some(tree) = registry.lookup(class_id::MONO_BEHAVIOUR, Some(w.script)) else {
            missing.push(w);
            continue;
        };
        if !opened.contains_key(&w.file)
            && let Ok(f) = open(&w.file)
        {
            opened.insert(w.file.clone(), f);
        }
        let fits = opened.get(&w.file).and_then(|f| {
            let info = f.object(w.sample)?;
            let bytes = f.bytes(info).ok()?;
            Some(tree.decode(&bytes).is_ok() || registry.alternates(w.script).iter().any(|t| t.decode(&bytes).is_ok()))
        });
        if fits == Some(false) {
            mismatched += 1;
            missing.push(w);
        }
    }
    log.push(format!("{} player scripts: {} validated against player data, {} without a tree", wanted.len(), wanted.len() - missing.len(), missing.len() - mismatched));
    if mismatched > 0 {
        log.push(format!("{mismatched} bundle script trees do not match the player data; deriving them"));
    }
    if missing.is_empty() {
        return Ok(registry);
    }
    // Name the scripts through their MonoScript, then derive trees.
    let mut names = Vec::new();
    for w in &missing {
        let Ok(file) = open(&w.file) else { continue };
        let target = if w.script_file_id == 0 {
            Some(file)
        } else {
            file.external(w.script_file_id).ok().map(external_path).and_then(|ext| open(&ext).ok())
        };
        let Some(target) = target else { continue };
        let Some(info) = target.object(w.script_path_id).copied() else { continue };
        let Ok(f) = target.decode_using(&info, &registry) else { continue };
        let (ns, class) = (f.string("m_Namespace").unwrap_or(""), f.string("m_ClassName").unwrap_or(""));
        let class = if ns.is_empty() { class.to_owned() } else { format!("{ns}.{class}") };
        if let Some(out) = deferred.as_deref_mut() {
            out.push(ScriptSample {
                script: w.script, class,
                assembly: f.string("m_AssemblyName").unwrap_or_default().to_owned(),
                file: w.file.clone(), path_id: w.sample,
            });
        } else {
            names.push((w.script, class));
        }
    }
    if deferred.is_some() {
        return Ok(registry);
    }
    let mut asms = Vec::new();
    let mut framework = Vec::new();
    for dll in storage
        .list(Mount::Asset, &format!("{data_dir}/Managed"))
        .unwrap_or_default()
    {
        if !dll.to_ascii_lowercase().ends_with(".dll") {
            continue;
        }
        let p = VfsPath::new(Mount::Asset, &format!("{data_dir}/Managed/{dll}"))?;
        if let Ok(bytes) = storage.read(&p)
            && let Ok(a) = crysirror_dotnet::Assembly::parse(bytes)
        {
            asms.push(a);
            framework.push(is_class_library(&dll));
        }
    }
    let (generated, references): (Vec<_>, _) = {
        let g = Generator::new(asms, &registry)?
            .unity_rules(framework, since(&version, 2020, 1))
            .stable_references(since(&version, 2021, 2))
            .engine_layouts(crate::layouts::for_classes(&version, |id| LAYOUTS_WITH_VALUE_TYPES.contains(&id)).into_iter().map(|(_, tree)| tree));
        let trees = names.iter().map(|(id, class)| (*id, class.clone(), g.mono_behaviour(class))).collect();
        (trees, g.reference_types()?)
    };
    if !references.is_empty() {
        log.push(format!("{} reference type trees derived", references.len()));
        registry.set_reference_types(references);
    }
    let mut failed = 0;
    for (id, class, tree) in generated {
        match tree {
            Ok(t) => registry.insert_script(id, t),
            Err(e) => {
                failed += 1;
                if failed <= 20 {
                    log.push(format!("script tree {class}: {e:#}"));
                }
            }
        }
    }
    log.push(format!("{} script trees derived from managed metadata, {failed} failed", names.len() - failed));
    Ok(registry)
}

/// The .NET class library shipped with the player; Unity serializes none of
/// its types inline (Dictionary, HashSet, Queue … are skipped).
fn is_class_library(dll: &str) -> bool {
    let stem = dll.rsplit_once('.').map_or(dll, |(stem, _)| stem).to_ascii_lowercase();
    stem == "mscorlib" || stem == "netstandard" || stem == "system" || stem.starts_with("system.")
        || stem.starts_with("mono.") || stem.starts_with("microsoft.")
}

/// Generic instance fields serialize from Unity 2020.1; stable reference
/// ids start with 2021.2.
pub(crate) fn since(version: &str, year: u32, release: u32) -> bool {
    let mut parts = version.split(['.', 'a', 'b', 'f', 'p']).map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    (major, minor) >= (year, release)
}
