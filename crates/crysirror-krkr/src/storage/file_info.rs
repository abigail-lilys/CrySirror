// SPDX-License-Identifier: MPL-2.0
//! Logical DOS metadata. Asset providers (including ROMs) and the save
//! overlay have separate identities. No overrides grant write authority.
use super::*;
use crysirror_core::service::StorageMetadata;

const LIMIT: usize = 1 << 20;
const FILE: &str = "krkr/fstat-v1.json";
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Overrides {
    attributes: Option<i64>,
    created: Option<i64>,
    modified: Option<i64>,
    accessed: Option<i64>,
    // Ignore metadata for a replaced slot or a different build.
    source_size: Option<u64>,
    source_modified: Option<i64>,
}
impl Overrides {
    fn matches(&self, m: &StorageMetadata) -> bool {
        self.source_size == m.size && self.source_modified == m.modified_ms
    }
}
type Table = BTreeMap<String, Overrides>;
pub(super) fn load(files: &dyn ClientStorage) -> Table {
    let Ok(path) = VfsPath::new(Mount::Cache, FILE) else {
        return Table::new();
    };
    if !files.exists(&path) {
        return Table::new();
    }
    let Ok(Some(info)) = files.metadata(Mount::Cache, FILE) else {
        return Table::new();
    };
    if !info.size.is_some_and(|s| s <= LIMIT as u64) {
        return Table::new();
    }
    files
        .read(&path)
        .ok()
        .filter(|data| data.len() <= LIMIT)
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}
fn key(mount: Mount, relative: &str) -> String {
    format!("{mount:?}/{relative}")
}

impl Storage {
    pub fn metadata(&self, name: &str) -> Result<Option<StorageMetadata>> {
        let (mount, relative) = self.scoped_location(name)?;
        let Some(mut meta) = self.files.metadata(mount, &relative).map_err(err)? else {
            return Ok(None);
        };
        if let Some(v) = self
            .file_info
            .get(&key(mount, &relative))
            .filter(|v| v.matches(&meta))
        {
            meta.created_ms = v.created.or(meta.created_ms);
            meta.modified_ms = v.modified.or(meta.modified_ms);
            meta.accessed_ms = v.accessed.or(meta.accessed_ms);
        }
        Ok(Some(meta))
    }
    pub(crate) fn attributes(&self, name: &str) -> Result<i64> {
        let (mount, relative) = self.scoped_location(name)?;
        let Some(meta) = self.files.metadata(mount, &relative).map_err(err)? else {
            return Ok(-1);
        };
        let base = if meta.is_directory { 0x10 } else { 0 };
        let bits = self
            .file_info
            .get(&key(mount, &relative))
            .filter(|v| v.matches(&meta))
            .and_then(|v| v.attributes)
            .unwrap_or_else(|| {
                i64::from(
                    mount == Mount::Asset
                        || self.files.read_only(mount, &relative).unwrap_or(false),
                )
            });
        let value = base | (bits & 0x127);
        Ok(if value == 0 { 0x80 } else { value })
    }
    fn publish_info(&mut self, next: Table) -> Result<()> {
        let bytes = serde_json::to_vec(&next)?;
        ensure!(bytes.len() <= LIMIT, "file metadata budget");
        let path = VfsPath::new(Mount::Cache, FILE).map_err(err)?;
        // A ROM-only host can also lack a writable cache. Keep the logical
        // update for this VM only. Other failures (quota, I/O) stay visible.
        match self.files.write_atomic(&path, &bytes) {
            Ok(())
            | Err(crysirror_core::Error::ReadOnly | crysirror_core::Error::Unsupported(_)) => {}
            Err(e) => return Err(err(e)),
        }
        self.file_info = next;
        Ok(())
    }
    pub(crate) fn update_info(
        &mut self,
        name: &str,
        times: [Option<i64>; 3],
        attributes: Option<i64>,
    ) -> Result<bool> {
        let (mount, relative) = self.scoped_location(name)?;
        let Some(meta) = self.files.metadata(mount, &relative).map_err(err)? else {
            return Ok(false);
        };
        let mut next = self.file_info.clone();
        let v = next.entry(key(mount, &relative)).or_default();
        if !v.matches(&meta) {
            *v = Overrides::default();
        }
        v.source_size = meta.size;
        v.source_modified = meta.modified_ms;
        v.created = times[0].or(v.created);
        v.modified = times[1].or(v.modified);
        v.accessed = times[2].or(v.accessed);
        v.attributes = attributes.or(v.attributes);
        self.publish_info(next)?;
        Ok(true)
    }
    pub(crate) fn finish_file_change(
        &mut self,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<()> {
        if self.file_info.is_empty() {
            return Ok(());
        }
        let mut next = self.file_info.clone();
        let mut entry = None;
        if let Some(src) = from
            && let Some(path) = overlay_path(src)?
        {
            entry = next.remove(&key(Mount::Save, path.relative()));
        }
        let mut changed = entry.is_some();
        if let Some(dst) = to
            && let Some(path) = overlay_path(dst)?
        {
            let k = key(Mount::Save, path.relative());
            changed |= next.remove(&k).is_some();
            if let Some(mut v) = entry
                && let Some(info) = self
                    .files
                    .metadata(Mount::Save, path.relative())
                    .map_err(err)?
            {
                v.source_size = info.size;
                v.source_modified = info.modified_ms;
                next.insert(k, v);
            }
        }
        if changed {
            self.publish_info(next)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{state::ClientId, vfs::MemoryProvider};
    use crysirror_runtime::vfs::DiskVfs;

    #[test]
    fn rom_metadata_is_virtual_persistent_and_client_scoped() {
        let assets = tempfile::tempdir().unwrap();
        let writable = tempfile::tempdir().unwrap();
        let mut fs = DiskVfs::new(assets.path(), writable.path()).unwrap();
        let mut rom = MemoryProvider::new();
        rom.insert("rom.bin", b"immutable".to_vec()).unwrap();
        let rom = Arc::new(rom);
        for id in [1, 2] {
            fs.register(ClientId(id), "krkr", &format!("client{id}"))
                .unwrap();
            fs.mount_provider(ClientId(id), "", rom.clone()).unwrap();
        }
        let first = fs.storage(ClientId(1)).unwrap();
        let mut view = Storage::new(first.clone(), "").unwrap();
        assert!(
            view.update_info("rom.bin", [Some(100), Some(200), Some(300)], Some(2))
                .unwrap()
        );
        assert!(!view.update_info("missing.bin", [None; 3], Some(2)).unwrap());
        drop(view);
        let reopened = Storage::new(first.clone(), "").unwrap();
        let m = reopened.metadata("file://./rom.bin").unwrap().unwrap();
        assert_eq!(
            (m.created_ms, m.modified_ms, m.accessed_ms),
            (Some(100), Some(200), Some(300))
        );
        assert_eq!(reopened.attributes("rom.bin").unwrap(), 2);
        assert_eq!(reopened.read_named("rom.bin").unwrap(), b"immutable");
        assert!(!reopened.save_exists("rom.bin"));
        assert_eq!(
            first
                .metadata(Mount::Asset, "rom.bin")
                .unwrap()
                .unwrap()
                .modified_ms,
            None
        );
        let other = Storage::new(fs.storage(ClientId(2)).unwrap(), "").unwrap();
        assert_eq!(
            other.metadata("rom.bin").unwrap().unwrap().modified_ms,
            None
        );
        assert_eq!(other.attributes("rom.bin").unwrap(), 1);
    }
}
