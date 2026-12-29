// SPDX-License-Identifier: MPL-2.0
//! The game folder: one archive for each kind of file, either a CPK, read with the
//! shared reader, or a `.cls` file that lists the loose files of the folder beside it.

use crate::files::{Files, Mount};
use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount as VfsMount, VfsPath};
use crysirror_core::{service::AssetReader, state::ClientId};
use crysirror_formats_arc::legacy_archive;
use crysirror_resource::{Archive, DecodeContext, read_all};
use std::{collections::HashMap, sync::Arc};

pub type Reader = Arc<dyn AssetReader>;

/// The archives by the start of their file names. Only movies and voices may be missing.
pub const ARCHIVES: [(Mount, &str); 9] = [
    (Mount::Script, "SCRIPT"),
    (Mount::Background, "BG"),
    (Mount::Character, "CHARA"),
    (Mount::Mask, "MASK"),
    (Mount::System, "SYSTEM"),
    (Mount::Music, "BGM"),
    (Mount::Sound, "SE"),
    (Mount::Voice, "VOICE"),
    (Mount::Movie, "MOVIE"),
];
const OPTIONAL: [Mount; 2] = [Mount::Voice, Mount::Movie];
/// Most bytes of a file that is read as a whole.
const LARGEST: u64 = 64 << 20;

/// The game folder, by paths in it.
pub trait Folder: Send + Sync {
    /// Names of the files directly in the folder itself.
    fn names(&self) -> Result<Vec<String>>;
    fn open(&self, path: &str) -> Result<Reader>;
}

enum Entries {
    /// With the archive's entry for each file number.
    Pack(Box<dyn Archive>, HashMap<u32, u32>),
    /// Paths; the line is the file number.
    List(Vec<Option<String>>),
}

fn loose_entry(stem: &str, line: &str) -> Result<Option<String>> {
    // Empty lines are unused file numbers. Removing them would renumber the
    // rest of the archive and could redirect script calls or voice cues.
    let name = line.trim_end().replace('\\', "/");
    if name.is_empty() {
        return Ok(None);
    }
    let relative = VfsPath::new(VfsMount::Asset, &name)?;
    let full = VfsPath::new(VfsMount::Asset, &format!("{stem}/{}", relative.relative()))?;
    Ok(Some(full.relative().to_owned()))
}

pub struct Archives {
    folder: Box<dyn Folder>,
    mounts: HashMap<Mount, Entries>,
    context: DecodeContext,
}

fn find<'a>(names: &'a [String], stem: &str, extension: &str) -> Option<&'a String> {
    names.iter().find(|name| {
        name.rsplit_once('.').is_some_and(|(start, end)| {
            start.eq_ignore_ascii_case(stem) && end.eq_ignore_ascii_case(extension)
        })
    })
}

/// The file of an archive, by its name in the game folder.
fn file<'a>(names: &'a [String], stem: &str) -> Option<&'a String> {
    find(names, stem, "cpk").or_else(|| find(names, stem, "cls"))
}

/// The scripts archive of a folder that has all the archives the game needs, by name.
pub fn scripts(names: &[String]) -> Option<&String> {
    ARCHIVES
        .iter()
        .all(|(mount, stem)| OPTIONAL.contains(mount) || file(names, stem).is_some())
        .then(|| file(names, "SCRIPT"))?
}

impl Archives {
    pub fn open(folder: Box<dyn Folder>, client: ClientId) -> Result<Self> {
        Self::open_some(folder, client, &ARCHIVES)
    }

    /// Opens the scripts and nothing else, to see which game they are of.
    pub fn open_scripts(folder: Box<dyn Folder>, client: ClientId) -> Result<Self> {
        Self::open_some(folder, client, &ARCHIVES[..1])
    }

    fn open_some(
        folder: Box<dyn Folder>,
        client: ClientId,
        archives: &[(Mount, &str)],
    ) -> Result<Self> {
        let context = DecodeContext::new(client);
        let names = folder.names().context("game folder")?;
        let mut mounts = HashMap::new();
        for (mount, stem) in archives {
            let entries = match file(&names, stem) {
                Some(name) => {
                    Self::entries(&*folder, name, &context).with_context(|| name.clone())?
                }
                None if OPTIONAL.contains(mount) => continue,
                None => anyhow::bail!("{stem}.CPK or {stem}.cls is missing"),
            };
            mounts.insert(*mount, entries);
        }
        Ok(Self {
            folder,
            mounts,
            context,
        })
    }

    fn entries(folder: &dyn Folder, name: &str, context: &DecodeContext) -> Result<Entries> {
        let reader = folder.open(name)?;
        let (stem, extension) = name.rsplit_once('.').context("archive name")?;
        if extension.eq_ignore_ascii_case("cls") {
            let limit = context.limits.max_index_size.min(LARGEST);
            let list = String::from_utf8(read_all(&*reader, limit)?)?;
            let list = list.trim_start_matches('\u{feff}');
            let mut paths = Vec::new();
            for line in list.lines() {
                ensure!(paths.len() < context.limits.max_entries, "CLS entry limit");
                paths.push(
                    loose_entry(stem, line).with_context(|| format!("CLS file {}", paths.len()))?,
                );
            }
            return Ok(Entries::List(paths));
        }
        let format = legacy_archive("cri/cpk").context("the shared CPK reader")?;
        let archive = format.open(reader, context)?;
        let ids = archive
            .entries()
            .iter()
            .map(|entry| {
                let facts = archive.entry_metadata(entry.id);
                let id = facts["cpk_id"].as_u64().context("CPK file number")?;
                Ok((u32::try_from(id)?, entry.id))
            })
            .collect::<Result<_>>()?;
        Ok(Entries::Pack(archive, ids))
    }

    pub fn reader(&self, mount: Mount, id: u32) -> Result<Reader> {
        let find = || match self.mounts.get(&mount)? {
            Entries::Pack(archive, ids) => Some(archive.open(*ids.get(&id)?, &self.context)),
            Entries::List(paths) => Some(self.folder.open(paths.get(id as usize)?.as_deref()?)),
        };
        find()
            .context("not in the archive")
            .flatten()
            .with_context(|| format!("{mount:?} file {id}"))
    }

    pub fn read(&self, mount: Mount, id: u32) -> Result<Vec<u8>> {
        let reader = self.reader(mount, id)?;
        read_all(&*reader, LARGEST).with_context(|| format!("{mount:?} file {id}"))
    }

    /// The first bytes of a file.
    pub fn start(&self, mount: Mount, id: u32, length: usize) -> Result<Vec<u8>> {
        let reader = self.reader(mount, id)?;
        let mut data = vec![0; length.min(usize::try_from(reader.len()?)?)];
        crysirror_resource::read_exact_at(&*reader, 0, &mut data)?;
        Ok(data)
    }

    /// The numbers of the files in an archive.
    pub fn ids(&self, mount: Mount) -> Vec<u32> {
        let mut ids: Vec<_> = match self.mounts.get(&mount) {
            Some(Entries::Pack(_, ids)) => ids.keys().copied().collect(),
            Some(Entries::List(paths)) => paths
                .iter()
                .enumerate()
                .filter_map(|(id, path)| path.as_ref().map(|_| id as u32))
                .collect(),
            None => Vec::new(),
        };
        ids.sort_unstable();
        ids
    }
}

impl Files for Arc<Archives> {
    fn read(&self, mount: Mount, id: u32) -> Result<Vec<u8>> {
        Archives::read(self, mount, id)
    }

    fn exists(&self, mount: Mount, id: u32) -> bool {
        match self.mounts.get(&mount) {
            Some(Entries::Pack(_, ids)) => ids.contains_key(&id),
            Some(Entries::List(paths)) => paths.get(id as usize).is_some_and(Option::is_some),
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_paths_stay_in_their_archive() -> Result<()> {
        assert_eq!(loose_entry("SCRIPT", "  ")?, None);
        assert_eq!(
            loose_entry("SCRIPT", r"chapter\a.scx")?.as_deref(),
            Some("SCRIPT/chapter/a.scx")
        );
        for path in ["../other", r"..\other", r"C:\other", "/other", r"\other"] {
            assert!(loose_entry("SCRIPT", path).is_err());
        }
        Ok(())
    }
}
