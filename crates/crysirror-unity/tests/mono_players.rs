// SPDX-License-Identifier: MPL-2.0
//! Installed Unity 2017–2019 Mono players: type-tree coverage of player files
//! (built without trees) from the same installation's AssetBundles and the
//! managed assemblies. Ignored by default:
//! `MONO_DATA=<Game_Data> MONO_ABDATA=<abdata> cargo test --release -p crysirror-unity --test mono_players -- --ignored --nocapture`
use crysirror_core::service::AssetReader;
use crysirror_unity::{SerializedFile, TreeRegistry, bundle::Bundle, class_id};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

struct File(Mutex<std::fs::File>);
impl AssetReader for File {
    fn len(&self) -> crysirror_core::Result<u64> {
        let f = self.0.lock().unwrap();
        f.metadata().map(|m| m.len()).map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = self.0.lock().unwrap();
        f.seek(SeekFrom::Start(at)).and_then(|_| f.read(out)).map_err(|e| crysirror_core::Error::Io(e.to_string()))
    }
}

fn open(path: &Path) -> Arc<dyn AssetReader> {
    Arc::new(File(Mutex::new(std::fs::File::open(path).unwrap())))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Every tree of the installation's bundles.
fn bundle_registry(abdata: &Path) -> (TreeRegistry, usize) {
    let mut files = Vec::new();
    walk(abdata, &mut files);
    let mut registry = TreeRegistry::default();
    let mut bundles = 0;
    for path in files {
        let mut head = [0u8; 8];
        use std::io::Read;
        if std::fs::File::open(&path).and_then(|mut f| f.read_exact(&mut head)).is_err() || &head[..7] != b"UnityFS" {
            continue;
        }
        let Ok(bundle) = Bundle::open(open(&path)) else { continue };
        bundles += 1;
        for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
            if let Ok(file) = SerializedFile::open(bundle.reader(node)) {
                registry.add(&file);
            }
        }
    }
    (registry, bundles)
}

#[test]
#[ignore = "needs MONO_DATA and MONO_ABDATA"]
fn player_file_tree_coverage() {
    let data = PathBuf::from(std::env::var_os("MONO_DATA").unwrap());
    let abdata = PathBuf::from(std::env::var_os("MONO_ABDATA").unwrap());
    let (registry, bundles) = bundle_registry(&abdata);
    eprintln!("{bundles} bundles; registry {:?} (classes, scripts)", registry.len());
    let mut names: Vec<_> = std::fs::read_dir(&data)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            (n.starts_with("level") && !n.ends_with(".resS")) || n.ends_with(".assets") || n == "globalgamemanagers"
        })
        .collect();
    names.sort();
    let mut missing: BTreeMap<i32, usize> = BTreeMap::new();
    let mut covered: BTreeMap<i32, usize> = BTreeMap::new();
    let mut scripts_missing = BTreeSet::new();
    let mut scripts = 0;
    for path in names {
        let file = match SerializedFile::open(open(&path)) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{}: {e:#}", path.display());
                continue;
            }
        };
        for info in &file.objects {
            let ty = info.type_index.and_then(|i| file.types.get(i));
            let script = ty.and_then(|t| t.script_id);
            if file.tree(info).is_some() {
                *covered.entry(info.class_id).or_default() += 1;
                continue;
            }
            if info.class_id == class_id::MONO_BEHAVIOUR {
                scripts += 1;
                if registry.lookup(info.class_id, script).is_none() {
                    scripts_missing.insert(script);
                }
                continue;
            }
            if registry.lookup(info.class_id, None).is_some() {
                *covered.entry(info.class_id).or_default() += 1;
            } else {
                *missing.entry(info.class_id).or_default() += 1;
            }
        }
    }
    eprintln!("covered classes {covered:?}");
    eprintln!("classes without a tree {missing:?}");
    eprintln!("{scripts} MonoBehaviours; {} script ids without a bundle tree", scripts_missing.len());
}

/// `MONO_DATA=<Game_Data>`: every engine object of a player without type trees
/// decodes completely under the built-in class layouts.
#[test]
#[ignore = "needs MONO_DATA"]
fn built_in_layouts_decode_every_engine_object() {
    let data = PathBuf::from(std::env::var_os("MONO_DATA").unwrap());
    let mut names: Vec<_> = std::fs::read_dir(&data)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            (n.starts_with("level") && !n.contains('.')) || n.ends_with(".assets") || n == "globalgamemanagers"
        })
        .collect();
    names.sort();
    let mut decoded = 0;
    let mut failures: BTreeMap<(i32, String), usize> = BTreeMap::new();
    for path in names {
        let file = SerializedFile::open(open(&path)).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
        let mut registry = TreeRegistry::default();
        for (class, tree) in crysirror_unity::layouts::for_version(&file.unity_version) {
            registry.insert_class(class, tree);
        }
        for info in file.objects.iter().filter(|i| i.class_id != class_id::MONO_BEHAVIOUR) {
            match file.decode_using(info, &registry) {
                Ok(_) => decoded += 1,
                Err(e) => *failures.entry((info.class_id, format!("{e:#}").replace(&info.path_id.to_string(), "#"))).or_default() += 1,
            }
        }
    }
    eprintln!("{decoded} objects decoded; failures {failures:#?}");
    assert!(failures.is_empty());
}
