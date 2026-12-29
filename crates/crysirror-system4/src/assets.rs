// Copyright (C) 2019 Nunuhara Cabbage; Rust (C) 2026 CrySirror contributors.
// xsystem4 a85467d src/asset_manager.c native policy.
//! Native resource class, one-based ID and archive-name policy only. ALD
//! parsing/streams are provided by CrySirror's shared formats archive API.
use anyhow::{ensure, Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
    state::ClientId,
};
use crysirror_formats_arc::ald_catalog::{AldCatalog, AldVolume};
use crysirror_resource::{Archive, DecodeContext};
use std::{collections::BTreeMap, sync::Arc};
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Music,
    Sound,
    Cg,
    Data,
    Voice,
    /// Moving pictures of the interface.
    Flat,
    /// Windows of the interface, ready made.
    Pact,
    Flash,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    pub class: Class,
    pub volume: u8,
    pub source: String,
    pub mount: String,
}
impl Volume {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.volume < 26, "System4 ALD volume index");
        for path in [&self.source, &self.mount] {
            ensure!(
                !path.is_empty() && VfsPath::new(Mount::Asset, path)?.relative() == path,
                "System4 archive capability path"
            );
        }
        Ok(())
    }
}
/// Native ALD classification. The original AIN basename, class letter and
/// A..Z volume letter carry meaning; arbitrary directory order does not.
pub fn classify(program: &str, file: &str) -> Option<(Class, u8)> {
    let base = program.rsplit_once('.')?.0;
    let prefix = file.get(..base.len())?;
    if !prefix.eq_ignore_ascii_case(base) {
        return None;
    }
    let suffix = file.get(base.len()..)?.as_bytes();
    // Later games keep each class in one archive of another kind.
    let class = [
        (&b"BA.afa"[..], Class::Music),
        (b"WA.afa", Class::Sound),
        (b"Sound.afa", Class::Sound),
        (b"CG.afa", Class::Cg),
        (b"Voice.afa", Class::Voice),
        (b"Flat.afa", Class::Flat),
        (b"Pact.afa", Class::Pact),
        (b"AFF.afa", Class::Flash),
    ];
    if let Some((_, class)) = class.into_iter().find(|(name, _)| suffix.eq_ignore_ascii_case(name)) {
        return Some((class, SINGLE));
    }
    if suffix.len() != 6 || suffix[2] != b'.' || !suffix[3..].eq_ignore_ascii_case(b"ald") {
        return None;
    }
    let volume = suffix[1].to_ascii_uppercase();
    if !volume.is_ascii_uppercase() {
        return None;
    }
    let class = match suffix[0].to_ascii_uppercase() {
        b'B' => Class::Music,
        b'W' => Class::Sound,
        b'G' => Class::Cg,
        b'D' => Class::Data,
        _ => return None,
    };
    Some((class, volume - b'A'))
}
/// The volume letter that an archive without volumes gets.
const SINGLE: u8 = 25;
/// How the shared archive services name the format of a source.
pub fn format(source: &str) -> &'static str {
    let afa = source.len() > 4 && source.as_bytes()[source.len() - 4..].eq_ignore_ascii_case(b".afa");
    if afa { "alice-soft/afa" } else { "alice-soft/ald" }
}
enum Group {
    Volumes { catalog: AldCatalog, mounts: BTreeMap<u8, String> },
    Single { archive: Box<dyn Archive>, mount: String, numbers: BTreeMap<i32, usize>, names: BTreeMap<String, i32> },
}
/// A file's name without its extension, for a lookup by name.
fn stem(name: &str) -> String {
    let name = name.replace('\\', "/").to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((stem, extension)) if !extension.contains('/') => stem.into(),
        _ => name,
    }
}
impl Group {
    fn single(source: Arc<dyn crysirror_core::service::AssetReader>, mount: &str, cx: &DecodeContext) -> Result<Self> {
        let format = crysirror_formats_arc::legacy_archive("alice-soft/afa").context("System4 archive format")?;
        let archive = format.open(source, cx)?;
        let (mut numbers, mut names) = (BTreeMap::new(), BTreeMap::new());
        for (i, entry) in archive.entries().iter().enumerate() {
            let name = stem(&entry.path);
            let given = archive.entry_metadata(entry.id)["number"].as_i64().and_then(|n| i32::try_from(n).ok());
            // Without numbers in the table a file is called by its number, or
            // the files count from one.
            let last = name.rsplit('/').next().unwrap_or_default();
            let number = given.or_else(|| last.parse().ok()).unwrap_or(i as i32 + 1);
            if number <= 0 {
                continue;
            }
            numbers.entry(number).or_insert(i);
            names.entry(name).or_insert(number);
        }
        Ok(Self::Single { archive, mount: mount.into(), numbers, names })
    }
}
pub struct Assets {
    groups: BTreeMap<Class, Group>,
}
impl Assets {
    /// CPU/IO operation: caller runs it on an admitted resource worker and
    /// transfers the immutable result back to the VM owner.
    pub fn load(
        client: ClientId,
        storage: &dyn ClientStorage,
        volumes: &[Volume],
        cancel: crysirror_tasks::Cancellation,
    ) -> Result<Self> {
        ensure!(volumes.len() <= 104, "System4 archive volume count budget");
        let mut grouped: BTreeMap<Class, Vec<&Volume>> = BTreeMap::new();
        for volume in volumes {
            volume.validate()?;
            grouped.entry(volume.class).or_default().push(volume);
        }
        let mut groups = BTreeMap::new();
        let mut cx = DecodeContext::new(client).with_cancellation(cancel.clone());
        cx.limits.max_entry_size = 1024 * 1024 * 1024;
        for (class, group) in grouped {
            if let Some(volume) = group.iter().find(|v| format(&v.source) == "alice-soft/afa") {
                let source = storage.open_asset(&VfsPath::new(Mount::Asset, &volume.source)?)?;
                groups.insert(class, Group::single(source, &volume.mount, &cx)?);
                continue;
            }
            let mut readers = Vec::new();
            let mut mounts = BTreeMap::new();
            for volume in group {
                cancel.check()?;
                ensure!(
                    mounts.insert(volume.volume, volume.mount.clone()).is_none(),
                    "duplicate System4 class/volume"
                );
                readers.push(AldVolume {
                    number: volume.volume,
                    source: storage.open_asset(&VfsPath::new(Mount::Asset, &volume.source)?)?,
                });
            }
            groups.insert(
                class,
                Group::Volumes {
                    catalog: AldCatalog::load(readers, &cx)?,
                    mounts,
                },
            );
        }
        Ok(Self { groups })
    }
    /// One-based AIN resource number -> shared mount-relative asset path.
    /// True holes are absent; references to missing volumes are errors.
    pub fn path(&self, class: Class, native_id: i32) -> Result<Option<String>> {
        if native_id <= 0 {
            return Ok(None);
        }
        let Some(group) = self.groups.get(&class) else {
            return Ok(None);
        };
        let (catalog, mounts) = match group {
            Group::Volumes { catalog, mounts } => (catalog, mounts),
            Group::Single { archive, mount, numbers, .. } => {
                let entry = numbers.get(&native_id).map(|i| &archive.entries()[*i]);
                return Ok(entry.map(|entry| format!("{mount}/{}", entry.path.replace('\\', "/"))));
            }
        };
        let Some(entry) = catalog.entry(native_id as u32 - 1)? else {
            return Ok(None);
        };
        let volume = u8::try_from(
            entry.metadata["volume"]
                .as_u64()
                .context("System4 shared ALD volume metadata")?,
        )?;
        let prefix = mounts
            .get(&volume)
            .context("System4 shared ALD mount absent")?;
        let path = format!("{prefix}/{}", entry.path);
        ensure!(
            VfsPath::new(Mount::Asset, &path)?.relative() == path,
            "System4 ALD member capability path"
        );
        Ok(Some(path))
    }
    /// Streaming access uses the very same shared catalogue. This is useful
    /// for native numbered binary tables without decoding the entire archive.
    pub fn open(
        &self,
        class: Class,
        native_id: i32,
        cx: &DecodeContext,
    ) -> Result<Option<Arc<dyn crysirror_core::service::AssetReader>>> {
        if native_id <= 0 {
            return Ok(None);
        }
        let Some(group) = self.groups.get(&class) else {
            return Ok(None);
        };
        match group {
            Group::Volumes { catalog, .. } => {
                let id = native_id as u32 - 1;
                Ok(if catalog.entry(id)?.is_some() { Some(catalog.open(id, cx)?) } else { None })
            }
            Group::Single { archive, numbers, .. } => {
                let entry = numbers.get(&native_id).map(|i| archive.entries()[*i].id);
                entry.map(|id| archive.open(id, cx)).transpose()
            }
        }
    }
    /// The numbers of a class that have a file, for a report on a game.
    pub fn numbers(&self, class: Class) -> Vec<i32> {
        match self.groups.get(&class) {
            None => Vec::new(),
            Some(Group::Volumes { catalog, .. }) => catalog.entries().iter().map(|e| e.id as i32 + 1).collect(),
            Some(Group::Single { numbers, .. }) => numbers.keys().copied().collect(),
        }
    }
    /// The names of a class that hold `part`, in order.
    pub fn names(&self, class: Class, part: &str) -> impl Iterator<Item = &str> {
        let names = match self.groups.get(&class) {
            Some(Group::Single { names, .. }) => Some(names),
            _ => None,
        };
        let part = stem(part);
        names.into_iter().flat_map(|n| n.keys()).map(String::as_str).filter(move |n| n.contains(&part))
    }
    /// The number of a file that a script names, without folder or extension.
    pub fn number(&self, class: Class, name: &str) -> Option<i32> {
        match self.groups.get(&class)? {
            // These archives have numbers only, and the name is one.
            Group::Volumes { .. } => {
                let digits = name.trim_start().split(|c: char| !c.is_ascii_digit()).next()?;
                digits.parse().ok().filter(|n| *n > 0)
            }
            Group::Single { names, .. } => names.get(&stem(name)).copied(),
        }
    }
}

impl std::fmt::Debug for Assets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("System4Assets")
            .field("classes", &self.groups.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn archives_are_told_by_their_names() {
        let class = |name| classify("Game.ain", name);
        assert_eq!(class("GameGB.ald"), Some((Class::Cg, 1)));
        assert_eq!(class("gameCG.afa"), Some((Class::Cg, SINGLE)));
        assert_eq!(class("GameSound.AFA"), Some((Class::Sound, SINGLE)));
        assert_eq!(class("GameFlat.afa"), Some((Class::Flat, SINGLE)));
        assert_eq!(class("GameAFF.afa"), Some((Class::Flash, SINGLE)));
        assert_eq!(class("GameMovie.afa"), None);
        assert_eq!(class("OtherCG.afa"), None);
        assert_eq!((format("x.AFA"), format("GameGA.ald")), ("alice-soft/afa", "alice-soft/ald"));
        assert_eq!(stem("cg\\Event\\E001.Qnt"), "cg/event/e001");
    }
    /// An archive with these files; without numbers they are counted.
    fn afa(files: &[(&str, Vec<u8>)], numbers: Option<&[i32]>) -> Vec<u8> {
        let (mut table, mut data) = (Vec::new(), Vec::new());
        for (i, (name, bytes)) in files.iter().enumerate() {
            let room = name.len().next_multiple_of(4) + 4;
            table.extend((name.len() as i32).to_le_bytes());
            table.extend((room as i32).to_le_bytes());
            table.extend(name.bytes().chain(std::iter::repeat(0)).take(room));
            table.extend(numbers.iter().flat_map(|n| n[i].to_le_bytes()));
            table.extend([0; 8]);
            table.extend((data.len() as i32).to_le_bytes());
            table.extend((bytes.len() as i32).to_le_bytes());
            data.extend(bytes);
        }
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut packed, &table).unwrap();
        let packed = packed.finish().unwrap();
        let mut out = b"AFAH\0\0\0\0AlicArch".to_vec();
        for n in [2, 0, 44 + packed.len() as i32] {
            out.extend(n.to_le_bytes());
        }
        out.extend(b"INFO");
        for n in [packed.len(), table.len(), files.len()] {
            out.extend((n as i32).to_le_bytes());
        }
        out.extend(packed.into_iter().chain(data));
        out
    }
    /// Archives with numbered files, for tests of whole calls.
    pub(crate) fn assets(classes: &[(Class, Vec<(&str, i32, Vec<u8>)>)]) -> Assets {
        let cx = DecodeContext::new(ClientId(1));
        let groups = classes.iter().map(|(class, files)| {
            let numbers = files.iter().map(|f| f.1).collect::<Vec<_>>();
            let files = files.iter().map(|f| (f.0, f.2.clone())).collect::<Vec<_>>();
            let source = crysirror_core::service::MemoryAssetReader(afa(&files, Some(&numbers)).into());
            (*class, Group::single(Arc::new(source), &format!("__{class:?}"), &cx).unwrap())
        });
        Assets { groups: groups.collect() }
    }
    #[test]
    fn a_single_archive_answers_by_number_and_by_name() {
        let archive = |numbers: Option<[i32; 2]>| {
            let files = [("E\\a.qnt", b"AAA".to_vec()), ("b.qnt", b"BB".to_vec())];
            let bytes = afa(&files, numbers.as_ref().map(|n| n.as_slice()));
            let source = crysirror_core::service::MemoryAssetReader(bytes.into());
            let cx = DecodeContext::new(ClientId(1));
            let group = Group::single(Arc::new(source), "__cg", &cx).unwrap();
            Assets { groups: [(Class::Cg, group)].into() }
        };
        let numbered = archive(Some([40, 7]));
        assert_eq!(numbered.path(Class::Cg, 40).unwrap().as_deref(), Some("__cg/E/a.qnt"));
        assert_eq!(numbered.number(Class::Cg, "e/A"), Some(40));
        assert!(numbered.path(Class::Cg, 1).unwrap().is_none());
        let counted = archive(None);
        assert_eq!(counted.path(Class::Cg, 2).unwrap().as_deref(), Some("__cg/b.qnt"));
        assert_eq!(counted.number(Class::Cg, "b.png"), Some(2));
        assert_eq!(counted.number(Class::Cg, "c"), None);
    }
}
