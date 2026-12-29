//! A borrowed asset capability and a local, single-writer save tree for BGI.
use super::*;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use ethornell_vm::{
    archive::ArchiveSource,
    runtime::hosted_files::{ResourceFiles, UserStore},
};
use std::io::{self, Read, Seek};

struct Assets(game_network::Directory, Vec<(String, u64)>);
#[derive(Debug)]
struct Source(game_network::File);
impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
impl Seek for Source {
    fn seek(&mut self, from: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(from)
    }
}
impl ArchiveSource for Source {
    fn byte_len(&mut self) -> io::Result<u64> {
        Ok(self.0.len())
    }
}
impl ResourceFiles for Assets {
    fn list(&self) -> Vec<(String, u64)> {
        self.1.clone()
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn ArchiveSource>> {
        Ok(Box::new(Source(self.0.open(path)?)))
    }
}
const LOCK: &str = ".ethornell-session.lock";
struct Saves {
    storage: Arc<dyn ClientStorage>,
    _lock: std::fs::File,
}
impl UserStore for Saves {
    fn overlay_install_root(&self) -> bool {
        true
    }
    fn persist(&self, path: &str, data: Option<&[u8]>) {
        if let Err(e) = self.try_persist(path, data) {
            tracing::error!("BGI save failed: {e}");
        }
    }
    fn try_persist(&self, path: &str, data: Option<&[u8]>) -> io::Result<()> {
        if path.eq_ignore_ascii_case(LOCK) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let p = VfsPath::new(Mount::Save, path).map_err(io::Error::other)?;
        match data {
            Some(bytes) => self.storage.write_atomic(&p, bytes),
            None => self.storage.remove(&p),
        }
        .map_err(io::Error::other)
    }
}
fn enumerate(storage: &dyn ClientStorage, mount: Mount, root: &str) -> Result<Vec<(String, u64)>> {
    let mut stack = vec![(String::new(), 0)];
    let mut files = Vec::new();
    let mut count = 0;
    while let Some((parent, depth)) = stack.pop() {
        ensure!(depth <= 64, "BGI directory depth exceeded");
        let dir = if root.is_empty() {
            parent.clone()
        } else if parent.is_empty() {
            root.into()
        } else {
            format!("{root}/{parent}")
        };
        for name in storage.list(mount, &dir)? {
            count += 1;
            ensure!(count <= 100_000, "BGI file index budget exceeded");
            ensure!(!name.contains(['/', '\\']), "invalid BGI entry");
            // The launcher also exposes parsed archive members as a virtual
            // tree. Only index original archives, once.
            if mount == Mount::Asset && parent.is_empty() && name == "__bgi" {
                continue;
            }
            if name.eq_ignore_ascii_case(LOCK) {
                continue;
            }
            let rel = if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            };
            let key = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            VfsPath::new(mount, &key)?;
            let m = storage
                .metadata(mount, &key)?
                .context("BGI file disappeared")?;
            if m.is_directory {
                stack.push((rel, depth + 1))
            } else {
                files.push((rel, m.size.context("BGI file size")?))
            }
        }
    }
    Ok(files)
}
pub(super) fn open(
    mut config: HostConfig,
    script: &str,
    storage: Arc<dyn ClientStorage>,
    prefix: &str,
) -> Result<HostRuntime> {
    let dir = crysirror_capfs::fs::Dir::open_ambient_dir(
        &config.user_root,
        crysirror_capfs::ambient_authority(),
    )?;
    let lock = dir
        .open_with(
            LOCK,
            crysirror_capfs::fs::OpenOptions::new()
                .write(true)
                .create(true),
        )?
        .into_std();
    lock.try_lock()
        .context("BGI save directory already in use")?;
    let files = enumerate(storage.as_ref(), Mount::Asset, prefix)?;
    let assets = Assets(
        game_network::Directory::from_client_storage(storage.clone(), prefix)?,
        files,
    );
    let mut restored = Vec::new();
    let mut total = 0u64;
    for (path, size) in enumerate(storage.as_ref(), Mount::Save, "")? {
        total = total.saturating_add(size);
        ensure!(total <= 256 * 1024 * 1024, "BGI restore budget exceeded");
        restored.push((
            path.clone(),
            storage.read(&VfsPath::new(Mount::Save, &path)?)?,
        ));
    }
    if let Some(font) = config.font_path.take() {
        config.font_data = Some(std::fs::read(font)?);
    }
    Ok(HostRuntime::create_with_storage(
        config,
        script,
        Arc::new(assets),
        Arc::new(Saves {
            storage,
            _lock: lock,
        }),
        restored,
    )?)
}
