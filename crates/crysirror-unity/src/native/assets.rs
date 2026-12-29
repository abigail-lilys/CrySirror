// SPDX-License-Identifier: MPL-2.0
//! Serialized files of a standalone player (`levelN`, `*.assets`, built-in
//! resources) and of loaded AssetBundles, read through the client's asset
//! capability. Objects decode through their own type tree, a tree harvested
//! from the installation's bundles, or one derived from managed metadata.
use crate::{SerializedFile, TreeRegistry, bundle::Bundle, classes::HistoricalMeshLayout, managed::Fields, typetree::TypeTree};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage},
};
use std::{collections::HashMap, hash::{Hash, Hasher}, sync::{Arc, Weak}};

/// A serialized object: the file index in [`Files`] and its path id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Source {
    pub file: usize,
    pub path_id: i64,
}

#[derive(Clone)]
pub(crate) struct LoadedFile {
    /// Lower-case lookup name: `level0`, `sharedassets0.assets`,
    /// `library/unity default resources`, or a bundle CAB name.
    pub name: String,
    pub file: Arc<SerializedFile>,
    /// Resolved indices of `file.externals`.
    externals: Vec<Option<usize>>,
    /// Owning bundle (for bundle CABs) in [`Files::bundles`].
    pub bundle: Option<usize>,
    /// Sibling streamed data (`.resS`/`.resource`) readers by name.
    pub streams: HashMap<String, Arc<dyn AssetReader>>,
}

pub(crate) struct LoadedBundle {
    pub path: String,
    pub files: Vec<usize>,
    pub unloaded: bool,
}

/// Intern exact layouts across live CABs. A serialized class id or Unity
/// type hash alone is insufficient: patches can carry a different layout.
/// Weak entries do not keep retired file data or trees resident.
#[derive(Default)]
struct TypeTrees {
    by_digest: HashMap<u64, Vec<Weak<TypeTree>>>,
    reused_nodes: usize,
}

impl TypeTrees {
    fn intern(&mut self, tree: &mut Arc<TypeTree>) {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        tree.nodes.hash(&mut hash);
        let candidates = self.by_digest.entry(hash.finish()).or_default();
        candidates.retain(|t| t.strong_count() != 0);
        for candidate in candidates.iter().filter_map(Weak::upgrade) {
            if candidate.nodes == tree.nodes {
                if !Arc::ptr_eq(tree, &candidate) {
                    self.reused_nodes += tree.nodes.len();
                    *tree = candidate;
                }
                return;
            }
        }
        candidates.push(Arc::downgrade(tree));
    }
}

/// Profile-only opt-out to compare the same candidate binary with the older
/// storage policy. Never suppress the public decode APIs.
pub(crate) fn retain_serialized() -> bool {
    static KEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KEEP.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_RETAIN_SERIALIZED").is_some_and(|v| v == "1"))
}

/// Caches that consume these read-only fields recover them from their original
/// object on demand. Keep the shader's other fields: local programs read its
/// cooked bytecode independently of the parsed ShaderLab form.
pub(super) fn release_decoded_payload(class: i32, fields: &mut Fields) {
    use crate::managed::Value;
    match class {
        super::bind::material::CLASS_SHADER => {
            fields.0.retain(|(n, v)| n != "m_ParsedForm" || !matches!(v, Value::Struct(_)));
        }
        super::bind::text::CLASS_FONT => {
            fields.0.retain(|(n, v)| n != "m_FontData" || !matches!(v, Value::Bytes(b) if b.len() >= 256 * 1024));
        }
        _ => {}
    }
}

mod sources;
mod shader_index;
mod particle_source;
pub(crate) use particle_source::ParticleSource;

pub(crate) struct Files {
    pub(super) sources: Arc<sources::Sources>,
    data_dir: String,
    historical_main_data: Option<String>,
    pub(super) script_aliases: HashMap<String,String>,
    stock_mesh_writer: Option<crate::player::legacy5::StockMeshProfile>,
    pub files: Vec<LoadedFile>,
    pub(super) unavailable_after_patch: std::collections::HashSet<Source>,
    by_name: HashMap<String, usize>,
    pub bundles: Vec<LoadedBundle>,
    pub registry: TreeRegistry,
    scene_instances: HashMap<usize, Vec<usize>>,
    type_trees: TypeTrees,
    shader_catalog: Option<(usize, HashMap<String, crate::PPtr>)>,
    // Cache only the decoded name, never the shader blob or an instance ID.
    fallback_shader_names: HashMap<usize, shader_index::ShaderIndex>,
    /// Objects that animation clips assign to properties.
    pub animated: super::bind::animation::ObjectTable,
}

pub(crate) fn key(name: &str) -> String {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    // `archive:/CAB-x/CAB-x` and bare CAB names refer to the same file.
    if let Some(rest) = lower.strip_prefix("archive:/") {
        return rest.rsplit('/').next().unwrap_or(rest).to_owned();
    }
    lower
}

pub(super) enum HistoricalMeshBody {
    Format8(Vec<u8>),
    Rigid(HistoricalMeshLayout, Vec<u8>),
}

impl LoadedFile {
    fn is_original_builtin_mesh(&self, release: &str) -> bool {
        self.name == "library/unity default resources"
            && crate::player::legacy3::matches_builtin_mesh(&self.file, release)
    }
}

impl Files {
    pub fn new(storage: Arc<dyn ClientStorage>, data_dir: &str, registry: TreeRegistry) -> Self {
        Self {
            sources: Arc::new(sources::Sources::new(storage)),
            data_dir: data_dir.to_owned(),
            historical_main_data: None,
            script_aliases: HashMap::new(),
            stock_mesh_writer: None,
            files: Vec::new(),
            unavailable_after_patch: std::collections::HashSet::new(),
            by_name: HashMap::new(),
            bundles: Vec::new(),
            scene_instances: HashMap::new(),
            type_trees: TypeTrees::default(),
            shader_catalog: None,
            fallback_shader_names: HashMap::new(),
            animated: Default::default(),
            registry,
        }
    }

    pub(super) fn select_original_player(&mut self, vm: &super::Runtime, version: &str) {
        self.historical_main_data =
            crate::player::original_main_data_engine(vm, version).map(|_| version.to_owned());
        self.stock_mesh_writer = crate::player::legacy5::original_stock_mesh_engine(vm, version);
    }

    pub(super) fn manager_filename(&self) -> &'static str {
        if self.historical_main_data.is_some() {
            "mainData"
        } else {
            "globalgamemanagers"
        }
    }

    pub(super) fn player_level_name(&self, index: i32) -> std::borrow::Cow<'static, str> {
        match (self.historical_main_data.is_some(), index) {
            (true, 0) => "mainData".into(),
            (true, i) if i > 0 => format!("level{}", i - 1).into(),
            (_, i) => format!("level{i}").into(),
        }
    }

    /// ScriptMapper (class 94) indexes included shaders across the player
    /// files. The index stores PPtrs, so lookup never scans shader bytecode.
    pub fn registered_shader(&mut self, name: &str) -> Result<Option<(usize, crate::PPtr)>> {
        if self.shader_catalog.is_none() {
            let managers = self.player_file(self.manager_filename())?;
            let file = &self.files[managers].file;
            let mut catalog = HashMap::new();
            for info in file.objects.iter().filter(|o| o.class_id == 94) {
                let fields = self.decode(Source { file: managers, path_id: info.path_id })?;
                let entries = fields.fields("m_Shaders").and_then(|f| f.array("m_ObjectToName"))
                    .context("Unity ScriptMapper shader-name map")?;
                for value in entries {
                    let crate::managed::Value::Struct(pair) = value else { bail!("invalid ScriptMapper shader entry") };
                    let shader = pair.pptr("first").context("ScriptMapper shader PPtr")?;
                    let name = pair.string("second").context("ScriptMapper shader name")?;
                    if !shader.is_null() {
                        catalog.entry(name.to_owned()).or_insert(shader);
                    }
                }
            }
            self.shader_catalog = Some((managers, catalog));
        }
        Ok(self.shader_catalog.as_ref().and_then(|(file, entries)| entries.get(name).map(|p| (*file, *p))))
    }

    /// Search lazily in file order. Cache only path IDs and decoded names.
    pub(super) fn fallback_shader(&mut self, file: usize, name: &str) -> Option<i64> {
        use crate::typetree::ShaderName;
        let mut layouts = HashMap::new();
        let data = &self.files[file].file;
        let mut index = self.fallback_shader_names.remove(&file).unwrap_or_default();
        let found = index.find(name, data.objects.len(), |i| {
            let info = &data.objects[i];
            if info.class_id != super::bind::material::CLASS_SHADER {
                return Ok(None);
            }
            let src = Source { file, path_id: info.path_id };
            let projected = self.tree(src)
                .filter(|_| data.format >= 17 && !data.big_endian)
                .and_then(|tree| layouts.entry(std::ptr::from_ref(tree))
                    .or_insert_with(|| ShaderName::compile(tree)).as_ref())
                .and_then(|layout| layout.read(&data.bytes(info).ok()?).ok());
            let decoded = match projected {
                Some(name) => name,
                None => {
                    let fields = self.decode(src).map_err(|_| ())?;
                    super::bind::material::shader_field_name(&fields)
                }
            };
            Ok(Some((decoded, info.path_id)))
        });
        self.fallback_shader_names.insert(file, index);
        found
    }

    #[cfg(test)]
    pub(crate) fn indexed_shader_count(&self) -> usize {
        self.fallback_shader_names.values().map(shader_index::ShaderIndex::len).sum()
    }

    /// No player behind these files: every built-in lookup finds nothing.
    #[cfg(test)]
    pub(crate) fn without_player(&mut self) {
        self.data_dir = "Data".to_owned();
        self.shader_catalog = Some((0, HashMap::new()));
    }

    fn data_path(&self, name: &str) -> Result<VfsPath> {
        Ok(VfsPath::new(Mount::Asset, &format!("{}/{}", self.data_dir, name))?)
    }

    fn reader(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        self.sources
            .open(path)
            .with_context(|| format!("open {}", path.relative()))
    }

    /// The player file `name` (relative to the data directory), opened once.
    pub fn player_file(&mut self, name: &str) -> Result<usize> {
        let k = key(name);
        if let Some(&i) = self.by_name.get(&k) {
            return Ok(i);
        }
        // Built-in resources live under `Resources/` in the data directory.
        let relative = match k.as_str() {
            "maindata" if self.historical_main_data.is_some() => "mainData".to_owned(),
            "library/unity default resources" => "Resources/unity default resources".to_owned(),
            "resources/unity_builtin_extra" => "Resources/unity_builtin_extra".to_owned(),
            other => other.to_owned(),
        };
        let path = if k == "library/unity default resources"
            && self.historical_main_data.as_deref().is_some_and(|v| v.starts_with("1.") || v.starts_with("2."))
            && let Some(contents) = self.data_dir.strip_suffix("/Data")
        {
            VfsPath::new(Mount::Asset, &format!("{contents}/{relative}"))?
        } else { self.data_path(&relative)? };
        let source = self.reader(&path)?;
        let file = SerializedFile::open(source).with_context(|| format!("Unity file {name}"))?;
        if let Some(expected) = &self.historical_main_data
            && (k == "maindata" || k.strip_prefix("level").is_some_and(|n| {
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
            }))
        {
            anyhow::ensure!(
                crate::player::legacy12::matches(&file, expected)
                    || crate::player::legacy3::matches_main_data(&file, expected)
                    || crate::player::legacy5::matches_main_data(&file, expected),
                "Unity scene release mismatch in {name}"
            );
        }
        let mut streams = HashMap::new();
        for suffix in [".resS", ".resource"] {
            let stream = format!("{relative}{suffix}");
            if let Ok(p) = self.data_path(&stream)
                && let Ok(r) = self.sources.open(&p)
            {
                streams.insert(key(&stream).rsplit('/').next().unwrap_or("").to_owned(), r);
            }
        }
        Ok(self.push(k, file, None, streams))
    }

    fn push(
        &mut self,
        name: String,
        mut file: SerializedFile,
        bundle: Option<usize>,
        streams: HashMap<String, Arc<dyn AssetReader>>,
    ) -> usize {
        if !retain_serialized() {
            for tree in file.types.iter_mut().filter_map(|ty| ty.tree.as_mut())
                .chain(file.ref_types.iter_mut().map(|ty| &mut ty.tree)) {
                self.type_trees.intern(tree);
            }
        }
        if bundle.is_none() {
            self.registry.record_player_script_hashes(&file);
        }
        self.registry.add(&file);
        let externals = vec![None; file.externals.len()];
        let i = self.files.len();
        self.by_name.insert(name.clone(), i);
        self.files.push(LoadedFile { name, file: Arc::new(file), externals, bundle, streams });
        i
    }

    /// ContentLoadInterface has a private ordered external table. A null
    /// entry is GlobalTableDependency and follows the player resolver.
    /// Neither a bare filename nor an archive alias becomes a global CAB.
    pub(super) fn register_content(
        &mut self, name: String, file: SerializedFile, externals: Vec<Option<usize>>,
        streams: HashMap<String, Arc<dyn AssetReader>>,
    ) -> usize {
        let index = self.files.len();
        self.files.push(LoadedFile { name, file: Arc::new(file), externals, bundle: None, streams });
        index
    }

    /// Keep file indices stable for all other sources, but release the
    /// readers, metadata and trees of a retired content file.
    pub(super) fn release_content(&mut self, index: usize) {
        let slot = &mut self.files[index];
        slot.streams = HashMap::new();
        slot.externals = Vec::new();
        slot.name = String::new();
        self.fallback_shader_names.remove(&index);
        if let Some(file) = Arc::get_mut(&mut slot.file) {
            file.source = Arc::new(crysirror_core::service::MemoryAssetReader(Arc::from([])));
            file.objects = Vec::new();
            file.types = Vec::new();
            file.ref_types = Vec::new();
            file.externals = Vec::new();
            file.external_guids = Vec::new();
            file.by_path = HashMap::new();
        }
    }

    /// Allocate a fresh source namespace only while earlier scene objects are
    /// still live. Immutable serialized data and stream readers remain shared.
    pub fn scene_instance(&mut self, file: usize, busy: &std::collections::HashSet<usize>) -> usize {
        if !busy.contains(&file) { return file; }
        let aliases = self.scene_instances.entry(file).or_default();
        if let Some(i) = aliases.iter().find(|i| !busy.contains(i)) { return *i; }
        let i = self.files.len();
        self.files.push(self.files[file].clone());
        aliases.push(i);
        i
    }

    /// Open a UnityFS bundle at a guest asset path and register its CABs.
    pub fn open_bundle(&mut self, path: &VfsPath, bundle: Bundle) -> Result<usize> {
        self.open_bundle_validated(path, bundle, |_, _| Ok(()))
    }

    pub(super) fn open_bundle_validated(
        &mut self,
        path: &VfsPath,
        bundle: Bundle,
        validate: impl Fn(&TreeRegistry, &SerializedFile) -> Result<()>,
    ) -> Result<usize> {
        let index = self.bundles.len();
        let mut files = Vec::new();
        let mut streams = HashMap::new();
        for node in bundle.nodes.iter().filter(|n| n.flags & 4 == 0) {
            streams.insert(key(&node.path), bundle.reader(node));
        }
        let mut parsed = Vec::new();
        let mut names = std::collections::HashSet::new();
        for node in bundle.nodes.iter().filter(|n| n.flags & 4 != 0) {
            let file = SerializedFile::open(bundle.reader(node))
                .with_context(|| format!("{} {}", path.relative(), node.path))?;
            validate(&self.registry, &file)?;
            let name = key(&node.path);
            if let Some(&old) = self.by_name.get(&name)
                && !self.files[old].bundle.is_some_and(|b| self.bundles[b].unloaded)
            {
                bail!("AssetBundle {} is already loaded ({name})", path.relative());
            }
            anyhow::ensure!(names.insert(name.clone()), "duplicate serialized file in bundle: {name}");
            parsed.push((name,file));
        }
        for (name,file) in parsed {
            files.push(self.push(name,file,Some(index),streams.clone()));
        }
        self.bundles.push(LoadedBundle { path: path.relative().to_owned(), files, unloaded: false });
        Ok(index)
    }

    pub(super) fn serialized_schema_report(&self) -> (usize, usize, usize, usize) {
        let mut allocations = std::collections::HashSet::new();
        let mut bytes = 0;
        for f in &self.files {
            for t in f.file.types.iter().filter_map(|ty| ty.tree.as_ref())
                .chain(f.file.ref_types.iter().map(|ty| &ty.tree)) {
                if allocations.insert(Arc::as_ptr(t)) {
                    bytes += t.nodes.capacity() * size_of::<crate::typetree::TypeNode>()
                        + t.nodes.iter().map(|n| n.name.capacity()+n.type_name.capacity()).sum::<usize>();
                }
            }
        }
        (self.files.len(), self.bundles.len(), bytes, self.type_trees.reused_nodes)
    }

    /// Keep old sources alive for already instantiated objects. During patch
    /// preparation only the private lookup table changes. No managed calls
    /// observe it until all replacement containers have decoded successfully.
    pub(super) fn patch_snapshot(&self) -> (usize,usize,HashMap<String,usize>,TreeRegistry) {
        (self.files.len(),self.bundles.len(),self.by_name.clone(),self.registry.snapshot())
    }
    pub(super) fn restore_patch(&mut self, checkpoint:(usize,usize,HashMap<String,usize>,TreeRegistry), old:&[usize]) {
        self.files.truncate(checkpoint.0);
        self.fallback_shader_names.retain(|&file, _| file < checkpoint.0);
        self.bundles.truncate(checkpoint.1);
        self.by_name=checkpoint.2;
        self.registry=checkpoint.3;
        for &index in old{self.bundles[index].unloaded=false;}
    }
    pub(super) fn invalidate_external_targets(&mut self,old:&[usize]){
        let retired=old.iter().flat_map(|&b|self.bundles[b].files.iter().copied()).collect::<std::collections::HashSet<_>>();
        for file in &mut self.files{
            for target in &mut file.externals{
                if target.is_some_and(|x|retired.contains(&x)){*target=None}
            }
        }
    }
    pub fn unload_bundle(&mut self, index: usize) {
        if let Some(b) = self.bundles.get_mut(index) {
            b.unloaded = true;
            for &f in &b.files.clone() {
                let name = self.files[f].name.clone();
                if self.by_name.get(&name) == Some(&f) {
                    self.by_name.remove(&name);
                }
            }
        }
    }

    /// Resolve a PPtr's file id relative to `file`.
    pub fn resolve(&mut self, file: usize, file_id: i32) -> Result<Option<usize>> {
        if file_id == 0 {
            return Ok(Some(file));
        }
        let slot = usize::try_from(file_id - 1).context("negative Unity file id")?;
        if let Some(Some(i)) = self.files[file].externals.get(slot) {
            return Ok(Some(*i));
        }
        let name = self.files[file].file.external(file_id)?.to_owned();
        let k = key(&name);
        let found = if let Some(&i) = self.by_name.get(&k) {
            Some(i)
        } else if self.files[file].bundle.is_none() || !name.starts_with("archive:") {
            // Player files and built-in resources open on demand.
            self.player_file(&name).ok()
        } else {
            // A dependency bundle the game has not loaded (Unity reports null).
            None
        };
        if let Some(i) = found {
            self.files[file].externals[slot] = Some(i);
        }
        Ok(found)
    }

    pub(crate) fn references_loaded(&self, origin: usize, ptr: crate::PPtr, source: Source) -> bool {
        if ptr.is_null() || ptr.path_id != source.path_id {
            return false;
        }
        let Some(file) = self.files.get(origin) else { return false };
        let target = match ptr.file_id {
            0 => Some(origin),
            id if id > 0 => file.externals.get((id - 1) as usize).copied().flatten().or_else(|| {
                let name = file.file.external(id).ok()?;
                self.by_name.get(&key(name)).copied()
            }),
            _ => None,
        };
        target == Some(source.file)
    }

    pub fn info(&self, src: Source) -> Result<crate::ObjectInfo> {
        self.files[src.file]
            .file
            .object(src.path_id)
            .copied()
            .with_context(|| format!("Unity object {} missing in {}", src.path_id, self.files[src.file].name))
    }

    pub fn tree(&self, src: Source) -> Option<&TypeTree> {
        let f = &self.files[src.file].file;
        let info = f.object(src.path_id)?;
        if let Some(t) = f.tree(info) {
            return Some(t);
        }
        let ty = info.type_index.and_then(|i| f.types.get(i));
        self.registry.lookup(info.class_id, ty.and_then(|t| t.script_id))
    }

    pub fn script_id(&self, src: Source) -> Option<[u8; 16]> {
        let f = &self.files[src.file].file;
        let info = f.object(src.path_id)?;
        info.type_index.and_then(|i| f.types.get(i)).and_then(|t| t.script_id)
    }

    /// A mesh wrapper needs its name at registration. Decode geometry
    /// directly to the graphics cache on demand, including after Unload(false).
    pub(super) fn mesh_name(&self, src: Source, info: &crate::ObjectInfo) -> Result<Option<String>> {
        if info.size < 4 || !(self.tree(src).is_some_and(TypeTree::has_leading_name)
            || self.original_stock_mesh35(src) || self.original_stock_mesh5(src))
        {
            return Ok(None);
        }
        let reader = self.files[src.file].file.source.as_ref();
        let mut header = [0; 4];
        crate::read_exact(reader, info.offset, &mut header)?;
        let n = u32::from_le_bytes(header) as usize;
        if n > 4096 || n.next_multiple_of(4) > info.size as usize - 4 {
            return Ok(None);
        }
        let mut buf = vec![0; n];
        crate::read_exact(reader, info.offset.checked_add(4).context("mesh name offset")?, &mut buf)?;
        Ok(String::from_utf8(buf).ok())
    }

    fn original_stock_mesh35(&self, src: Source) -> bool {
        let source = &self.files[src.file];
        self.historical_main_data.as_deref() == Some(crate::player::legacy3::UNITY_35)
            && source.bundle.is_none()
            && source.is_original_builtin_mesh(crate::player::legacy3::UNITY_35)
    }

    fn original_stock_mesh5(&self, src: Source) -> bool {
        let source = &self.files[src.file];
        let file = &source.file;
        self.stock_mesh_writer.is_some_and(|profile| {
            (profile.writer, profile.format) == (file.unity_version.as_str(), file.format)
        })
            && source.name == "library/unity default resources"
            && source.bundle.is_none()
            && (file.platform, file.big_endian) == (5, false)
    }

    pub(super) fn historical_mesh_body(&self, src: Source) -> Result<Option<HistoricalMeshBody>> {
        use crate::player::legacy3;
        let source = &self.files[src.file];
        let file = &source.file;
        let release = self.historical_main_data.as_deref();
        let format8 = file.format == 8 && release.is_some_and(|v| {
            legacy3::exact_release(v)
                || (matches!(v, legacy3::UNITY_32 | legacy3::UNITY_33)
                    && source.bundle.is_none() && source.is_original_builtin_mesh(v))
        });
        let layout = if self.original_stock_mesh5(src) {
            Some(HistoricalMeshLayout::Unity5)
        } else if self.original_stock_mesh35(src) {
            Some(HistoricalMeshLayout::Unity35)
        } else {
            release.filter(|release| {
                legacy3::matches_main_data(file, release) || source.is_original_builtin_mesh(release)
            }).and_then(legacy3::rigid_mesh_layout)
        };
        if !format8 && layout.is_none() {
            return Ok(None);
        }
        let info = self.info(src)?;
        if info.class_id != crate::class_id::MESH {
            return Ok(None);
        }
        anyhow::ensure!(info.size <= 64 << 20, "Unity legacy Mesh exceeds byte budget");
        let bytes = file.bytes(&info)?;
        Ok(Some(match layout {
            Some(layout) => HistoricalMeshBody::Rigid(layout, bytes),
            None => HistoricalMeshBody::Format8(bytes),
        }))
    }

    pub(super) fn original_attached_script(
        &self,
        src: Source,
        info: &crate::ObjectInfo,
    ) -> Result<Option<(Fields, Vec<u8>)>> {
        use crate::{class_id, player::legacy3};
        let file = &self.files[src.file].file;
        if info.class_id != class_id::MONO_BEHAVIOUR
            || info.type_id >= 0
            || file.tree(info).is_some()
            || !self.historical_main_data.as_deref().is_some_and(|release| {
                legacy3::matches_main_data(file, release)
            })
        {
            return Ok(None);
        }
        anyhow::ensure!(info.size <= 64 << 10, "Unity legacy scalar script exceeds byte budget");
        let bytes = file.bytes(info)?;
        let (prefix, tail) = legacy3::attached_script_fields(&bytes)?;
        let owner = prefix.pptr("m_GameObject").context("MonoBehaviour owner pointer")?;
        let script = prefix.pptr("m_Script").context("MonoBehaviour script pointer")?;
        if tail.is_empty() && (owner.is_null() || script.is_null()) {
            return Ok(None);
        }
        anyhow::ensure!(
            owner.file_id == 0
                && !owner.is_null()
                && file.object(owner.path_id).is_some_and(|info| info.class_id == class_id::GAME_OBJECT)
                && !script.is_null(),
            "Unity legacy scalar script requires a local GameObject and a MonoScript"
        );
        Ok(Some((prefix, tail.to_vec())))
    }

    /// Retain a reader into the original CAB instead of duplicating large
    /// inline images in every live texture. The usual mip and raw-data
    /// readers validate ranges against this image, never the enclosing CAB.
    pub fn decode_live(&mut self, src: Source, info: &crate::ObjectInfo) -> Result<Fields> {
        if crate::builtin28::matches(&self.files[src.file].file, info) {
            return self.decode(src);
        }
        use crate::managed::Value;
        if self.files[src.file].file.format <= 9
            || !matches!(info.class_id, 28 | 89 | 117 | 187)
            || info.size < 256 * 1024
        {
            return self.decode(src);
        }
        let file = &self.files[src.file].file;
        let tree = self.tree(src).context("missing texture type tree")?;
        let (mut fields, range) = tree.texture_fields(&file.bytes(info)?, &file.ref_types)
            .with_context(|| format!("Unity texture {} in {}", src.path_id, self.files[src.file].name))?;
        if let Some(span) = range {
            let size = span.len();
            let start = info.offset.checked_add(span.start as u64).context("inline texture offset")?;
            let reader = crysirror_resource::io::subrange(file.source.clone(), start, size as u64)?;
            // The NUL prefix cannot collide with a terminated bundle node name.
            let key = format!("\0inline_{}_{}", src.file, src.path_id);
            let stream = Value::Struct(Fields(vec![
                ("path".into(), Value::String(key.clone())),
                ("offset".into(), Value::Int(0)),
                ("size".into(), Value::Int(size as i64)),
            ]));
            fields.0.retain(|(name, _)| name != "m_StreamData");
            fields.0.push(("m_StreamData".into(), stream));
            self.files[src.file].streams.insert(key, reader);
        }
        Ok(fields)
    }

    pub fn decode(&self, src: Source) -> Result<Fields> {
        let f = &self.files[src.file];
        let info = self.info(src)?;
        if crate::builtin28::matches(&f.file, &info) {
            return f.file.decode(&info)
                .with_context(|| format!("{} built-in texture {}", f.name, src.path_id));
        }
        if info.class_id == crate::class_id::MESH && (self.original_stock_mesh35(src) || self.original_stock_mesh5(src)) {
            let name = self.mesh_name(src, &info)?.context("original Unity stock Mesh name")?;
            return Ok(Fields(vec![("m_Name".into(), crate::managed::Value::String(name))]));
        }
        if f.file.format <= 9 && f.file.tree(&info).is_some() {
            return f.file.decode(&info)
                .with_context(|| format!("{} legacy object {}", f.name, src.path_id));
        }
        if f.file.format == 8
            && self.historical_main_data.as_deref().is_some_and(crate::player::legacy3::exact_release)
        {
            anyhow::ensure!(!f.file.big_endian, "big-endian Unity format-8 player object");
            anyhow::ensure!(info.size <= 65 << 20, "Unity format-8 object exceeds byte budget");
            return crate::player::legacy3::decode(info.class_id, &f.file.bytes(&info)?)
                .with_context(|| format!("{} format-8 object {}", f.name, src.path_id));
        }
        use crate::player::legacy3;
        if let Some(release) = self.historical_main_data.as_deref()
            && !legacy3::exact_release(release)
            && (legacy3::matches_main_data(&f.file, release)
                || (release == legacy3::UNITY_35
                    && f.file.format == 9
                    && f.file.platform == 5
                    && !f.file.big_endian
                    && f.file.unity_version == "3.5.3f3"
                    && info.class_id == crate::class_id::MONO_SCRIPT)
                || (f.is_original_builtin_mesh(release)
                    && (info.class_id == crate::class_id::MESH
                        || (matches!(release, legacy3::UNITY_32 | legacy3::UNITY_33)
                            && f.bundle.is_none()
                            && matches!(info.class_id, crate::class_id::MATERIAL | 48)))))
        {
            anyhow::ensure!(info.size <= 65 << 20, "Unity mainData object exceeds byte budget");
            return legacy3::decode_main_data_layout(info.class_id, &f.file.bytes(&info)?, release)
                .with_context(|| format!("{} format-{} object {}", f.name, f.file.format, src.path_id));
        }
        let tree = self.tree(src).with_context(|| {
            format!(
                "{} object {} (class {}) has no type tree",
                f.name, src.path_id, info.class_id
            )
        })?;
        let bytes = f.file.bytes(&info)?;
        let mut result = tree.decode_with(&bytes, self.registry.reference_types(&f.file));
        if result.is_err()
            && f.file.tree(&info).is_none()
            && let Some(script) = self.script_id(src)
        {
            for alt in self.registry.alternates(script) {
                if let Ok(fields) = alt.decode_with(&bytes, self.registry.reference_types(&f.file)) {
                    result = Ok(fields);
                    break;
                }
            }
        }
        result.with_context(|| {
            let script = (info.class_id == 114 && bytes.len() >= 28)
                .then(|| {
                    let file_id = i32::from_le_bytes(bytes[16..20].try_into().ok()?);
                    let path_id = i64::from_le_bytes(bytes[20..28].try_into().ok()?);
                    let target = if file_id == 0 {
                        &f.file
                    } else {
                        let name = key(f.file.external(file_id).ok()?);
                        &self.files[*self.by_name.get(&name)?].file
                    };
                    let i = target.object(path_id)?;
                    let s = target.decode_using(i, &self.registry).ok()?;
                    Some(format!("{}.{}", s.string("m_Namespace").unwrap_or(""), s.string("m_ClassName").unwrap_or("")))
                })
                .flatten()
                .unwrap_or_default();
            let alternates = self.script_id(src).map_or(0, |id| self.registry.alternates(id).len());
            let shape: Vec<String> = tree.nodes.iter().filter(|n| n.level == 1).map(|n| format!("{}:{}", n.name, n.type_name)).collect();
            format!("{} object {} (class {} {script}; {alternates} alternate trees; fields {})", f.name, src.path_id, info.class_id, shape.join(","))
        })
    }

    /// Bytes of streamed data (`m_StreamData`/`m_Resource`) beside a file.
    pub fn stream(&self, file: usize, path: &str, offset: u64, size: u64) -> Result<Vec<u8>> {
        let f = &self.files[file];
        let name = key(path);
        let short = name.rsplit('/').next().unwrap_or(&name).to_owned();
        let reader = f
            .streams
            .get(&name)
            .or_else(|| f.streams.get(&short))
            .with_context(|| format!("stream {path} beside {}", f.name))?;
        let mut out = vec![0u8; usize::try_from(size)?];
        let mut done = 0;
        while done < out.len() {
            let n = reader
                .read_at(offset + done as u64, &mut out[done..])
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            anyhow::ensure!(n > 0, "truncated stream {path}");
            done += n;
        }
        Ok(out)
    }
}


#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn type_trees_intern_only_structurally_equal_layouts() {
        use crate::typetree::TypeNode;
        let mut pool = TypeTrees::default();
        let node = TypeNode { type_name: "float".into(), name: "speed".into(),
            byte_size: 4, level: 1, is_array: false, meta_flag: 0 };
        let mut one = Arc::new(TypeTree { nodes: vec![node.clone()] });
        let mut same = Arc::new(TypeTree { nodes: vec![node.clone()] });
        let mut distinct = Arc::new(TypeTree { nodes: vec![TypeNode { meta_flag: 0x4000, ..node }] });
        pool.intern(&mut one);
        pool.intern(&mut distinct);
        pool.intern(&mut same);
        assert!(Arc::ptr_eq(&one, &same));
        assert!(!Arc::ptr_eq(&one, &distinct));
        assert_eq!(pool.reused_nodes, 1);
        drop(same);
        drop(one);
        assert!(pool.by_digest.values().flatten().any(|t| t.strong_count() == 0));
    }

    #[test]
    fn released_payload_can_be_read_from_an_unloaded_bundles_original_source() -> Result<()> {
        use crate::{ObjectInfo, SerializedType, managed::Value, typetree::TypeNode};
        let engine = super::super::session::empty_engine("2018.2.21f1", [640, 480]);
        let mut files = engine.files()?;
        let make_node = |ty: &str, name: &str, level, byte_size| TypeNode {
            type_name: ty.into(), name: name.into(), level, byte_size,
            is_array: false, meta_flag: 0,
        };
        let payload: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();
        let mut encoded = 15f32.to_le_bytes().to_vec();
        encoded.extend((payload.len() as i32).to_le_bytes());
        encoded.extend_from_slice(&payload);
        let object = ObjectInfo { path_id: 7, offset: 0, size: encoded.len() as u32,
            type_id: 128, class_id: 128, type_index: Some(0) };
        let file = SerializedFile {
            unity_version: "2018.2.21f1".into(), platform: 0, format: 17, big_endian: false,
            types: vec![SerializedType { class_id: 128, script_type_index: -1, script_id: None, type_hash: [0; 16],
                tree: Some(Arc::new(TypeTree { nodes: vec![
                    make_node("Font", "Base", 0, -1),
                    make_node("float", "m_FontSize", 1, 4),
                    make_node("TypelessData", "m_FontData", 1, -1),
                ] })) }],
            ref_types: Vec::new(), objects: vec![object], externals: Vec::new(),
            by_path: HashMap::from([(object.path_id, 0)]), external_guids: Vec::new(),
            source: crysirror_resource::io::memory(encoded),
        };
        let file = files.push("cab-fixture".into(), file, Some(0), HashMap::new());
        files.bundles.push(LoadedBundle { path: "font.bundle".into(), files: vec![file], unloaded: false });
        let src = Source { file, path_id: object.path_id };
        let mut live = files.decode_live(src, &object)?;
        release_decoded_payload(128, &mut live);
        assert_eq!(live.float("m_FontSize"), Some(15.));
        assert_eq!(live.get("m_FontData"), None);
        files.unload_bundle(0); // AssetBundle.Unload(false) retains existing instances.
        assert_eq!(files.decode(src)?.get("m_FontData"), Some(&Value::Bytes(payload)));
        Ok(())
    }

    #[test]
    fn texture_array_reopens_only_its_inline_image_after_unload() -> Result<()> {
        use crate::{ObjectInfo, SerializedType, managed::Value, typetree::TypeNode};
        let engine = super::super::session::empty_engine("2018.2.21f1", [640, 480]);
        let mut files = engine.files()?;
        let node = |ty: &str, name: &str, level| TypeNode {
            type_name: ty.into(), name: name.into(), level, byte_size: -1,
            is_array: false, meta_flag: 0,
        };
        let payload: Vec<u8> = (0..300 * 1024).map(|i| (i % 251) as u8).collect();
        let mut encoded = vec![255; 16];
        encoded.extend((payload.len() as i32).to_le_bytes());
        encoded.extend_from_slice(&payload);
        encoded.extend(17i32.to_le_bytes());
        let object = ObjectInfo { path_id: 4, offset: 16, size: encoded.len() as u32 - 16,
            type_id: 187, class_id: 187, type_index: Some(0) };
        let file = SerializedFile {
            unity_version: "2018.2.21f1".into(), platform: 0, format: 17, big_endian: false,
            types: vec![SerializedType { class_id: 187, script_type_index: -1, script_id: None, type_hash: [0; 16],
                tree: Some(Arc::new(TypeTree { nodes: vec![
                    node("Texture2DArray", "Base", 0),
                    node("TypelessData", "image data", 1),
                    node("int", "tail", 1),
                ] })) }],
            ref_types: Vec::new(), objects: vec![object], externals: Vec::new(),
            by_path: HashMap::from([(object.path_id, 0)]), external_guids: Vec::new(),
            source: crysirror_resource::io::memory(encoded),
        };
        let file = files.push("cab-array".into(), file, Some(0), HashMap::new());
        files.bundles.push(LoadedBundle { path: "array.bundle".into(), files: vec![file], unloaded: false });
        let live = files.decode_live(Source { file, path_id: object.path_id }, &object)?;
        assert_eq!(live.get("image data"), Some(&Value::Bytes(Vec::new())));
        assert_eq!(live.int("tail"), Some(17));
        let stream = live.fields("m_StreamData").context("image subrange")?;
        let name = stream.string("path").context("image path")?;
        files.unload_bundle(0);
        assert_eq!(files.stream(file, name, 0, payload.len() as u64)?, payload);
        assert!(files.stream(file, name, payload.len() as u64, 1).is_err());
        Ok(())
    }

    #[test]
    fn cold_payload_policy_does_not_strip_shader_binary_or_font_metadata() {
        use crate::managed::Value;
        let mut shader = Fields(vec![
            ("m_ParsedForm".into(), Value::Struct(Fields::default())),
            ("compressedBlob".into(), Value::Bytes(vec![42; 64])),
        ]);
        release_decoded_payload(48, &mut shader);
        assert!(shader.fields("m_ParsedForm").is_none());
        assert_eq!(shader.get("compressedBlob"), Some(&Value::Bytes(vec![42; 64])));
        let mut font = Fields(vec![
            ("m_FontSize".into(), Value::Float(15.)),
            ("m_FontData".into(), Value::Bytes(vec![7; 300 * 1024])),
        ]);
        release_decoded_payload(128, &mut font);
        assert_eq!(font.float("m_FontSize"), Some(15.));
        assert!(font.get("m_FontData").is_none());
    }
}

#[cfg(test)]
mod substance;
