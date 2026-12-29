// SPDX-License-Identifier: MPL-2.0
//! The files of a game folder: loose ones and those in archives.

use crate::archive::{self, Entry, HEAD};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// The game folder. Paths have forward slashes and any case.
pub trait Files {
    /// All files of the folder and of the folders in [`FOLDERS`].
    fn paths(&self) -> &[String];
    /// Nothing when there is no such file.
    fn size(&self, path: &str) -> Result<Option<u64>>;
    fn read(&self, path: &str, offset: u64, length: usize) -> Result<Vec<u8>>;
}

/// Folders that hold loose files or more archives. `ic` has the archives of the first
/// part of *White Album 2*; *ToHeart2* keeps its archives in `pak`.
pub const FOLDERS: [&str; 15] = [
    "ic", "pak", "script", "ck-gal", "sdt", "fnt", "fon", "bak", "char", "grp", "bgm", "se",
    "voice", "movie", "mov",
];
/// Replaces files of all other archives.
const PATCH: &str = "patch";
/// Where archives are, in the order of search.
const PLACES: [&str; 3] = ["", "pak/", "ic/"];

/// A folder on disk.
pub struct Folder {
    root: PathBuf,
    paths: Vec<String>,
}

impl Folder {
    fn scoped(root: &Path, name: &str) -> Result<PathBuf> {
        let path = root.join(name).canonicalize()?;
        ensure!(
            path.starts_with(root),
            "Leaf file escapes game folder: {name}"
        );
        Ok(path)
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into().canonicalize()?;
        let list = |folder: &Path| -> Result<Vec<String>> {
            let entries = fs::read_dir(folder).with_context(|| folder.display().to_string())?;
            let mut names = Vec::new();
            for entry in entries {
                names.extend(entry?.file_name().into_string().ok());
            }
            names.sort();
            Ok(names)
        };
        let mut paths = Vec::new();
        for name in list(&root)? {
            let known = FOLDERS.contains(&&*name.to_ascii_lowercase());
            if known && root.join(&name).is_dir() {
                let files = list(&Self::scoped(&root, &name)?)?;
                paths.extend(files.iter().map(|file| format!("{name}/{file}")));
            } else {
                paths.push(name);
            }
        }
        Ok(Self { root, paths })
    }
}

impl Files for Folder {
    fn paths(&self) -> &[String] {
        &self.paths
    }

    fn size(&self, path: &str) -> Result<Option<u64>> {
        if !self.paths.iter().any(|other| other == path) {
            return Ok(None);
        }
        let data =
            fs::metadata(Self::scoped(&self.root, path)?).with_context(|| path.to_owned())?;
        Ok(data.is_file().then_some(data.len()))
    }

    fn read(&self, path: &str, offset: u64, length: usize) -> Result<Vec<u8>> {
        let name = Self::scoped(&self.root, path)?;
        let mut file = fs::File::open(name).with_context(|| path.to_owned())?;
        let size = file.metadata()?.len();
        ensure!(
            offset <= size && length as u64 <= size - offset,
            "{path} is cut off"
        );
        file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0; length];
        file.read_exact(&mut data)
            .with_context(|| path.to_owned())?;
        Ok(data)
    }
}

struct Archive {
    path: String,
    size: u64,
    entries: BTreeMap<String, Entry>,
}

/// Where a file is.
#[derive(Clone, Debug)]
pub enum Place<'a> {
    Loose(&'a str),
    Packed { archive: &'a str, entry: &'a Entry },
}

pub struct Store {
    files: Box<dyn Files + Send + Sync>,
    /// Loose files by their path in lower case.
    loose: BTreeMap<String, String>,
    /// By the archive's name without its ending, in the order of search.
    archives: BTreeMap<String, Vec<Archive>>,
}

/// Reads the index of an archive; nothing for a file of another kind.
pub fn index(files: &dyn Files, path: &str) -> Result<Option<Vec<Entry>>> {
    let size = files.size(path)?.unwrap_or(0);
    let head = files.read(path, 0, size.min(HEAD as u64) as usize)?;
    let Some((kind, count, start)) = archive::head(&head)? else {
        return Ok(None);
    };
    let length = count * kind.entry_size();
    ensure!(
        start as u64 + length as u64 <= size,
        "the index of {path} is cut off"
    );
    let index = files.read(path, start as u64, length)?;
    Ok(Some(kind.entries(&index)?))
}

impl Store {
    pub fn open(files: Box<dyn Files + Send + Sync>) -> Result<Self> {
        let paths = files.paths().iter();
        let loose: BTreeMap<_, _> = paths
            .map(|path| (path.to_ascii_lowercase(), path.clone()))
            .collect();
        let mut archives = BTreeMap::<String, Vec<Archive>>::new();
        for place in PLACES {
            for (lower, path) in &loose {
                let name = lower.strip_prefix(place).filter(|name| !name.contains('/'));
                let Some(name) = name.and_then(|name| name.strip_suffix(".pak")) else {
                    continue;
                };
                // Movies have this ending too and no index.
                if let Some(entries) = index(&*files, path).with_context(|| path.clone())? {
                    let entries = entries
                        .into_iter()
                        .map(|entry| (entry.name.to_ascii_lowercase(), entry))
                        .collect();
                    archives.entry(name.to_owned()).or_default().push(Archive {
                        size: files.size(path)?.unwrap_or(0),
                        path: path.clone(),
                        entries,
                    });
                }
            }
        }
        Ok(Self {
            files,
            loose,
            archives,
        })
    }

    /// Finds a file of a folder: loose, in the patch, in the folder's archives.
    pub fn find(&self, folder: &str, name: &str) -> Option<Place<'_>> {
        let (folder, name) = (folder.to_ascii_lowercase(), name.to_ascii_lowercase());
        if let Some(path) = self.loose.get(&format!("{folder}/{name}")) {
            return Some(Place::Loose(path));
        }
        let archives = [PATCH, &folder].into_iter();
        let mut archives = archives
            .filter_map(|name| self.archives.get(name))
            .flatten();
        archives.find_map(|archive| {
            let entry = archive.entries.get(&name)?;
            Some(Place::Packed {
                archive: &archive.path,
                entry,
            })
        })
    }

    pub fn has(&self, folder: &str, name: &str) -> bool {
        self.find(folder, name).is_some()
    }

    pub fn has_archive(&self, name: &str) -> bool {
        self.archives.contains_key(name)
    }

    /// Nothing when there is no such file.
    pub fn read(&self, folder: &str, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(place) = self.find(folder, name) else {
            return Ok(None);
        };
        let data = match place {
            Place::Loose(path) => {
                let size = self.files.size(path)?.unwrap_or(0);
                ensure!(
                    size <= crate::bytes::MAX_UNPACKED as u64,
                    "{path} is too large"
                );
                self.files.read(path, 0, size as usize)
            }
            Place::Packed { archive, entry } => self.unpack(archive, entry),
        };
        data.map(Some).with_context(|| format!("{folder}/{name}"))
    }

    fn unpack(&self, archive: &str, entry: &Entry) -> Result<Vec<u8>> {
        let size = self.files.size(archive)?.unwrap_or(0);
        ensure!(
            entry.offset + entry.size as u64 <= size,
            "{} lies outside of {archive}",
            entry.name
        );
        entry.unpack(self.files.read(archive, entry.offset, entry.size)?)
    }

    /// A file of the game's folder itself, if it has at most so many bytes.
    pub fn beside(&self, name: &str, most: usize) -> Result<Option<Vec<u8>>> {
        let Some(path) = self.loose.get(&name.to_ascii_lowercase()) else {
            return Ok(None);
        };
        let size = self.files.size(path)?.unwrap_or(0);
        ensure!(size <= most as u64, "{path} is too large");
        self.files.read(path, 0, size as usize).map(Some)
    }

    /// Programs in the game's folder.
    pub fn programs(&self) -> impl Iterator<Item = &str> {
        let names = self.loose.keys().map(String::as_str);
        names.filter(|name| !name.contains('/') && name.ends_with(".exe"))
    }

    /// The path of a file next to the archives.
    pub fn path(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        let mut paths = PLACES
            .iter()
            .chain(&["movie/", "mov/"])
            .map(|place| self.loose.get(&format!("{place}{name}")));
        paths.find_map(|path| path.map(String::as_str))
    }

    /// The path of the largest file next to the archives, or in a folder for movies, whose
    /// name starts like this.
    pub fn largest(&self, start: &str) -> Option<&str> {
        let start = start.to_ascii_lowercase();
        let named = self.loose.iter().filter(|(lower, _)| {
            let name = lower.rsplit('/').next().unwrap_or(lower);
            name.starts_with(&start) && !name.ends_with(".pak")
        });
        let size = |path: &str| self.files.size(path).ok().flatten().unwrap_or(0);
        let path = named.max_by_key(|(_, path)| size(path));
        path.map(|(_, path)| path.as_str())
    }

    /// The names in a folder: loose files, then each archive's.
    pub fn names(&self, folder: &str) -> Vec<&str> {
        let prefix = format!("{folder}/");
        let loose = self.loose.iter();
        let loose = loose
            .filter(|(lower, _)| lower.starts_with(&prefix))
            .map(|(_, path)| &path[prefix.len()..]);
        let archives = self.archives.get(folder).into_iter().flatten();
        let packed = archives.flat_map(|archive| archive.entries.values());
        loose
            .chain(packed.map(|entry| entry.name.as_str()))
            .collect()
    }

    /// Every archive with its size and entries.
    pub fn archives(&self) -> impl Iterator<Item = (&str, u64, impl Iterator<Item = &Entry>)> {
        let archives = self.archives.values().flatten();
        archives.map(|archive| (&*archive.path, archive.size, archive.entries.values()))
    }
}
