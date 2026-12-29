// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
    state::ClientId,
};
use std::{collections::BTreeMap, sync::{Arc, Mutex}};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

#[path = "assets_async.rs"]
mod asynchronous;
pub use asynchronous::{AssetKind, AssetLease, AssetState, AssetStatus, AssetTicket};
pub(crate) use asynchronous::{ImageFacts, ImagePreparation, shares_image_preparation};

/// Immutable assets with a capability root per client, not merely a string prefix.
/// Explicit reload constructs a new store/runtime. This is not a native-code sandbox.
pub struct Assets {
    pub(crate) published_images: crate::published_images::PublishedImages,
    frame_surfaces: Option<SurfaceSnapshot>,
    pub profiler: crysirror_tasks::profile::Profiler,
    asynchronous: Arc<Mutex<asynchronous::AsyncAssets>>,
    /// CPU text resources belong to engine resources, not a GPU/device lifetime.
    pub text: crysirror_text::TextSystem,
    pub decoders: crysirror_image::DecoderRegistry,
    root: Arc<dyn ClientStorage>,
    #[cfg(not(target_arch = "wasm32"))]
    native_root: Option<crysirror_capfs::fs::Dir>,
    clients: BTreeMap<ClientId, Arc<dyn ClientStorage>>,
    bytes: BTreeMap<String, Arc<[u8]>>,
    total: usize,
    /// Immutable GLBs with explicit release_model ownership on native 64-bit hosts.
    models: BTreeMap<String, Arc<[u8]>>,
    model_bytes: usize,
    /// Registered GLBs referencing uploaded model images (by cache key), and
    /// each image's number of referencing GLBs.
    model_image_users: BTreeMap<String, Vec<String>>,
    model_image_refs: BTreeMap<String, usize>,
    limit: usize,
    surfaces: BTreeMap<(ClientId, u32), Surface>,
}
/// A replaceable RGBA render product (ADR 0008). Never saved.
#[derive(Clone)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
    pub revision: u64,
    pub(crate) _resource: Option<Arc<dyn crysirror_core::image_processing::ImageResource>>,
}
/// Immutable dynamic texture generations retained by a render snapshot.
#[derive(Clone)]
pub struct SurfaceSnapshot {
    store: u64,
    surfaces: BTreeMap<(ClientId, u32), Surface>,
    published: BTreeMap<(ClientId,String), Surface>,
}
impl SurfaceSnapshot {
    pub fn surface(&self, client: ClientId, asset: &str) -> Option<&Surface> {
        if asset.starts_with("__image_resource/") {return self.published.get(&(client,asset.into()));}
        let slot = asset.strip_prefix(SURFACE_PREFIX)?.parse::<u32>().ok()?;
        self.surfaces.get(&(client, slot))
    }
}
pub const SURFACE_PREFIX: &str = "__surface/";
pub const MAX_SURFACES_PER_CLIENT: usize = crysirror_core::service::MAX_CANVAS_SURFACES_PER_CLIENT;
/// A content-addressed image uploaded for adapter-built models.
fn is_model_image(path: &str) -> bool {
    path.strip_prefix("__crysirror/tex-").is_some_and(|rest| rest.ends_with(".png") || rest.ends_with(".jpg"))
}

/// Relative image URIs of a GLB's JSON chunk (empty for embedded images or
/// an unreadable header; the import reports those).
fn model_image_uris(glb: &[u8]) -> Vec<String> {
    let Some(len) = glb.get(12..16).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize) else {
        return Vec::new();
    };
    let Some(json) = glb.get(20..20 + len).filter(|_| glb.get(16..20) == Some(b"JSON")) else {
        return Vec::new();
    };
    let Ok(doc) = serde_json::from_slice::<serde_json::Value>(json) else {
        return Vec::new();
    };
    doc.get("images")
        .and_then(|i| i.as_array())
        .into_iter()
        .flatten()
        .filter_map(|i| i.get("uri")?.as_str())
        .filter(|uri| !uri.starts_with("data:") && !uri.contains('/') && is_model_image(&format!("__crysirror/{uri}")))
        .map(str::to_owned)
        .collect()
}

impl Assets {
    /// Run a presenter against an admitted capture's immutable dynamic images
    /// and font catalog. Restores live resource lookup even on unwind.
    pub(crate) fn with_capture_resources<T>(&mut self, store: u64, published: BTreeMap<(ClientId, String), Surface>, text: crysirror_text::TextSystem, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        ensure!(store == self.store_id(), "foreign Canvas capture resources");
        struct Restore<'a> { assets: &'a mut Assets, text: Option<crysirror_text::TextSystem> }
        impl Drop for Restore<'_> { fn drop(&mut self) { self.assets.text = self.text.take().unwrap(); } }
        let previous = std::mem::replace(&mut self.text, text);
        let guard = Restore { assets: self, text: Some(previous) };
        let frame = SurfaceSnapshot { store, surfaces: BTreeMap::new(), published };
        guard.assets.with_frame_surfaces(frame, work)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(path: &Path) -> Result<Self> {
        let dir = crysirror_capfs::fs::Dir::open_ambient_dir(path, crysirror_capfs::ambient_authority()).context("open asset root")?;
        let mut assets = Self::from_storage(crate::vfs::asset_storage_from_dir(dir.try_clone()?))?;
        assets.native_root = Some(dir);
        Ok(assets)
    }
    /// Project root supplied by the host; never opens an ambient file.
    pub fn from_storage(root: Arc<dyn ClientStorage>) -> Result<Self> {
        #[allow(unused_mut)]
        let mut decoders = crysirror_image::DecoderRegistry::default();
        #[cfg(feature = "arc-formats")]
        crysirror_formats_arc::register_images(&mut decoders)?;
        #[cfg(feature = "blackcyc-formats")]
        crysirror_formats_blackcyc::register_images(&mut decoders)?;
        Ok(Self {
            published_images: Default::default(),
            frame_surfaces: None,
            profiler: Default::default(),
            asynchronous: Arc::new(Mutex::new(asynchronous::AsyncAssets::new()?)),
            text: Default::default(),
            decoders,
            root,
            #[cfg(not(target_arch = "wasm32"))]
            native_root: None,
            clients: BTreeMap::new(),
            bytes: BTreeMap::new(),
            total: 0,
            models: BTreeMap::new(),
            model_bytes: 0,
            model_image_users: BTreeMap::new(),
            model_image_refs: BTreeMap::new(),
            limit: 256 * 1024 * 1024,
            surfaces: BTreeMap::new(),
        })
    }
    /// Decode through the same registry and scoped dependency resolver used by
    /// Bitmap, UI and renderer texture uploads.
    pub fn decode_image(
        &self,
        client: ClientId,
        path: &str,
        bytes: &[u8],
    ) -> Result<crysirror_image::ImageSurface> {
        self.decode_image_with(client, path, bytes, None, None)
    }
    pub fn decode_image_with(
        &self,
        client: ClientId,
        path: &str,
        bytes: &[u8],
        resources: Option<&crysirror_resource::DecodeContext>,
        format: Option<&str>,
    ) -> Result<crysirror_image::ImageSurface> {
        let storage = self.asset_storage(client);
        let source = |name: &str| -> crysirror_core::Result<Vec<u8>> {
            let logical = VfsPath::new(Mount::Asset, name)?;
            if let Some(storage) = &storage {
                storage.read(&logical)
            } else if let Some(dir) = self.clients.get(&client) {
                dir.read(&logical)
            } else if client.0 == 0 {
                self.root.read(&logical)
            } else {
                Err(crysirror_core::Error::NotFound)
            }
        };
        self.decoders
            .decode_with(path, bytes, Some(&source), resources, format)
    }
    /// Drop encoded bytes of generated uploads whose catalog lease was
    /// released and collected: no retained layer, UI, canvas or checkpoint
    /// can reference them any more. An identical later upload re-registers.
    fn purge_released_generated(&mut self) {
        for (client, path) in self.published_images.take_dropped() {
            if let Ok(key) = self.key(client, &path) {
                if let Some(bytes) = self.bytes.remove(&key) {
                    self.total -= bytes.len();
                }
            }
        }
    }
    /// Raises or lowers the encoded-byte cache bound (platform budget; the
    /// desktop-class default is 256 MiB and an embedded mobile host sizes it
    /// to the Motion working set, per docs/MEMORY_MANAGEMENT.md).
    pub fn set_byte_limit(&mut self, bytes: usize) {
        self.limit = bytes;
    }

    fn cached(&self, key: &str) -> Option<&Arc<[u8]>> {
        self.bytes.get(key).or_else(|| self.models.get(key))
    }
    fn insert(&mut self, key: String, bytes: Vec<u8>) -> Result<Arc<[u8]>> {
        self.purge_released_generated();
        if !self.total.checked_add(bytes.len()).is_some_and(|n| n <= self.limit) {
            let generated = self.bytes.iter().filter(|(key, _)| key.contains(":__crysirror/")).map(|(_, b)| b.len()).sum::<usize>();
            anyhow::bail!(
                "asset cache exceeds 256 MiB ({} entries; generated {} MiB, file reads {} MiB; inserting {key} of {} bytes)",
                self.bytes.len(), generated >> 20, (self.total - generated) >> 20, bytes.len()
            );
        }
        self.total += bytes.len();
        let bytes: Arc<[u8]> = Arc::from(bytes);
        self.bytes.insert(key, bytes.clone());
        Ok(bytes)
    }
    /// Project-wide assets, such as fonts, use a separate cache namespace.
    pub fn read(&mut self, path: &str) -> Result<Arc<[u8]>> {
        let path = VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?;
        let key = format!("project:{}", path.relative());
        if let Some(bytes) = self.cached(&key) {
            return Ok(bytes.clone());
        }
        let bytes = self.root.read(&path)
            .map_err(|e| anyhow::anyhow!("asset {}: {e}", path.relative()))?;
        self.insert(key, bytes)
    }
    pub fn register(&mut self, client: ClientId, prefix: &str) -> Result<()> {
        ensure!(
            !self.clients.contains_key(&client),
            "duplicate asset client"
        );
        let prefix = if prefix.is_empty() { String::new() } else {
            VfsPath::new(Mount::Asset, prefix).map_err(|e| anyhow::anyhow!("{e}"))?.relative().into()
        };
        let dir: Arc<dyn ClientStorage> = Arc::new(crate::storage::AssetPrefix { source: self.root.clone(), prefix: prefix.clone() });
        #[cfg(not(target_arch = "wasm32"))]
        let dir = if let Some(root) = &self.native_root {
            crate::vfs::asset_storage_from_dir(if prefix.is_empty() { root.try_clone()? } else { root.open_dir(&prefix).context("client asset root")? })
        } else { dir };
        self.clients.insert(client, dir);
        Ok(())
    }
    pub fn key(&self, client: ClientId, path: &str) -> Result<String> {
        let path = VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(self.clients.contains_key(&client), "unknown asset client");
        Ok(format!("client:{}:{}", client.0, path.relative()))
    }
    /// Read a client asset without entering it in the cache (an already
    /// cached copy is returned): for large single-consumer streams such as
    /// world videos, which would otherwise exceed the cache budget.
    pub fn read_uncached_for(&mut self, client: ClientId, path: &str) -> Result<Arc<[u8]>> {
        let key = self.key(client, path)?;
        if let Some(bytes) = self.cached(&key) {
            return Ok(bytes.clone());
        }
        let logical = VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?;
        let bytes = if let Some(storage) = self.asset_storage(client) {
            storage.read(&logical).map_err(|e| anyhow::anyhow!("client asset {path}: {e}"))?
        } else {
            let dir = self.clients.get(&client).context("unknown asset client")?;
            dir.read(&logical).map_err(|e| anyhow::anyhow!("client asset {path}: {e}"))?
        };
        Ok(Arc::from(bytes))
    }
    pub fn read_for(&mut self, client: ClientId, path: &str) -> Result<Arc<[u8]>> {
        let key = self.key(client, path)?;
        if let Some(bytes) = self.cached(&key) {
            return Ok(bytes.clone());
        }
        self.poll_tasks();
        if let Some(bytes) = self.prepared_bytes(client, path) {
            return Ok(bytes);
        }
        let bytes = if let Some(storage) = self.asset_storage(client) {
            let logical = VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?;
            storage
                .read(&logical)
                .map_err(|e| anyhow::anyhow!("client asset {path}: {e}"))?
        } else {
            let dir = self.clients.get(&client).context("unknown asset client")?;
            dir.read(&VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?).map_err(|e| anyhow::anyhow!("client asset {path}: {e}"))?
        };
        self.insert(key, bytes)
    }
    /// Refresh the same capability namespace used by native services after a
    /// mount. Ordinary cached files are invalidated; generated assets retain
    /// their separate immutable namespace.
    pub fn refresh_storage(
        &mut self,
        client: ClientId,
        storage: Arc<dyn ClientStorage>,
    ) -> Result<()> {
        ensure!(self.clients.contains_key(&client), "unknown asset client");
        let prefix = format!("client:{}:", client.0);
        let generated = format!("{prefix}__crysirror/");
        self.bytes.retain(|key, bytes| {
            if key.starts_with(&prefix) && !key.starts_with(&generated) {
                self.total -= bytes.len();
                false
            } else {
                true
            }
        });
        let mut prepared = self.prepared();
        prepared.invalidate(client);
        prepared.storage.insert(client, storage);
        Ok(())
    }
    pub fn register_generated(
        &mut self,
        client: ClientId,
        path: &str,
        data: Vec<u8>,
    ) -> Result<()> {
        ensure!(
            path.starts_with("__crysirror/"),
            "generated resource namespace"
        );
        let key = self.key(client, path)?;
        if let Some(old) = self.cached(&key) {
            ensure!(
                old.as_ref() == data.as_slice(),
                "immutable generated resource changed"
            );
            return Ok(());
        }
        if path.ends_with(".glb") {
            let images = model_image_uris(&data)
                .into_iter()
                .map(|uri| self.key(client, &format!("__crysirror/{uri}")))
                .collect::<Result<Vec<_>>>()?;
            for image in &images {
                *self.model_image_refs.entry(image.clone()).or_default() += 1;
            }
            if !images.is_empty() {
                self.model_image_users.insert(key.clone(), images);
            }
        }
        if asynchronous::DEFAULT_PREPARED_BUDGET.is_none() && (path.ends_with(".glb") || is_model_image(path)) {
            let total = self.model_bytes.checked_add(data.len()).context("generated model byte count overflow")?;
            if let Some(limit) = self.prepared().budget {
                ensure!(total <= limit, "generated models exceed {} MiB budget (resident={}, incoming={})", limit >> 20, self.model_bytes, data.len());
            }
            self.models.insert(key, data.into());
            self.model_bytes = total;
        } else {
            self.insert(key, data)?;
        }
        Ok(())
    }
    /// Drop a generated resource's bytes (`release_model`); an identical
    /// later registration inserts it again.
    pub fn release_generated(&mut self, client: ClientId, path: &str) -> Result<()> {
        ensure!(path.starts_with("__crysirror/"), "generated resource namespace");
        let key = self.key(client, path)?;
        if let Some(bytes) = self.bytes.remove(&key) {
            self.total -= bytes.len();
        }
        if let Some(bytes) = self.models.remove(&key) {
            self.model_bytes -= bytes.len();
        }
        self.release_prepared_path(client, path);
        // The last model referencing an uploaded image releases it.
        for image in self.model_image_users.remove(&key).unwrap_or_default() {
            if let Some(n) = self.model_image_refs.get_mut(&image) {
                *n -= 1;
                if *n == 0 {
                    self.model_image_refs.remove(&image);
                    self.drop_generated_key(&image);
                }
            }
        }
        Ok(())
    }
    /// Drop uploaded model images that no registered model references.
    pub fn purge_unreferenced_model_images(&mut self) {
        let orphans: Vec<String> = self
            .models
            .keys()
            .chain(self.bytes.keys())
            .filter(|k| k.split_once(':').and_then(|(_, rest)| rest.split_once(':')).is_some_and(|(_, p)| is_model_image(p)))
            .filter(|k| !self.model_image_refs.contains_key(*k))
            .cloned()
            .collect();
        for key in orphans {
            self.drop_generated_key(&key);
        }
    }
    fn drop_generated_key(&mut self, key: &str) {
        if let Some(bytes) = self.bytes.remove(key) {
            self.total -= bytes.len();
        }
        if let Some(bytes) = self.models.remove(key) {
            self.model_bytes -= bytes.len();
        }
    }
    /// Whether `path` is served by a mounted container for this client (its
    /// bytes cannot change while mounted, unlike plain project files).
    pub fn container_backed(&self, client: ClientId, path: &str) -> bool {
        let (Some(storage), Ok(logical)) = (self.asset_storage(client), VfsPath::new(Mount::Asset, path)) else {
            return false;
        };
        storage.served_by_container(&logical)
    }
    /// Read an already-published immutable engine resource, scoped to its owner.
    /// Unlike read_for this never falls back to disk or bypasses provider mounts.
    pub fn generated_for(&self, client: ClientId, path: &str) -> Result<Option<Arc<[u8]>>> {
        ensure!(
            path.starts_with("__crysirror/"),
            "generated resource namespace"
        );
        let key = self.key(client, path)?;
        Ok(self.cached(&key).cloned())
    }
    pub fn put_surface(
        &mut self,
        client: ClientId,
        slot: u32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<String> {
        self.put_surface_arc(client, slot, width, height, Arc::from(rgba))
    }
    /// Publish already shared worker output without copying pixels on the owner.
    pub fn put_surface_arc(
        &mut self,
        client: ClientId,
        slot: u32,
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
    ) -> Result<String> {
        ensure!(self.clients.contains_key(&client), "unknown asset client");
        ensure!(
            (1..=8192).contains(&width) && (1..=8192).contains(&height),
            "surface dimensions"
        );
        ensure!(
            rgba.len() as u64 == u64::from(width) * u64::from(height) * 4,
            "surface RGBA length"
        );
        let count = self.surfaces.keys().filter(|(c, _)| *c == client).count();
        let revision = match self.surfaces.get(&(client, slot)) {
            Some(old) => old
                .revision
                .checked_add(1)
                .context("surface revision overflow")?,
            None => {
                ensure!(count < MAX_SURFACES_PER_CLIENT, "surface slot limit");
                1
            }
        };
        let old_bytes = self
            .surfaces
            .get(&(client, slot))
            .map_or(0, |surface| surface.rgba.len());
        let total = self
            .surfaces
            .values()
            .map(|surface| surface.rgba.len())
            .sum::<usize>()
            - old_bytes;
        ensure!(
            total
                .checked_add(rgba.len())
                .is_some_and(|n| n <= 256 * 1024 * 1024),
            "surfaces exceed 256 MiB"
        );
        self.surfaces.insert(
            (client, slot),
            Surface {
                width,
                height,
                rgba,
                revision,
                _resource: None,
            },
        );
        Ok(format!("{SURFACE_PREFIX}{slot}"))
    }
    pub fn remove_surface(&mut self, client: ClientId, slot: u32) -> bool {
        self.surfaces.remove(&(client, slot)).is_some()
    }
    /// Resolve an image asset path that names a surface.
    pub fn surface(&self, client: ClientId, asset: &str) -> Option<Surface> {
        if asset.starts_with("__image_resource/") {
            return match &self.frame_surfaces {Some(frame)=>frame.published.get(&(client,asset.into())).cloned(),None=>self.published_images.get(client,asset)};
        }
        let slot = asset.strip_prefix(SURFACE_PREFIX)?.parse().ok()?;
        match &self.frame_surfaces {
            Some(frame) => frame.surfaces.get(&(client, slot)).cloned(),
            None => self.surfaces.get(&(client, slot)).cloned(),
        }
    }
    pub fn freeze_surfaces(&self) -> SurfaceSnapshot {
        SurfaceSnapshot {
            store: self.store_id(),
            surfaces: self.surfaces.clone(),
            published: self.published_images.snapshot(),
        }
    }
    /// Scope a renderer to frozen surfaces, restoring live lookup on error/unwind.
    pub fn with_frame_surfaces<T>(
        &mut self,
        frame: SurfaceSnapshot,
        work: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            frame.store == self.store_id(),
            "foreign dynamic surface snapshot"
        );
        struct Restore<'a> {
            assets: &'a mut Assets,
            previous: Option<SurfaceSnapshot>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.assets.frame_surfaces = self.previous.take();
            }
        }
        let previous = self.frame_surfaces.replace(frame);
        let guard = Restore {
            assets: self,
            previous,
        };
        work(guard.assets)
    }
    pub fn clear(&mut self) {
        let clients: Vec<_> = self.clients.keys().copied().collect();
        {
            let mut prepared = self.prepared();
            for client in clients {
                prepared.invalidate(client);
            }
        }
        self.bytes.clear();
        self.models.clear();
        self.model_bytes = 0;
        self.total = 0;
        self.surfaces.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_model_backing_does_not_consume_the_file_cache_on_modern_hosts() {
        if asynchronous::DEFAULT_PREPARED_BUDGET.is_some() { return; }
        let tmp = tempfile::tempdir().unwrap();
        let mut assets = Assets::new(tmp.path()).unwrap();
        assets.register(ClientId(1), "").unwrap();
        assets.limit = 4;
        let path = "__crysirror/example.glb";
        assets.register_generated(ClientId(1), path, vec![1; 12]).unwrap();
        assets.register_generated(ClientId(1), path, vec![1; 12]).unwrap();
        assert_eq!(assets.model_bytes, 12);
        assert_eq!(assets.read_for(ClientId(1), path).unwrap().len(), 12);
        assert!(assets.register_generated(ClientId(1), "__crysirror/image.png", vec![0; 5]).is_err());
        assets.set_prepared_budget(16 << 20).unwrap();
        assert!(assets.register_generated(ClientId(1), "__crysirror/oversize.glb", vec![0; 16 << 20]).is_err());
        assets.release_generated(ClientId(1), path).unwrap();
        assert_eq!(assets.model_bytes, 0);
        assert!(assets.generated_for(ClientId(1), path).unwrap().is_none());
    }

    #[test]
    fn identical_names_use_separate_client_roots() {
        let tmp = tempfile::tempdir().unwrap();
        for (dir, bytes) in [("a", b"left".as_slice()), ("b", b"right".as_slice())] {
            std::fs::create_dir(tmp.path().join(dir)).unwrap();
            std::fs::write(tmp.path().join(dir).join("panel"), bytes).unwrap();
        }
        let mut assets = Assets::new(tmp.path()).unwrap();
        assets.register(ClientId(1), "a").unwrap();
        assets.register(ClientId(2), "b").unwrap();
        assert_eq!(
            assets.read_for(ClientId(1), "panel").unwrap().as_ref(),
            b"left"
        );
        assert_eq!(
            assets.read_for(ClientId(2), "panel").unwrap().as_ref(),
            b"right"
        );
    }
    #[cfg(unix)]
    #[test]
    fn relative_symlink_cannot_cross_client_root_even_if_project_can_read_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("a")).unwrap();
        std::fs::create_dir_all(tmp.path().join("b")).unwrap();
        std::fs::write(tmp.path().join("b/secret"), b"other client").unwrap();
        std::os::unix::fs::symlink("../b/secret", tmp.path().join("a/link")).unwrap();
        let mut assets = Assets::new(tmp.path()).unwrap();
        assets.register(ClientId(1), "a").unwrap();
        assert!(assets.read("a/link").is_ok());
        assert!(assets.read_for(ClientId(1), "link").is_err());
    }
    #[test]
    fn released_generated_upload_leaves_the_byte_cache() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("file"), b"plain").unwrap();
        let mut assets = Assets::new(tmp.path()).unwrap();
        let client = ClientId(1);
        assets.register(client, "").unwrap();
        let path = "__crysirror/1-1-1-test.png";
        assets.published_images.retain_upload(client, path, [1, 1], Arc::from(vec![0u8; 4]), false).unwrap();
        assets.register_generated(client, path, vec![7; 16]).unwrap();
        assert!(assets.generated_for(client, path).unwrap().is_some());
        assets.published_images.release(client, path).unwrap();
        assets.read_for(client, "file").unwrap();
        assert!(assets.generated_for(client, path).unwrap().is_none());
        assert_eq!(assets.total, 5);
        // An identical later upload publishes the same immutable name again.
        assets.published_images.retain_upload(client, path, [1, 1], Arc::from(vec![0u8; 4]), false).unwrap();
        assets.register_generated(client, path, vec![7; 16]).unwrap();
        assets.read_for(client, "file").unwrap();
        assert!(assets.generated_for(client, path).unwrap().is_some());
    }
}
