//! The installed game behind the traits of the engine.

use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result};
use crysirror_core::path::Mount;
use crysirror_core::service::{AssetReader, ClientStorage};
use crysirror_resource::read_exact_at;
use crysirror_system35::io::{Codecs, Encoding};
use crysirror_system35::services::{Shared, find};

use crate::files::{Files, Folder};
use crate::formats::archive::Source;
use crate::profile::Game;
use crate::title::{self, Found};

struct Reader(Arc<dyn AssetReader>, u64);

impl Source for Reader {
    fn asset(&self) -> Option<Arc<dyn AssetReader>> {
        Some(self.0.clone())
    }
    fn len(&self) -> u64 {
        self.1
    }
    fn read_at(&self, at: u64, out: &mut [u8]) -> bool {
        read_exact_at(self.0.as_ref(), at, out).is_ok()
    }
}

/// The game folder in the asset mount.
pub struct Assets {
    storage: Arc<dyn ClientStorage>,
    root: String,
    names: Vec<String>,
    encoding: Encoding,
}

impl Assets {
    pub fn open(
        storage: Arc<dyn ClientStorage>,
        root: &str,
        encoding: Encoding,
    ) -> Result<Rc<dyn Folder>> {
        let root = root.trim_matches('/').to_owned();
        let mut names = storage.list(Mount::Asset, &root)?;
        // Include the loose AI5 catalog once, without enumerating speech folders.
        if names.iter().any(|n| n.eq_ignore_ascii_case("nanpa2.exe"))
            && let Some(data) = names.iter().find(|n| n.eq_ignore_ascii_case("DATA"))
        {
            let dir = if root.is_empty() {
                data.clone()
            } else {
                format!("{root}/{data}")
            };
            let mut entries = storage.list(Mount::Asset, &dir)?;
            entries.sort_by_cached_key(|s| s.to_ascii_uppercase());
            names.extend(entries.iter().map(|s| format!("DATA/{s}")));
        }
        Ok(Rc::new(Self {
            storage,
            root,
            names,
            encoding,
        }))
    }
}

impl Folder for Assets {
    fn open(&self, name: &str) -> Option<Rc<dyn Source>> {
        let path = find(self.storage.as_ref(), &self.root, &self.names, name)?;
        reader(self.storage.open_read(&path).ok()?)
    }
    fn names(&self) -> Vec<String> {
        self.names.clone()
    }
    fn decode(&self, text: &[u8]) -> String {
        Shared.decode_text(self.encoding, text)
    }
}

/// A folder before it is mounted.
struct Listed<F> {
    names: Vec<String>,
    open: F,
}
impl<F: Fn(&str) -> Option<Arc<dyn AssetReader>>> Folder for Listed<F> {
    fn open(&self, name: &str) -> Option<Rc<dyn Source>> {
        reader((self.open)(name)?)
    }
    fn names(&self) -> Vec<String> {
        self.names.clone()
    }
    fn decode(&self, text: &[u8]) -> String {
        Shared.decode_text(Encoding::Sjis, text)
    }
}
fn reader(file: Arc<dyn AssetReader>) -> Option<Rc<dyn Source>> {
    let size = file.len().ok()?;
    Some(Rc::new(Reader(file, size)))
}

/// Which game a folder with these names holds, if any.
pub fn identify(
    names: &[String],
    open: impl Fn(&str) -> Option<Arc<dyn AssetReader>> + 'static,
) -> Option<Found> {
    title::find(&listed(names, open), &Shared, None)
}
/// A folder with these names, before it is mounted.
pub fn listed(
    names: &[String],
    open: impl Fn(&str) -> Option<Arc<dyn AssetReader>> + 'static,
) -> Rc<dyn Folder> {
    Rc::new(Listed {
        names: names.to_vec(),
        open,
    })
}

/// The title of a folder and its open archives.
pub fn open(folder: Rc<dyn Folder>, chosen: Option<Game>) -> Result<(Found, Files)> {
    let found = title::find(&folder, &Shared, chosen)
        .context("the folder has no AI5WIN scripts (MES.ARC)")?;
    let files = title::files(folder, &found);
    Ok((found, files))
}
