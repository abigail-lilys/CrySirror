// SPDX-License-Identifier: MPL-2.0
//! Capability-based roots. No adapter can open an ambient absolute path here.
/// Some legacy archives hold far more than 65536 members (Grisaia's image.int).
const MAX_DIRECTORY_ENTRIES: usize = 1 << 20;
use crate::model::identity;
mod fallback;
mod no_replace;
mod desktop_roots;
pub use desktop_roots::DesktopStorageRoots;
use crysirror_capfs::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use crysirror_core::{
    Error, Result,
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage, FileSystem, StorageLease},
    state::ClientId,
    vfs::{VfsProvider, strip_mount},
};
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// Largest file read whole (`crysirror_core::limits::LARGE_ASSET_BYTES`).
pub const MAX_FILE: u64 = crysirror_core::limits::LARGE_ASSET_BYTES;
/// Bounded overlays per client, matching the common compound-storage budget.
/// Voice-bank layouts commonly contain more than 64 independently indexed packs.
pub const MAX_PROVIDER_MOUNTS: usize = 256;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);
fn io(e: std::io::Error) -> Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Error::NotFound
    } else {
        Error::Io(e.to_string())
    }
}
pub fn read_limited(dir: &Dir, path: impl AsRef<Path>) -> Result<Vec<u8>> {
    read_limited_virtual(dir,path,false)
}
/// No supported filesystem stores a path component longer than 255 bytes.
/// Archive indexes can still name one (for example XP3 protection dummies),
/// and some hosts fail on such a lookup instead of reporting it absent
/// (Vita3K raises an uncaught exception), so it is not passed to the disk.
fn impossible_component(relative: &str) -> bool {
    relative.split('/').any(|part| part.len() > 255)
}
/// Game data authored for Windows (and stored on exFAT on PS Vita) is looked
/// up case-insensitively; a case-sensitive host (Linux, Vita3K on Linux)
/// would otherwise miss `char/circus2.CRX` stored as `char/Circus2.CRX`.
/// Only for the read-only asset mount and only after an exact lookup missed:
/// each component is matched ASCII-case-insensitively. An exact name wins, and
/// two case-folded matches in one directory resolve to nothing rather than
/// to an arbitrary file.
fn fold_asset_case(dir: &Dir, folds: &FoldCache, relative: &str) -> Option<String> {
    let mut resolved = String::new();
    for part in relative.split('/').filter(|p| !p.is_empty()) {
        let names = folds.names(dir, &resolved)?;
        let mut found: Option<&str> = None;
        for name in names.iter() {
            if name == part {
                found = Some(name);
                break;
            }
            if name.eq_ignore_ascii_case(part) {
                if found.is_some() {
                    return None;
                }
                found = Some(name);
            }
        }
        if !resolved.is_empty() {
            resolved.push('/');
        }
        resolved.push_str(found?);
    }
    Some(resolved)
}
/// Directory listings used for case folding, by resolved directory. The
/// asset mount is read-only to the engine, so a listing is read once instead
/// of on every missed lookup (a miss in a directory of thousands of files
/// would otherwise read all of them each time). Bounded by directory count.
#[derive(Default)]
struct FoldCache(Mutex<std::collections::HashMap<String, Arc<Vec<String>>>>);
impl FoldCache {
    fn names(&self, dir: &Dir, resolved: &str) -> Option<Arc<Vec<String>>> {
        if let Some(names) = self.0.lock().ok()?.get(resolved) {
            return Some(names.clone());
        }
        let entries = if resolved.is_empty() { dir.entries() } else { dir.read_dir(resolved) }.ok()?;
        let names: Vec<String> = entries
            .flatten()
            .take(MAX_DIRECTORY_ENTRIES + 1)
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        let names = Arc::new(names);
        let mut map = self.0.lock().ok()?;
        if map.len() >= 256 {
            map.clear();
        }
        map.insert(resolved.to_owned(), names.clone());
        Some(names)
    }
}
/// Run `op` on an asset path, retrying with its case-folded spelling only
/// when the exact path is missing: an existing path costs one lookup.
fn on_asset_spelling<T>(
    dir: &Dir,
    folds: &FoldCache,
    relative: &str,
    mut op: impl FnMut(&str) -> std::io::Result<T>,
) -> std::io::Result<T> {
    match op(relative) {
        Err(e) if !relative.is_empty() && matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            match fold_asset_case(dir, folds, relative) {
                Some(spelled) if spelled != relative => op(&spelled),
                _ => Err(e),
            }
        }
        other => other,
    }
}
fn read_limited_virtual(dir:&Dir,path:impl AsRef<Path>,virtual_directory:bool)->Result<Vec<u8>> {
    let file=dir.open(path).map_err(|e|if virtual_directory&&e.kind()==std::io::ErrorKind::NotADirectory {Error::NotFound}else{io(e)})?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(Error::Invalid("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error::Limit("file size"));
    }
    Ok(bytes)
}
pub fn write_atomic(dir: &Dir, relative: &str, bytes: &[u8]) -> Result<()> {
    write_atomic_with_parent_policy(dir,relative,bytes,true)
}
fn write_atomic_with_parent_policy(
    dir: &Dir,
    relative: &str,
    bytes: &[u8],
    create_parent: bool,
) -> Result<()> {
    VfsPath::new(Mount::Save, relative)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(Error::Limit("file size"));
    }
    write_atomic_using(dir, relative, create_parent, OpenOptions::new(), |file| {
        file.write_all(bytes).map_err(io)
    })
}
fn write_atomic_using<E: From<Error>>(
    dir: &Dir,
    relative: &str,
    create_parent: bool,
    mut options: OpenOptions,
    write: impl FnOnce(&mut dyn Write) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let target = Path::new(relative);
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    if create_parent && !parent.as_os_str().is_empty() {
        dir.create_dir_all(parent).map_err(io)?;
    }
    options.write(true).create_new(true);
    let mut selected: Option<(PathBuf, crysirror_capfs::fs::File)> = None;
    for _ in 0..32 {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temp = parent.join(format!(".crysirror-{}-{id}.tmp", std::process::id()));
        match dir.open_with(&temp, &options) {
            Ok(file) => {
                selected = Some((temp, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(e).into()),
        }
    }
    let (path, file) = selected.ok_or(Error::Limit("temporary filenames"))?;
    let mut temp = AtomicWriteTemp {
        dir,
        path,
        published: false,
    };
    let mut file = file;
    write(&mut file)?;
    file.sync_all().map_err(io)?;
    drop(file);
    dir.rename(&temp.path, dir, target).map_err(io)?;
    temp.published = true;
    // Atomic replacement, not a promise of parent-directory durability on power loss.
    Ok(())
}
struct AtomicWriteTemp<'a> {
    dir: &'a Dir,
    path: PathBuf,
    published: bool,
}

impl Drop for AtomicWriteTemp<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.dir.remove_file(&self.path);
        }
    }
}

/// A host-owned writer scoped to one client's existing cache directory.
pub struct CacheWriter(Dir);

impl CacheWriter {
    /// Write a streamed cache entry and publish it only after the writer succeeds.
    /// The producer is responsible for limiting the amount of data written.
    pub fn write_atomic(
        &self,
        relative: &str,
        write: impl FnOnce(&mut dyn Write) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        VfsPath::new(Mount::Cache, relative)?;
        let options = OpenOptions::new();
        #[cfg(all(unix, not(any(target_os = "horizon", target_os = "vita"))))]
        let options = {
            use crysirror_capfs::fs::OpenOptionsExt;
            let mut options = options;
            options.mode(0o600);
            options
        };
        write_atomic_using(&self.0, relative, false, options, write)
    }
}

struct Mounts {
    asset: Dir,
    save: Dir,
    cache: Dir,
}
type ProviderMount = (String, Arc<dyn VfsProvider>);
type ProviderMounts = Arc<RwLock<Arc<Vec<ProviderMount>>>>;

// No provider callback runs under this lock. A poisoned writer cannot leave
// partially valid Rust values, so retain existing mounts rather than hiding
// overlays after a recovered panic.
fn provider_snapshot(mounts: &ProviderMounts) -> Arc<Vec<ProviderMount>> {
    mounts
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub struct DiskVfs {
    desktop_assets:PathBuf,
    desktop_writable:PathBuf,
    desktop_roots:BTreeMap<ClientId,DesktopStorageRoots>,
    writes: crysirror_tasks::TaskPool,
    pub assets: Dir,
    writable_root: Dir,
    mounts: BTreeMap<ClientId, Mounts>,
    /// Per-client provider mounts over the asset namespace, newest first.
    providers: BTreeMap<ClientId, ProviderMounts>,
}
impl DiskVfs {
    pub fn new(assets: &Path, writable: &Path) -> Result<Self> {
        std::fs::create_dir_all(writable).map_err(io)?;
        Ok(Self {
            desktop_assets:assets.canonicalize().map_err(io)?,
            desktop_writable:writable.canonicalize().map_err(io)?,
            desktop_roots:BTreeMap::new(),
            writes: crysirror_tasks::TaskPool::new("vfs-write", 1, 64)
                .map_err(|e| Error::Io(e.to_string()))?,
            assets: Dir::open_ambient_dir(assets, ambient_authority()).map_err(io)?,
            writable_root: Dir::open_ambient_dir(writable, ambient_authority()).map_err(io)?,
            mounts: BTreeMap::new(),
            providers: BTreeMap::new(),
        })
    }
    /// Presenting-host-only OS roots for native choosers. VM storage remains
    /// capability-relative and never receives these operating-system paths.
    pub fn desktop_roots(&self,client:ClientId)->Result<DesktopStorageRoots>{self.desktop_roots.get(&client).cloned().ok_or(Error::NotFound)}
    pub(crate) fn cache_writer(&self, client: ClientId) -> Result<CacheWriter> {
        let mounts = self.mounts.get(&client).ok_or(Error::NotFound)?;
        Ok(CacheWriter(mounts.cache.try_clone().map_err(io)?))
    }
    pub fn register(&mut self, client: ClientId, engine: &str, game: &str) -> Result<()> {
        self.register_with_assets(client, engine, game, "")
    }
    pub fn register_with_assets(
        &mut self,
        client: ClientId,
        engine: &str,
        game: &str,
        prefix: &str,
    ) -> Result<()> {
        if !identity(engine) || !identity(game) || self.mounts.contains_key(&client) {
            return Err(Error::Invalid("VFS identity"));
        }
        let mut dirs = Vec::new();
        for kind in ["save", "cache"] {
            let path = format!("{engine}/{game}/{kind}");
            self.writable_root.create_dir_all(&path).map_err(io)?;
            dirs.push(self.writable_root.open_dir(&path).map_err(io)?);
        }
        let cache = dirs.pop().ok_or(Error::NotFound)?;
        let save = dirs.pop().ok_or(Error::NotFound)?;
        let asset = if prefix.is_empty() {
            self.assets.try_clone().map_err(io)?
        } else {
            let p = VfsPath::new(Mount::Asset, prefix)?;
            self.assets.open_dir(p.relative()).map_err(io)?
        };
        self.desktop_roots.insert(client,DesktopStorageRoots{
            assets:self.desktop_assets.join(prefix).canonicalize().map_err(io)?,
            save:self.desktop_writable.join(format!("{engine}/{game}/save")).canonicalize().map_err(io)?,
            cache:self.desktop_writable.join(format!("{engine}/{game}/cache")).canonicalize().map_err(io)?,
        });
        self.mounts.insert(client, Mounts { asset, save, cache });
        self.providers
            .insert(client, Arc::new(RwLock::new(Arc::new(Vec::new()))));
        Ok(())
    }
    /// Overlay a read-only provider at `mount_point` in one client's asset
    /// namespace. Later mounts shadow earlier mounts and the disk root.
    /// Mounting does not grant access to any other client's namespace.
    pub fn mount_provider(
        &mut self,
        client: ClientId,
        mount_point: &str,
        provider: Arc<dyn VfsProvider>,
    ) -> Result<()> {
        if !self.mounts.contains_key(&client) {
            return Err(Error::NotFound);
        }
        let point = if mount_point.is_empty() {
            String::new()
        } else {
            VfsPath::new(Mount::Asset, mount_point)?
                .relative()
                .to_owned()
        };
        let mounts = self.providers.get(&client).ok_or(Error::NotFound)?;
        let mut list = mounts.write().unwrap_or_else(|error| error.into_inner());
        if list.len() >= MAX_PROVIDER_MOUNTS {
            return Err(Error::Limit("provider mounts"));
        }
        Arc::make_mut(&mut *list).insert(0, (point, provider));
        Ok(())
    }
    /// Append a read-only fallback below existing overlays. Within this view,
    /// real loose files precede the provider; only missing paths fall back.
    /// Existing handles see the mount, while opened readers keep their source.
    pub fn mount_fallback_provider(&mut self,client:ClientId,mount_point:&str,provider:Arc<dyn VfsProvider>)->Result<()> {
        let mount=self.mounts.get(&client).ok_or(Error::NotFound)?;
        let point=if mount_point.is_empty(){String::new()}else{VfsPath::new(Mount::Asset,mount_point)?.relative().to_owned()};
        let provider=Arc::new(fallback::LooseFirst::new(mount.asset.try_clone().map_err(io)?,point.clone(),provider));
        let mounts=self.providers.get(&client).ok_or(Error::NotFound)?;
        let mut list=mounts.write().unwrap_or_else(|error|error.into_inner());
        if list.len()>=MAX_PROVIDER_MOUNTS{return Err(Error::Limit("provider mounts"));}
        Arc::make_mut(&mut *list).push((point,provider));
        Ok(())
    }
    /// Overlay a bounded set of known loose files ahead of existing mounts
    /// without probing disk for non-member paths.
    pub fn mount_loose_files(
        &mut self,
        client: ClientId,
        files: impl IntoIterator<Item = String>,
    ) -> Result<()> {
        let mut set = std::collections::BTreeSet::new();
        for path in files {
            let canonical = VfsPath::new(Mount::Asset, &path)?;
            if canonical.relative() != path {
                return Err(Error::Invalid("loose override path must be canonical"));
            }
            set.insert(path);
        }
        if set.is_empty() {
            return Ok(());
        }
        let mount = self.mounts.get(&client).ok_or(Error::NotFound)?;
        let asset = mount.asset.try_clone().map_err(io)?;
        self.mount_provider(client, "", Arc::new(fallback::LooseFiles::new(asset, set)))
    }
    /// A thread-safe handle with this client's authority only (ADR 0008).
    /// Later provider mounts are visible to existing handles on their next
    /// operation; an already opened reader retains its original data source.
    pub fn storage(&self, client: ClientId) -> Result<Arc<dyn ClientStorage>> {
        let m = self.mounts.get(&client).ok_or(Error::NotFound)?;
        Ok(Arc::new(CapStorage {
            writes: self.writes.clone(),
            asset: m.asset.try_clone().map_err(io)?,
            save: m.save.try_clone().map_err(io)?,
            cache: m.cache.try_clone().map_err(io)?,
            folds: FoldCache::default(),
            providers: self
                .providers
                .get(&client)
                .cloned()
                .ok_or(Error::NotFound)?,
        }))
    }
    pub fn provider_mounts(&self, client: ClientId) -> Vec<(String, &'static str)> {
        self.providers
            .get(&client)
            .map(|mounts| {
                provider_snapshot(mounts)
                    .iter()
                    .map(|(p, v)| (p.clone(), v.kind()))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// Open a read-only, seekable disk asset under this client's capability.
    /// A matching provider can shadow the file, so callers must fall back to
    /// normal provider-aware reads in that case. No ambient path is returned.
    pub fn open_asset_file(
        &self,
        client: ClientId,
        path: &VfsPath,
    ) -> Result<Option<std::fs::File>> {
        if path.mount() != Mount::Asset {
            return Err(Error::Invalid("stream source must be an asset"));
        }
        let dir = self.dir(client, Mount::Asset)?;
        let mounts = self.providers.get(&client).ok_or(Error::NotFound)?;
        if provider_snapshot(mounts)
            .iter()
            .any(|(point, _)| strip_mount(point, path.relative()).is_some())
        {
            return Ok(None);
        }
        let file = dir.open(path.relative()).map_err(io)?;
        if !file.metadata().map_err(io)?.is_file() {
            return Err(Error::Invalid("not a regular asset file"));
        }
        Ok(Some(file.into_std()))
    }
    fn dir(&self, client: ClientId, mount: Mount) -> Result<&Dir> {
        let m = self.mounts.get(&client).ok_or(Error::NotFound)?;
        Ok(match mount {
            Mount::Asset => &m.asset,
            Mount::Save => &m.save,
            Mount::Cache => &m.cache,
        })
    }
}
struct CapStorage {
    writes: crysirror_tasks::TaskPool,
    asset: Dir,
    save: Dir,
    cache: Dir,
    providers: ProviderMounts,
    folds: FoldCache,
}
struct CapAssetReader {
    file: Mutex<crysirror_capfs::fs::File>,
    len: u64,
    immutable: bool,
}
struct CapStorageLease {
    _file: std::fs::File,
}
impl StorageLease for CapStorageLease {}
impl AssetReader for CapAssetReader {
    fn is_immutable(&self) -> bool {
        self.immutable
    }
    fn len(&self) -> Result<u64> {
        Ok(self.len)
    }
    fn read_at(&self, offset: u64, output: &mut [u8]) -> Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let mut file = self
            .file
            .lock()
            .map_err(|_| Error::Io("asset stream lock poisoned".into()))?;
        file.seek(SeekFrom::Start(offset)).map_err(io)?;
        let count = output
            .len()
            .min((self.len - offset).min(usize::MAX as u64) as usize);
        file.read(&mut output[..count]).map_err(io)
    }
}

fn open_asset_stream(dir: &Dir, path: &str) -> std::io::Result<(crysirror_capfs::fs::File, bool)> {
    #[cfg(target_os = "windows")]
    if std::path::Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("xp3")) {
        use crysirror_capfs::fs::{OpenOptions, OpenOptionsExt};
        // Deny in-place writes for this handle while permitting atomic file
        // replacement. Readers of a mounted archive keep the original handle.
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_DELETE: u32 = 4;
        let mut options = OpenOptions::new();
        options.read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        if let Ok(file) = dir.open_with(path, &options) {
            return Ok((file, true));
        }
    }
    dir.open(path).map(|file| (file, false))
}
impl CapStorage {
    fn dir(&self, mount: Mount) -> &Dir {
        match mount {
            Mount::Asset => &self.asset,
            Mount::Save => &self.save,
            Mount::Cache => &self.cache,
        }
    }
}
struct PendingWrite {
    task: Option<crysirror_tasks::Task<()>>,
    state: crysirror_core::service::StorageWriteState,
}
impl crysirror_core::service::StorageWrite for PendingWrite {
    fn poll(&mut self) -> Result<crysirror_core::service::StorageWriteState> {
        if let Some(task) = &mut self.task {
            match task.try_take() {
                Ok(None) => (),
                Ok(Some(())) => {
                    self.task = None;
                    self.state = crysirror_core::service::StorageWriteState::Ready;
                }
                Err(e) => {
                    self.task = None;
                    self.state = crysirror_core::service::StorageWriteState::Failed(e.to_string());
                }
            }
        }
        Ok(self.state.clone())
    }
}
impl ClientStorage for CapStorage {
    fn metadata(&self, mount: Mount, relative: &str) -> Result<Option<crysirror_core::service::StorageMetadata>> {
        use crysirror_core::service::StorageMetadata;
        if !relative.is_empty() && VfsPath::new(mount, relative)?.relative() != relative {
            return Err(Error::Invalid("metadata canonical path"));
        }
        let virtual_info = |size: Option<u64>| StorageMetadata { is_directory: size.is_none(), size,
            created_ms: None, modified_ms: None, accessed_ms: None };
        let mut virtual_directory=false;
        if mount == Mount::Asset {
            for (point, provider) in provider_snapshot(&self.providers).iter() {
                if relative == point || strip_mount(relative, &point).is_some() {
                    return Ok(Some(virtual_info(None)));
                }
                let Some(rest) = strip_mount(point, relative) else { continue; };
                virtual_directory|=!point.is_empty();
                match provider.open(rest) {
                    Ok(reader) => return Ok(Some(virtual_info(Some(reader.len()?)))),
                    Err(Error::NotFound) => {},
                    Err(e) => return Err(e),
                }
                // Providers such as SMB distinguish an absent directory from
                // an empty listing. A missing overlay member must still allow
                // lower mounts/disk lookup, and metadata ultimately returns
                // None for optional native files rather than aborting the VM.
                match provider.list_dir(rest) {
                    Ok(children) if !children.is_empty() || provider.exists(rest) => {
                        return Ok(Some(virtual_info(None)));
                    }
                    Ok(_) | Err(Error::NotFound) => {},
                    Err(error) => return Err(error),
                }
            }
        }
        if impossible_component(relative) {
            return Ok(None);
        }
        let dir = self.dir(mount);
        let lookup = |p: &str| dir.metadata(if p.is_empty() { "." } else { p });
        let metadata = match if mount == Mount::Asset { on_asset_spelling(dir, &self.folds, relative, lookup) } else { lookup(relative) } {
            Ok(m) => m,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound || virtual_directory&&e.kind()==std::io::ErrorKind::NotADirectory=>return Ok(None),
            Err(e) => return Err(io(e)),
        };
        if !metadata.is_file() && !metadata.is_dir() { return Err(Error::Unsupported("special storage metadata")); }
        let millis = |t: std::io::Result<crysirror_capfs::time::SystemTime>| t.ok().and_then(|t| {
            let t = t.into_std();
            let n = match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => i128::try_from(d.as_millis()).ok()?,
                Err(e) => -i128::try_from(e.duration().as_millis()).ok()?,
            };
            i64::try_from(n).ok()
        });
        Ok(Some(StorageMetadata { is_directory: metadata.is_dir(), size: metadata.is_file().then(|| metadata.len()),
            created_ms: millis(metadata.created()), modified_ms: millis(metadata.modified()), accessed_ms: millis(metadata.accessed()) }))
    }

    fn read_only(&self,mount:Mount,relative:&str)->Result<bool>{
        if !relative.is_empty()&&VfsPath::new(mount,relative)?.relative()!=relative {
            return Err(Error::Invalid("read-only metadata canonical path"));
        }
        Ok(self.dir(mount).metadata(if relative.is_empty(){"."}else{relative}).map_err(io)?.permissions().readonly())
    }

    fn copy_file(&self,source:&VfsPath,target:&VfsPath,replace_read_only:bool)->Result<()>{
        if target.mount()==Mount::Asset{return Err(Error::ReadOnly);}
        let source_dir=self.dir(source.mount());
        let target_dir=self.dir(target.mount());
        let metadata=source_dir.metadata(source.relative()).map_err(io)?;
        if !metadata.is_file(){return Err(Error::Invalid("copy source is not a regular file"));}
        if metadata.len()>MAX_FILE{return Err(Error::Limit("file copy size"));}
        match target_dir.metadata(target.relative()){
            Ok(m) if m.permissions().readonly()=>{
                if !replace_read_only{return Err(Error::ReadOnly);}
                let mut permission=m.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permission.set_readonly(false);
                target_dir.set_permissions(target.relative(),permission).map_err(io)?;
            },
            Ok(_)=>{},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(io(e)),
        }
        source_dir.copy(source.relative(),target_dir,target.relative()).map_err(io)?;
        // Like native CopyFile, timestamp preservation is best effort; the
        // file was copied even on filesystems which cannot set its timestamp.
        if let (Ok(modified),Ok(file))=(metadata.modified(),target_dir.open_with(target.relative(),OpenOptions::new().write(true))){
            let _=file.into_std().set_modified(modified.into_std());
        }
        Ok(())
    }

    fn served_by_container(&self, path: &VfsPath) -> bool {
        if path.mount() != Mount::Asset {
            return false;
        }
        // Same provider order as `read`: the first provider holding the path
        // serves it.
        for (point, provider) in provider_snapshot(&self.providers).iter() {
            let Some(rest) = strip_mount(point, path.relative()) else { continue };
            if provider.exists(rest) {
                return provider.container_source_for(rest).is_some();
            }
        }
        false
    }
    fn serving_container(&self, path: &VfsPath) -> Option<(String, String)> {
        if path.mount() != Mount::Asset {
            return None;
        }
        for (point, provider) in provider_snapshot(&self.providers).iter() {
            let Some(rest) = strip_mount(point, path.relative()) else { continue };
            if provider.exists(rest) {
                return provider.container_source_for(rest).map(|source| (source.to_owned(), point.clone()));
            }
        }
        None
    }
    fn container_mount(&self,source:&str)->Result<Option<String>> {
        let path=VfsPath::new(Mount::Asset,source)?;
        if path.relative()!=source {return Err(Error::Invalid("container source path"))}
        Ok(provider_snapshot(&self.providers).iter().find(|(_,p)|p.container_source()==Some(source)).map(|(point,_)|point.clone()))
    }

    fn begin_write_atomic(
        &self,
        path: &VfsPath,
        data: Arc<[u8]>,
    ) -> Result<Box<dyn crysirror_core::service::StorageWrite>> {
        if path.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        if data.len() > 4 * 1024 * 1024 {
            return Err(Error::Limit("async atomic write bytes"));
        }
        let permit = self
            .writes
            .reserve()
            .map_err(|e| Error::Io(e.to_string()))?;
        let dir = self.dir(path.mount()).try_clone().map_err(io)?;
        let relative = path.relative().to_owned();
        let task = permit
            .spawn(move |cancel| {
                cancel.check()?;
                write_atomic(&dir, &relative, &data).map_err(|e| anyhow::anyhow!("{e}"))
            })
            .map_err(|e| Error::Io(e.to_string()))?;
        Ok(Box::new(PendingWrite {
            task: Some(task),
            state: crysirror_core::service::StorageWriteState::Pending,
        }))
    }
    fn acquire_lease(&self, name: &str) -> Result<Box<dyn StorageLease>> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(Error::Invalid("storage lease name"));
        }
        self.cache.create_dir_all("__leases").map_err(io)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        let file = self
            .cache
            .open_with(format!("__leases/{name}"), &options)
            .map_err(io)?
            .into_std();
        file.try_lock()
            .map_err(|e| Error::Io(format!("storage lease {name} unavailable: {e}")))?;
        Ok(Box::new(CapStorageLease { _file: file }))
    }
    fn open_asset(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        if path.mount() != Mount::Asset {
            return Err(Error::ReadOnly);
        }
        let mut virtual_directory=false;
        for (point, provider) in provider_snapshot(&self.providers).iter() {
            let Some(rest) = strip_mount(point, path.relative()) else {
                continue;
            };
            virtual_directory|=!point.is_empty();
            match provider.open(rest) {
                Err(Error::NotFound) => continue,
                Ok(reader) => return Ok(reader),
                Err(error) => return Err(error),
            }
        }
        if impossible_component(path.relative()) {
            return Err(Error::NotFound);
        }
        let (file, immutable) = on_asset_spelling(&self.asset, &self.folds, path.relative(), |p| open_asset_stream(&self.asset, p))
            .map_err(|e|if virtual_directory&&e.kind()==std::io::ErrorKind::NotADirectory {Error::NotFound}else{io(e)})?;
        let metadata = file.metadata().map_err(io)?;
        if !metadata.is_file() {
            return Err(Error::Invalid("asset stream must be a file"));
        }
        Ok(Arc::new(CapAssetReader {
            file: Mutex::new(file),
            len: metadata.len(),
            immutable,
        }))
    }
    fn open_read(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        if path.mount()==Mount::Asset {return self.open_asset(path)}
        if impossible_component(path.relative()) {return Err(Error::NotFound)}
        let file=self.dir(path.mount()).open(path.relative()).map_err(io)?;
        let metadata=file.metadata().map_err(io)?;
        if !metadata.is_file(){return Err(Error::Invalid("read stream must be a file"))}
        Ok(Arc::new(CapAssetReader{file:Mutex::new(file),len:metadata.len(),immutable:false}))
    }
    fn exists(&self, path: &VfsPath) -> bool {
        if path.mount() == Mount::Asset {
            for (point, provider) in provider_snapshot(&self.providers).iter() {
                if strip_mount(point, path.relative()).is_some_and(|rest| provider.exists(rest)) {
                    return true;
                }
            }
        }
        if impossible_component(path.relative()) {
            return false;
        }
        let dir = self.dir(path.mount());
        if path.mount() == Mount::Asset {
            on_asset_spelling(dir, &self.folds, path.relative(), |p| dir.metadata(p)).is_ok_and(|m| m.is_file())
        } else {
            dir.metadata(path.relative()).is_ok_and(|m| m.is_file())
        }
    }
    fn read(&self, path: &VfsPath) -> Result<Vec<u8>> {
        let mut virtual_directory=false;
        if path.mount() == Mount::Asset {
            for (point, provider) in provider_snapshot(&self.providers).iter() {
                let Some(rest) = strip_mount(point, path.relative()) else {
                    continue;
                };
                virtual_directory|=!point.is_empty();
                match provider.read(rest) {
                    Err(Error::NotFound) => continue,
                    Ok(b) if b.len() as u64 > MAX_FILE => return Err(Error::Limit("file size")),
                    other => return other,
                }
            }
        }
        if impossible_component(path.relative()) {
            return Err(Error::NotFound);
        }
        let dir = self.dir(path.mount());
        if path.mount() == Mount::Asset {
            // The folded spelling of a path whose exact form is missing.
            let spelled = on_asset_spelling(dir, &self.folds, path.relative(), |p| dir.symlink_metadata(p).map(|_| p.to_owned()));
            if let Ok(spelled) = spelled {
                return read_limited_virtual(dir, spelled, virtual_directory);
            }
        }
        read_limited_virtual(dir, path.relative(), virtual_directory)
    }
    fn create_file_new(&self, path: &VfsPath) -> Result<bool> {
        if path.mount() == Mount::Asset { return Err(Error::ReadOnly); }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        match self.dir(path.mount()).open_with(path.relative(), &options) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(io(e)),
        }
    }
    fn flush_file(&self, path: &VfsPath) -> Result<()> {
        if path.mount() == Mount::Asset { return Err(Error::ReadOnly); }
        let mut options = OpenOptions::new();
        options.write(true);
        let file = self.dir(path.mount()).open_with(path.relative(), &options).map_err(io)?;
        if !file.metadata().map_err(io)?.is_file() {
            return Err(Error::Invalid("flush requires a regular file"));
        }
        file.sync_all().map_err(io)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> Result<()> {
        if path.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        write_atomic(self.dir(path.mount()), path.relative(), data)
    }
    fn rename_no_replace(&self,source:&VfsPath,target:&VfsPath)->Result<()>{
        if source.mount()==Mount::Asset||target.mount()==Mount::Asset{return Err(Error::ReadOnly);}
        if source==target{self.dir(source.mount()).symlink_metadata(source.relative()).map_err(io)?;return Ok(());}
        no_replace::rename(self.dir(source.mount()),source.relative(),self.dir(target.mount()),target.relative())
    }
    fn rename_replace(&self, source: &VfsPath, target: &VfsPath) -> Result<()> {
        if source.mount() == Mount::Asset || target.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        self.dir(source.mount())
            .rename(source.relative(), self.dir(target.mount()), target.relative())
            .map_err(io)
    }
    fn write_atomic_existing_parent(&self,path:&VfsPath,data:&[u8])->Result<()>{
        if path.mount()==Mount::Asset{return Err(Error::ReadOnly);}
        write_atomic_with_parent_policy(self.dir(path.mount()),path.relative(),data,false)
    }
    fn create_directory(&self,path:&VfsPath)->Result<()>{
        if path.mount()==Mount::Asset{return Err(Error::ReadOnly);}
        self.dir(path.mount()).create_dir(path.relative()).map_err(io)
    }
    fn remove_directory(&self,path:&VfsPath)->Result<()>{
        if path.mount()==Mount::Asset{return Err(Error::ReadOnly);}
        self.dir(path.mount()).remove_dir(path.relative()).map_err(io)
    }
    fn remove(&self, path: &VfsPath) -> Result<()> {
        if path.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        self.dir(path.mount())
            .remove_file(path.relative())
            .map_err(io)
    }
    fn list(&self, mount: Mount, dir: &str) -> Result<Vec<String>> {
        let rel = if dir.is_empty() {
            String::new()
        } else {
            VfsPath::new(mount, dir)?.relative().to_owned()
        };
        let mut names = std::collections::BTreeSet::new();
        // An explicit provider root is a virtual directory even when its
        // lower disk path is the archive file itself. Inspect scoped overlays
        // before the disk fallback; never suppress an unrelated disk error.
        let mut virtual_directory = false;
        if mount == Mount::Asset {
            for (point, provider) in provider_snapshot(&self.providers).iter() {
                if rel == *point {
                    virtual_directory = true;
                    names.extend(provider.list_dir("")?);
                } else if let Some(rest) = strip_mount(point, &rel) {
                    match provider.list_dir(rest) {
                        Ok(children) => {
                            virtual_directory |= !children.is_empty() || provider.exists(rest);
                            names.extend(children);
                        }
                        Err(Error::NotFound) => {},
                        Err(error) => return Err(error),
                    }
                } else if let Some(rest) = strip_mount(&rel, &point) {
                    virtual_directory = true;
                    if let Some(child) = rest.split('/').next().filter(|v| !v.is_empty()) { names.insert(child.into()); }
                }
                if names.len() > MAX_DIRECTORY_ENTRIES { return Err(Error::Limit("directory listing")); }
            }
        }
        let d = self.dir(mount);
        let entries = if rel.is_empty() {
            d.entries()
        } else if mount == Mount::Asset {
            on_asset_spelling(d, &self.folds, &rel, |p| d.read_dir(p))
        } else {
            d.read_dir(&rel)
        };
        match entries {
            Ok(entries) => {
                for e in entries {
                    let e = e.map_err(io)?;
                    if let Ok(n) = e.file_name().into_string() {
                        if !n.starts_with(".crysirror-") {
                            names.insert(n);
                        }
                    }
                    if names.len() > MAX_DIRECTORY_ENTRIES {
                        return Err(Error::Limit("directory listing"));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if virtual_directory && e.kind() == std::io::ErrorKind::NotADirectory => {}
            Err(e) => return Err(io(e)),
        }
        Ok(names.into_iter().collect())
    }
}
impl FileSystem for DiskVfs {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> Result<Vec<u8>> {
        let dir = self.dir(client, path.mount())?;
        let mut virtual_directory=false;
        if path.mount() == Mount::Asset {
            let mounts = self.providers.get(&client).ok_or(Error::NotFound)?;
            for (point, provider) in provider_snapshot(mounts).iter() {
                let Some(rest) = strip_mount(point, path.relative()) else {
                    continue;
                };
                virtual_directory|=!point.is_empty();
                match provider.read(rest) {
                    Err(Error::NotFound) => continue,
                    Ok(b) if b.len() as u64 > MAX_FILE => return Err(Error::Limit("file size")),
                    other => return other,
                }
            }
        }
        read_limited_virtual(dir, path.relative(),virtual_directory)
    }
    fn write_atomic(&mut self, client: ClientId, path: &VfsPath, data: &[u8]) -> Result<()> {
        if path.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        write_atomic(self.dir(client, path.mount())?, path.relative(), data)
    }
    fn remove(&mut self, client: ClientId, path: &VfsPath) -> Result<()> {
        if path.mount() == Mount::Asset {
            return Err(Error::ReadOnly);
        }
        match self.dir(client, path.mount())?.remove_file(path.relative()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "windows")]
    #[test]
    fn xp3_streams_only_promise_immutable_bytes_when_opened_without_write_sharing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.xp3");
        std::fs::write(&path, b"contents").unwrap();
        let root = Dir::open_ambient_dir(temp.path(), crysirror_capfs::ambient_authority()).unwrap();
        let writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let (shared, immutable) = open_asset_stream(&root, "data.xp3").unwrap();
        assert!(!immutable);
        drop((shared, writer));
        let (protected, immutable) = open_asset_stream(&root, "data.xp3").unwrap();
        assert!(immutable);
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
        drop(protected);
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_ok());
    }
    #[test]
    fn asset_lookup_folds_case_like_windows_game_data() {
        let assets = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(assets.path().join("Char")).unwrap();
        std::fs::write(assets.path().join("Char/Circus2.CRX"), b"crx").unwrap();
        let mut fs = DiskVfs::new(assets.path(), state.path()).unwrap();
        fs.register(ClientId(1), "test", "one").unwrap();
        let one = fs.storage(ClientId(1)).unwrap();
        let wanted = VfsPath::new(Mount::Asset, "char/circus2.CRX").unwrap();
        assert_eq!(one.read(&wanted).unwrap(), b"crx");
        assert_eq!(one.open_asset(&wanted).unwrap().len().unwrap(), 3);
        assert_eq!(one.metadata(Mount::Asset, "char/circus2.CRX").unwrap().unwrap().size, Some(3));
        assert_eq!(one.list(Mount::Asset, "char").unwrap(), vec!["Circus2.CRX".to_string()]);
        assert!(one.read(&VfsPath::new(Mount::Asset, "char/absent.crx").unwrap()).is_err());
        let long = format!("data/{}", "x".repeat(300));
        assert!(matches!(one.read(&VfsPath::new(Mount::Asset, &long).unwrap()), Err(Error::NotFound)));
        assert!(one.metadata(Mount::Asset, &long).unwrap().is_none());
    }
    #[test]
    fn metadata_preserves_capabilities_and_does_not_invent_archive_timestamps() {
        use crysirror_core::vfs::MemoryProvider;
        let assets = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(assets.path().join("empty")).unwrap();
        std::fs::write(assets.path().join("same.bin"), b"disk").unwrap();
        let mut fs = DiskVfs::new(assets.path(), state.path()).unwrap();
        fs.register(ClientId(1), "test", "one").unwrap();
        fs.register(ClientId(2), "test", "two").unwrap();
        let mut provider = MemoryProvider::new();
        provider.insert("same.bin", b"archive".to_vec()).unwrap();
        provider.insert("folder/child", b"x".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(provider)).unwrap();
        let one = fs.storage(ClientId(1)).unwrap();
        let archive = one.metadata(Mount::Asset, "same.bin").unwrap().unwrap();
        assert_eq!(archive.size, Some(7));
        assert_eq!((archive.created_ms, archive.modified_ms, archive.accessed_ms), (None, None, None));
        assert!(one.metadata(Mount::Asset, "folder").unwrap().unwrap().is_directory);
        assert!(one.metadata(Mount::Asset, "empty").unwrap().unwrap().is_directory);
        assert!(one.metadata(Mount::Asset, "absent").unwrap().is_none());
        assert!(one.metadata(Mount::Asset, "../outside").is_err());
        let save = VfsPath::new(Mount::Save, "private.bin").unwrap();
        one.write_atomic(&save, b"private").unwrap();
        assert_eq!(one.metadata(Mount::Save, "private.bin").unwrap().unwrap().size, Some(7));
        assert!(fs.storage(ClientId(2)).unwrap().metadata(Mount::Save, "private.bin").unwrap().is_none());
    }
    #[test]
    fn exclusive_creation_and_flush_are_scoped_to_the_writable_file() {
        let assets = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(assets.path(), state.path()).unwrap();
        fs.register(ClientId(1), "rgss", "one").unwrap();
        fs.register(ClientId(2), "rgss", "two").unwrap();
        let storage = fs.storage(ClientId(1)).unwrap();
        let path = VfsPath::new(Mount::Save, "contended.bin").unwrap();
        let start = std::sync::Barrier::new(4);
        let wins = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| {
                start.wait();
                storage.create_file_new(&path).unwrap()
            })).collect();
            threads.into_iter().filter_map(|worker|worker.join().unwrap().then_some(())).count()
        });
        assert_eq!(wins, 1);
        storage.write_atomic(&path, b"published").unwrap();
        assert!(!storage.create_file_new(&path).unwrap());
        storage.flush_file(&path).unwrap();
        assert_eq!(storage.read(&path).unwrap(), b"published");
        let other = fs.storage(ClientId(2)).unwrap();
        assert!(other.flush_file(&path).is_err());
        assert!(other.create_file_new(&path).unwrap());
        assert!(other.read(&path).unwrap().is_empty());
        let asset = VfsPath::new(Mount::Asset, "original").unwrap();
        assert!(matches!(storage.create_file_new(&asset), Err(Error::ReadOnly)));
        assert!(matches!(storage.flush_file(&asset), Err(Error::ReadOnly)));
    }
    #[test]
    fn read_streams_cover_scoped_save_and_cache_without_reading_foreign_clients() {
        let a=tempfile::tempdir().unwrap();let w=tempfile::tempdir().unwrap();
        let mut fs=DiskVfs::new(a.path(),w.path()).unwrap();
        fs.register(ClientId(1),"krkr","a").unwrap();fs.register(ClientId(2),"krkr","b").unwrap();
        let one=fs.storage(ClientId(1)).unwrap();let two=fs.storage(ClientId(2)).unwrap();
        for mount in [Mount::Save,Mount::Cache] {
            let path=VfsPath::new(mount,"small.json").unwrap();one.write_atomic(&path,b"{\"ok\":true}").unwrap();
            let reader=one.open_read(&path).unwrap();assert_eq!(reader.len().unwrap(),11);
            let mut bytes=[0;11];assert_eq!(reader.read_at(0,&mut bytes).unwrap(),11);assert_eq!(&bytes,b"{\"ok\":true}");
            assert!(two.open_read(&path).is_err());
        }
    }
    #[test]
    fn disk_namespaces_are_separate() {
        let a = tempfile::tempdir().unwrap();
        let w = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(a.path(), w.path()).unwrap();
        fs.register(ClientId(1), "rfvp", "game").unwrap();
        fs.register(ClientId(2), "siglus", "game").unwrap();
        let p = VfsPath::new(Mount::Save, "slot/1.sav").unwrap();
        fs.write_atomic(ClientId(1), &p, b"one").unwrap();
        fs.write_atomic(ClientId(2), &p, b"two").unwrap();
        assert_eq!(fs.read(ClientId(1), &p).unwrap(), b"one");
        assert_eq!(fs.read(ClientId(2), &p).unwrap(), b"two");
        fs.write_atomic(ClientId(1), &p, b"replace").unwrap();
        assert_eq!(fs.read(ClientId(1), &p).unwrap(), b"replace");
    }
    #[test]
    fn asset_mount_is_read_only() {
        let a = tempfile::tempdir().unwrap();
        let w = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(a.path(), w.path()).unwrap();
        fs.register(ClientId(1), "test", "game").unwrap();
        assert_eq!(
            fs.write_atomic(ClientId(1), &VfsPath::new(Mount::Asset, "x").unwrap(), b"x"),
            Err(Error::ReadOnly)
        );
    }
    #[test]
    fn seekable_assets_keep_client_roots_and_provider_precedence() {
        use crysirror_core::vfs::MemoryProvider;
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        for (name, data) in [("a", b"one"), ("b", b"two")] {
            std::fs::create_dir_all(assets.path().join(name)).unwrap();
            std::fs::write(assets.path().join(name).join("song.wav"), data).unwrap();
        }
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register_with_assets(ClientId(1), "test", "one", "a")
            .unwrap();
        fs.register_with_assets(ClientId(2), "test", "two", "b")
            .unwrap();
        let path = VfsPath::new(Mount::Asset, "song.wav").unwrap();
        for (client, expected) in [(1, b"one"), (2, b"two")] {
            let mut file = fs
                .open_asset_file(ClientId(client), &path)
                .unwrap()
                .unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            assert_eq!(data, expected);
        }
        assert!(fs.open_asset_file(ClientId(9), &path).is_err());
        assert!(
            fs.open_asset_file(ClientId(1), &VfsPath::new(Mount::Save, "song.wav").unwrap())
                .is_err()
        );
        let mut provider = MemoryProvider::new();
        provider.insert("song.wav", b"overlay".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(provider))
            .unwrap();
        assert!(fs.open_asset_file(ClientId(1), &path).unwrap().is_none());
        assert_eq!(fs.read(ClientId(1), &path).unwrap(), b"overlay");
        assert!(fs.open_asset_file(ClientId(2), &path).unwrap().is_some());
    }
    #[test]
    fn provider_mounts_shadow_disk_per_client_only() {
        use crysirror_core::vfs::MemoryProvider;
        let a = tempfile::tempdir().unwrap();
        let w = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(a.path().join("pack")).unwrap();
        std::fs::write(a.path().join("pack/a.txt"), b"disk").unwrap();
        std::fs::write(a.path().join("b.txt"), b"disk-b").unwrap();
        let mut fs = DiskVfs::new(a.path(), w.path()).unwrap();
        fs.register(ClientId(1), "siglus", "game").unwrap();
        fs.register(ClientId(2), "siglus", "other").unwrap();
        let mut m = MemoryProvider::new();
        m.insert("a.txt", b"memory".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "pack", Arc::new(m)).unwrap();
        let a_txt = VfsPath::new(Mount::Asset, "pack/a.txt").unwrap();
        assert_eq!(fs.read(ClientId(1), &a_txt).unwrap(), b"memory");
        assert_eq!(fs.read(ClientId(2), &a_txt).unwrap(), b"disk");
        // Paths the provider does not hold fall through to the disk root.
        let b = VfsPath::new(Mount::Asset, "b.txt").unwrap();
        assert_eq!(fs.read(ClientId(1), &b).unwrap(), b"disk-b");
        assert_eq!(
            fs.provider_mounts(ClientId(1)),
            vec![("pack".into(), "memory")]
        );
        assert!(
            fs.mount_provider(ClientId(9), "", Arc::new(MemoryProvider::new()))
                .is_err()
        );
    }
    #[test]
    fn storage_handle_is_client_scoped_thread_safe_and_lists() {
        use crysirror_core::vfs::MemoryProvider;
        let a = tempfile::tempdir().unwrap();
        let w = tempfile::tempdir().unwrap();
        std::fs::write(a.path().join("disk.bin"), b"d").unwrap();
        let mut fs = DiskVfs::new(a.path(), w.path()).unwrap();
        fs.register(ClientId(1), "rfvp", "game").unwrap();
        fs.register(ClientId(2), "rfvp", "other").unwrap();
        let mut m = MemoryProvider::new();
        m.insert("graph/a", b"m".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(m)).unwrap();
        let s = fs.storage(ClientId(1)).unwrap();
        let t = std::thread::spawn(move || {
            assert_eq!(s.list(Mount::Asset, "").unwrap(), vec!["disk.bin", "graph"]);
            assert_eq!(s.list(Mount::Asset, "graph").unwrap(), vec!["a"]);
            let save = VfsPath::new(Mount::Save, "save/s1").unwrap();
            s.write_atomic(&save, b"x").unwrap();
            assert_eq!(s.list(Mount::Save, "save").unwrap(), vec!["s1"]);
            assert_eq!(
                s.write_atomic(&VfsPath::new(Mount::Asset, "disk.bin").unwrap(), b"x"),
                Err(Error::ReadOnly)
            );
            s.remove(&save).unwrap();
            assert!(!s.exists(&save));
        });
        t.join().unwrap();
        let other = fs.storage(ClientId(2)).unwrap();
        assert!(
            other
                .read(&VfsPath::new(Mount::Asset, "graph/a").unwrap())
                .is_err()
        );
    }
    #[test]
    fn held_storage_observes_later_mounts_without_crossing_clients() {
        use crysirror_core::vfs::MemoryProvider;
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        std::fs::write(assets.path().join("shadow.txt"), b"disk").unwrap();
        std::fs::write(assets.path().join("fallback.txt"), b"fallback").unwrap();
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register(ClientId(1), "test", "one").unwrap();
        fs.register(ClientId(2), "test", "two").unwrap();
        let held_a = fs.storage(ClientId(1)).unwrap();
        let held_b = fs.storage(ClientId(2)).unwrap();
        let new = VfsPath::new(Mount::Asset, "new/added.txt").unwrap();
        let shadow = VfsPath::new(Mount::Asset, "shadow.txt").unwrap();
        let fallback = VfsPath::new(Mount::Asset, "fallback.txt").unwrap();
        assert_eq!(held_a.read(&new), Err(Error::NotFound));
        assert!(fs.open_asset_file(ClientId(1), &shadow).unwrap().is_some());
        let mut first = MemoryProvider::new();
        first.insert("new/added.txt", b"added".to_vec()).unwrap();
        first.insert("shadow.txt", b"overlay".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(first)).unwrap();
        // The handles predate the mount, including a handle used on a worker.
        let worker_a = held_a.clone();
        let worker_new = new.clone();
        std::thread::spawn(move || {
            assert_eq!(worker_a.read(&worker_new).unwrap(), b"added");
            let reader = worker_a.open_asset(&worker_new).unwrap();
            let mut bytes = [0; 5];
            assert_eq!(reader.read_at(0, &mut bytes).unwrap(), 5);
            assert_eq!(&bytes, b"added");
            assert_eq!(
                worker_a.list(Mount::Asset, "new").unwrap(),
                vec!["added.txt"]
            );
        })
        .join()
        .unwrap();
        assert_eq!(
            held_a.list(Mount::Asset, "").unwrap(),
            vec!["fallback.txt", "new", "shadow.txt"]
        );
        assert_eq!(
            held_b.list(Mount::Asset, "").unwrap(),
            vec!["fallback.txt", "shadow.txt"]
        );
        assert_eq!(held_b.read(&new), Err(Error::NotFound));
        assert!(matches!(held_b.open_asset(&new), Err(Error::NotFound)));
        assert_eq!(held_b.read(&shadow).unwrap(), b"disk");
        assert!(fs.open_asset_file(ClientId(1), &shadow).unwrap().is_none());
        assert!(fs.open_asset_file(ClientId(2), &shadow).unwrap().is_some());
        // A matching mount disables the raw-disk shortcut even for a missing
        // provider entry; provider-aware storage still falls through to disk.
        assert!(
            fs.open_asset_file(ClientId(1), &fallback)
                .unwrap()
                .is_none()
        );
        assert_eq!(held_a.read(&fallback).unwrap(), b"fallback");
        let mut bytes = [0; 8];
        assert_eq!(
            held_a
                .open_asset(&fallback)
                .unwrap()
                .read_at(0, &mut bytes)
                .unwrap(),
            8
        );
        assert_eq!(&bytes, b"fallback");
        let mut newest = MemoryProvider::new();
        newest.insert("shadow.txt", b"newest".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "", Arc::new(newest))
            .unwrap();
        assert_eq!(held_a.read(&shadow).unwrap(), b"newest");
        assert_eq!(held_a.read(&new).unwrap(), b"added");
        assert_eq!(fs.read(ClientId(1), &shadow).unwrap(), b"newest");
        assert_eq!(fs.provider_mounts(ClientId(1)).len(), 2);
        assert!(fs.provider_mounts(ClientId(2)).is_empty());
    }
    #[test]
    fn streaming_file_remains_visible_above_the_whole_file_budget() {
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        let movie = std::fs::File::create(assets.path().join("opening.wmv")).unwrap();
        movie.set_len(MAX_FILE + 1).unwrap();
        drop(movie);
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register(ClientId(1), "test", "movie").unwrap();
        let store = fs.storage(ClientId(1)).unwrap();
        let path = VfsPath::new(Mount::Asset, "opening.wmv").unwrap();
        assert!(store.exists(&path));
        assert_eq!(store.open_read(&path).unwrap().len().unwrap(), MAX_FILE + 1);
        assert!(matches!(store.read(&path), Err(Error::Limit(_))));
    }

    #[test]
    fn provider_callbacks_run_after_mount_snapshot_unlocks() {
        use crysirror_core::vfs::MemoryProvider;
        struct CheckingProvider {
            mounts: std::sync::Weak<RwLock<Arc<Vec<ProviderMount>>>>,
            memory: MemoryProvider,
        }
        impl CheckingProvider {
            fn check(&self) {
                let mounts = self.mounts.upgrade().unwrap();
                assert!(
                    mounts.try_write().is_ok(),
                    "provider callback retained the mount lock"
                );
            }
        }
        impl VfsProvider for CheckingProvider {
            fn kind(&self) -> &'static str {
                self.check();
                "checking"
            }
            fn read(&self, relative: &str) -> Result<Vec<u8>> {
                self.check();
                self.memory.read(relative)
            }
            fn list(&self) -> Result<Vec<String>> {
                self.check();
                self.memory.list()
            }
        }
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register(ClientId(1), "test", "game").unwrap();
        let held = fs.storage(ClientId(1)).unwrap();
        let mut memory = MemoryProvider::new();
        memory.insert("item", b"value".to_vec()).unwrap();
        let provider = CheckingProvider {
            mounts: Arc::downgrade(&fs.providers[&ClientId(1)]),
            memory,
        };
        fs.mount_provider(ClientId(1), "", Arc::new(provider))
            .unwrap();
        let item = VfsPath::new(Mount::Asset, "item").unwrap();
        assert_eq!(held.read(&item).unwrap(), b"value");
        assert_eq!(held.open_asset(&item).unwrap().len().unwrap(), 5);
        assert_eq!(held.list(Mount::Asset, "").unwrap(), vec!["item"]);
        assert_eq!(fs.read(ClientId(1), &item).unwrap(), b"value");
        assert_eq!(
            fs.provider_mounts(ClientId(1)),
            vec![(String::new(), "checking")]
        );
    }
    #[test]
    fn mounted_archive_file_is_a_virtual_directory_only_for_its_client() {
        use crysirror_core::vfs::MemoryProvider;
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        std::fs::create_dir(assets.path().join("koe")).unwrap();
        std::fs::write(assets.path().join("koe/z0629.nwk"), b"native archive").unwrap();
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register(ClientId(1), "test", "one").unwrap();
        fs.register(ClientId(2), "test", "two").unwrap();
        let mut provider = MemoryProvider::new();
        provider.insert("sample00017.nwa", b"voice".to_vec()).unwrap();
        fs.mount_provider(ClientId(1), "koe/z0629.nwk", Arc::new(provider)).unwrap();
        let own = fs.storage(ClientId(1)).unwrap();
        assert_eq!(own.list(Mount::Asset, "koe/z0629.nwk").unwrap(), ["sample00017.nwa"]);
        let path = VfsPath::new(Mount::Asset, "koe/z0629.nwk/sample00017.nwa").unwrap();
        assert_eq!(own.read(&path).unwrap(), b"voice");
        let missing=VfsPath::new(Mount::Asset,"koe/z0629.nwk/missing.nwa").unwrap();
        assert!(matches!(own.open_asset(&missing),Err(Error::NotFound)));
        assert!(matches!(own.read(&missing),Err(Error::NotFound)));
        assert!(matches!(fs.read(ClientId(1),&missing),Err(Error::NotFound)));
        assert!(own.metadata(Mount::Asset,missing.relative()).unwrap().is_none());


        assert!(fs.storage(ClientId(2)).unwrap().list(Mount::Asset, "koe/z0629.nwk").is_err());
        assert!(own.list(Mount::Save, "koe/z0629.nwk").unwrap().is_empty());
    }
    #[test]
    fn shared_provider_mounts_keep_the_per_client_limit() {
        use crysirror_core::vfs::MemoryProvider;
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        fs.register(ClientId(1), "test", "one").unwrap();
        fs.register(ClientId(2), "test", "two").unwrap();
        let _held = fs.storage(ClientId(1)).unwrap();
        for _ in 0..MAX_PROVIDER_MOUNTS {
            fs.mount_provider(ClientId(1), "", Arc::new(MemoryProvider::new()))
                .unwrap();
        }
        assert_eq!(
            fs.mount_provider(ClientId(1), "", Arc::new(MemoryProvider::new())),
            Err(Error::Limit("provider mounts"))
        );
        assert_eq!(fs.provider_mounts(ClientId(1)).len(), MAX_PROVIDER_MOUNTS);
        fs.mount_provider(ClientId(2), "", Arc::new(MemoryProvider::new()))
            .unwrap();
        assert_eq!(fs.provider_mounts(ClientId(2)).len(), 1);
    }
    #[cfg(unix)]
    #[test]
    fn symlink_cannot_escape_assets() {
        let a = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let w = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"not an asset").unwrap();
        std::os::unix::fs::symlink(outside.path(), a.path().join("escape")).unwrap();
        let mut fs = DiskVfs::new(a.path(), w.path()).unwrap();
        fs.register(ClientId(1), "test", "game").unwrap();
        assert!(
            fs.open_asset_file(
                ClientId(1),
                &VfsPath::new(Mount::Asset, "escape/secret").unwrap()
            )
            .is_err()
        );
        assert!(
            fs.read(
                ClientId(1),
                &VfsPath::new(Mount::Asset, "escape/secret").unwrap()
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod atomic_write_tests {
    use super::*;
    use crysirror_core::service::{StorageWrite, StorageWriteState};
    fn poll(op: &mut dyn StorageWrite) -> StorageWriteState {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let s = op.poll().unwrap();
            if s != StorageWriteState::Pending {
                return s;
            }
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        }
    }
    #[test]
    fn worker_commits_are_atomic_owner_scoped_and_retain_success_or_failure() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("assets")).unwrap();
        let mut fs = DiskVfs::new(&d.path().join("assets"), &d.path().join("state")).unwrap();
        fs.register(ClientId(1), "test", "a").unwrap();
        fs.register(ClientId(2), "test", "b").unwrap();
        let a = fs.storage(ClientId(1)).unwrap();
        let b = fs.storage(ClientId(2)).unwrap();
        let path = VfsPath::new(Mount::Save, "data/state.ksd").unwrap();
        a.write_atomic(&path, b"old").unwrap();
        let mut op = a
            .begin_write_atomic(&path, Arc::from(&b"replacement"[..]))
            .unwrap();
        assert_eq!(poll(&mut *op), StorageWriteState::Ready);
        assert_eq!(op.poll().unwrap(), StorageWriteState::Ready);
        assert_eq!(a.read(&path).unwrap(), b"replacement");
        assert!(b.read(&path).is_err());
        assert!(
            a.begin_write_atomic(
                &VfsPath::new(Mount::Asset, "forbidden").unwrap(),
                Arc::from(&b"x"[..])
            )
            .is_err()
        );
        let bad = VfsPath::new(Mount::Save, "data/state.ksd/child").unwrap();
        let mut failed = a.begin_write_atomic(&bad, Arc::from(&b"bad"[..])).unwrap();
        let result = poll(&mut *failed);
        assert!(matches!(result, StorageWriteState::Failed(_)));
        assert_eq!(failed.poll().unwrap(), result);
        assert_eq!(a.read(&path).unwrap(), b"replacement");
    }
    #[test]
    fn rejected_worker_admission_does_not_change_existing_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("assets")).unwrap();
        let mut fs = DiskVfs::new(&d.path().join("assets"), &d.path().join("state")).unwrap();
        fs.register(ClientId(1), "test", "a").unwrap();
        let a = fs.storage(ClientId(1)).unwrap();
        let path = VfsPath::new(Mount::Save, "value").unwrap();
        a.write_atomic(&path, b"old").unwrap();
        let permits = (0..fs.writes.stats().capacity)
            .map(|_| fs.writes.reserve().unwrap())
            .collect::<Vec<_>>();
        assert!(a.begin_write_atomic(&path, Arc::from(&b"new"[..])).is_err());
        assert_eq!(a.read(&path).unwrap(), b"old");
        drop(permits);
        let mut op = a.begin_write_atomic(&path, Arc::from(&b"new"[..])).unwrap();
        assert_eq!(poll(&mut *op), StorageWriteState::Ready);
        assert_eq!(a.read(&path).unwrap(), b"new");
    }
}

/// Read-only project capability used by the portable asset store.
pub(crate) fn asset_storage_from_dir(dir: Dir) -> Arc<dyn ClientStorage> {
    struct Root(Dir);
    impl ClientStorage for Root {
        fn read(&self, path: &VfsPath) -> Result<Vec<u8>> {
            if path.mount() != Mount::Asset { return Err(Error::ReadOnly); }
            read_limited(&self.0, path.relative())
        }
        fn open_asset(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
            if path.mount() != Mount::Asset { return Err(Error::ReadOnly); }
            let (file, immutable) = open_asset_stream(&self.0, path.relative()).map_err(io)?;
            let metadata = file.metadata().map_err(io)?;
            if !metadata.is_file() { return Err(Error::Invalid("asset stream must be a file")); }
            Ok(Arc::new(CapAssetReader { file: Mutex::new(file), len: metadata.len(), immutable }))
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> Result<()> { Err(Error::ReadOnly) }
        fn remove(&self, _: &VfsPath) -> Result<()> { Err(Error::ReadOnly) }
        fn list(&self, mount: Mount, dir: &str) -> Result<Vec<String>> {
            if mount != Mount::Asset { return Err(Error::ReadOnly); }
            if !dir.is_empty() { VfsPath::new(mount, dir)?; }
            let mut names = Vec::new();
            for entry in self.0.read_dir(if dir.is_empty() { "." } else { dir }).map_err(io)? {
                if names.len() >= MAX_DIRECTORY_ENTRIES { return Err(Error::Limit("directory listing")); }
                if let Ok(name) = entry.map_err(io)?.file_name().into_string() { names.push(name); }
            }
            names.sort(); Ok(names)
        }
    }
    Arc::new(Root(dir))
}
