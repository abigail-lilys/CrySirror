// SPDX-License-Identifier: MIT
//! Bishop BSA archives (`bishop/bsa`).
//!
//! Format reference: GARbro `ArcFormats/Bishop/ArcBSA.cs` at
//! `b09ee4570ccb1daf6ac56710ee8934dc0b8baeb0` (MIT, morkt 2015); see
//! `SOURCE.json`. The index sits at the tail of the file, so opening an
//! archive is three bounded reads: the 16-byte header, the entry array, and
//! the name area. Entry identity is the reconstructed path, never the data
//! offset: `define.bsa` maps `ev01_008_3anim_sc.txt`, `ev01_009_3anim_sc.txt`
//! and `ev01_011_3anim_sc.txt` to one payload.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::AssetReader,
};
use crysirror_resource::{
    Archive, ArchiveEntry, ArchiveFormat, DecodeContext, FormatRegistry, Probe, read_exact_at,
    subrange,
};
use std::{collections::BTreeMap, sync::Arc};

pub const FORMAT_ID: &str = "bishop/bsa";
/// A single name area is capped at 16 MiB; the largest observed archive
/// (`Graphics.bsa`, 869 entries) uses 13 KiB.
pub const NAMES_LIMIT: u32 = 16 << 20;
const HEADER_LEN: u64 = 16;
const V3_ENTRY_LEN: u64 = 12;
const FIXED_ENTRY_LEN: u64 = 0x28;
const FIXED_NAME_LEN: usize = 0x20;

/// One file record of a BSA index, in native units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    pub path: String,
    pub offset: u64,
    pub size: u64,
}

/// A decoded BSA index. Markers (`>`/`<`) are resolved away; only files stay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub version: u16,
    pub entries: Vec<IndexEntry>,
}

/// `bishop/bsa` archive format. All versions share the header; versions 1 and 2
/// store fixed 0x20-byte names in 0x28-byte entries, version 3 stores 12-byte
/// entries and a name area.
///
/// Evidence for version 2: `snskdl.exe` (SHA-256 `3aafb764…`) derives its
/// version 1 index class from the version 2 one, and both share the reader at
/// 0x47D330, which reads 0x28 bytes per entry (0x47D3DC). The 12-byte read
/// (0x47D80E) is in the version 3 class only.
pub struct BsaFormat;

impl BsaFormat {
    /// Read the index with bounded reads only. `names_limit` caps the name
    /// area, the one region whose length is not stored in the header.
    pub fn read_index(source: &dyn AssetReader, names_limit: u32) -> Result<Index> {
        let len = source
            .len()
            .map_err(|e| anyhow::anyhow!("BSA source length: {e}"))?;
        ensure!(
            len >= HEADER_LEN,
            "BSA header is shorter than {HEADER_LEN} bytes"
        );
        let mut header = [0u8; HEADER_LEN as usize];
        read_exact_at(source, 0, &mut header)?;
        ensure!(
            &header[..4] == b"BSAr" && &header[4..6] == b"c\0",
            "BSA signature mismatch"
        );
        let version = i16::from_le_bytes([header[8], header[9]]);
        ensure!(
            (1..=3).contains(&version),
            "unsupported BSA index version {version}"
        );
        let count = i16::from_le_bytes([header[0xA], header[0xB]]);
        ensure!(count > 0, "BSA entry count must be positive, found {count}");
        let count = count as u64;
        let index_offset = u64::from(u32::from_le_bytes([
            header[0xC],
            header[0xD],
            header[0xE],
            header[0xF],
        ]));
        let fixed_names = version < 3;
        let entry_len = if fixed_names {
            FIXED_ENTRY_LEN
        } else {
            V3_ENTRY_LEN
        };
        let index_bytes = count
            .checked_mul(entry_len)
            .context("BSA index block size overflow")?;
        ensure!(
            index_offset
                .checked_add(index_bytes)
                .is_some_and(|end| end <= len),
            "BSA index block at {index_offset} is truncated"
        );
        let mut block = vec![
            0u8;
            usize::try_from(index_bytes).context("BSA index block is too large")?
        ];
        read_exact_at(source, index_offset, &mut block)?;
        let names_base = index_offset + index_bytes;
        let mut names = Vec::new();
        if !fixed_names {
            let available = len - names_base;
            ensure!(
                available <= u64::from(names_limit),
                "BSA name area of {available} bytes exceeds the {names_limit}-byte limit"
            );
            let mut buf = vec![
                0u8;
                usize::try_from(available).context("BSA name area is too large")?
            ];
            read_exact_at(source, names_base, &mut buf)?;
            names = buf;
        }
        let mut entries = Vec::new();
        let mut directories: Vec<String> = Vec::new();
        let mut paths: BTreeMap<String, u64> = BTreeMap::new();
        for i in 0..count {
            let (name_bytes, offset, size) = if fixed_names {
                let at = usize::try_from(i * FIXED_ENTRY_LEN).context("BSA index offset")?;
                let field = block
                    .get(at..at + FIXED_NAME_LEN)
                    .context("BSA fixed name field is truncated")?;
                let end = field
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(FIXED_NAME_LEN);
                (
                    &field[..end],
                    u32::from_le_bytes(block[at + 0x20..at + 0x24].try_into()?),
                    u32::from_le_bytes(block[at + 0x24..at + 0x28].try_into()?),
                )
            } else {
                let at = usize::try_from(i * V3_ENTRY_LEN).context("BSA index offset")?;
                let name_offset = i32::from_le_bytes(
                    block
                        .get(at..at + 4)
                        .context("BSA V3 name offset is truncated")?
                        .try_into()?,
                );
                ensure!(name_offset >= 0, "BSA name offset {name_offset} is negative");
                let name_offset = name_offset as usize;
                let rest = names
                    .get(name_offset..)
                    .with_context(|| format!("BSA name offset {name_offset} is outside the {} byte name area", names.len()))?;
                let end = rest.iter().position(|&b| b == 0).with_context(|| {
                    format!("BSA name at offset {name_offset} is not NUL-terminated")
                })?;
                (
                    &rest[..end],
                    u32::from_le_bytes(block[at + 4..at + 8].try_into()?),
                    u32::from_le_bytes(block[at + 8..at + 12].try_into()?),
                )
            };
            ensure!(!name_bytes.is_empty(), "BSA entry name at record {i} is empty");
            match name_bytes[0] {
                b'>' => {
                    let name = decode_name(&name_bytes[1..], i)?;
                    ensure!(
                        !name.is_empty() && name != "." && name != ".." && !name.contains('/'),
                        "invalid BSA directory marker {name:?}"
                    );
                    directories.push(name);
                }
                b'<' => {
                    ensure!(
                        name_bytes.len() == 1,
                        "BSA directory pop marker carries a name"
                    );
                    // The reference tolerates a pop with an empty stack; the
                    // marker stream is the writer's own nesting, so a no-op is
                    // not a reason to reject an otherwise readable archive.
                    directories.pop();
                }
                _ => {
                    let name = decode_name(name_bytes, i)?;
                    let path = join_path(&directories, &name)?;
                    let offset = u64::from(offset);
                    let size = u64::from(size);
                    ensure!(
                        offset
                            .checked_add(size)
                            .is_some_and(|end| end <= len),
                        "BSA entry {path:?} extent {offset}+{size} leaves the {len}-byte source"
                    );
                    ensure!(
                        paths.insert(path.clone(), offset).is_none(),
                        "duplicate BSA entry path {path:?}"
                    );
                    entries.push(IndexEntry { path, offset, size });
                }
            }
        }
        // An index that ends inside a directory keeps that directory as the
        // prefix of the entries it holds, as the reference reader does.
        Ok(Index { version: version as u16, entries })
    }
}

fn decode_name(bytes: &[u8], record: u64) -> Result<String> {
    encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|name| name.into_owned())
        .with_context(|| format!("BSA entry name at record {record} is not CP932"))
}

fn join_path(directories: &[String], name: &str) -> Result<String> {
    let path = if directories.is_empty() {
        name.to_owned()
    } else {
        format!("{}/{}", directories.join("/"), name)
    };
    let checked = VfsPath::new(Mount::Asset, &path)
        .map_err(|e| anyhow::anyhow!("BSA entry path {path:?}: {e}"))?;
    ensure!(
        checked.relative() == path,
        "BSA entry path {path:?} is not canonical"
    );
    Ok(path)
}

/// A `.link` unit holds the target entry name as plain text. Trailing CR/LF is
/// a line ending, not part of the name.
pub fn link_target(link_bytes: &[u8]) -> Result<String> {
    let text = encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(link_bytes)
        .context("BSA link target is not CP932")?;
    let name = text.trim_end_matches(['\r', '\n']);
    ensure!(!name.is_empty(), "BSA link target is empty");
    ensure!(
        !name.contains('/') && !name.contains('\\'),
        "BSA link target {name:?} carries a path separator"
    );
    Ok(name.to_owned())
}

/// Deepest `BSS-Composition` nesting accepted; a guard against hostile input,
/// not an engine limit.
const COMPOSITION_DEPTH_LIMIT: usize = 8;

/// Layer byte ranges of a `BSS-Composition` container. Each range starts at a
/// `BSS-Graphics` header and is decoded independently by [`crate::image::decode_bsg`].
///
/// A layer may itself be a composition: the engine's picture loader calls
/// itself for every layer (`snskdl.exe` 0x492640, recursion at 0x49279B) and
/// places the child at the parent's origin, so its layers are listed in place.
pub fn composition_parts(bytes: &[u8]) -> Result<Vec<std::ops::Range<usize>>> {
    let mut parts = Vec::new();
    let end = collect_composition(bytes, 0, 0, &mut parts)?;
    ensure!(
        end == bytes.len(),
        "BSS-Composition carries {} trailing bytes after its last layer",
        bytes.len() - end
    );
    Ok(parts)
}

/// Appends the layers of the composition at `base` and returns its end.
fn collect_composition(
    bytes: &[u8],
    base: usize,
    depth: usize,
    parts: &mut Vec<std::ops::Range<usize>>,
) -> Result<usize> {
    ensure!(
        depth < COMPOSITION_DEPTH_LIMIT,
        "BSS-Composition nests deeper than {COMPOSITION_DEPTH_LIMIT} levels"
    );
    let container = &bytes[base..];
    ensure!(
        container.starts_with(crate::image::BSS_COMPOSITION_SIGNATURE),
        "BSS-Composition signature mismatch"
    );
    ensure!(container.len() >= 0x20, "BSS-Composition header is truncated");
    let count = container[0x11];
    ensure!(count > 0, "BSS-Composition layer count is zero");
    let mut at = base + 0x20;
    for layer in 0..usize::from(count) {
        if bytes[at..].starts_with(crate::image::BSS_COMPOSITION_SIGNATURE) {
            at = collect_composition(bytes, at, depth + 1, parts)
                .with_context(|| format!("BSS-Composition layer {layer}"))?;
            continue;
        }
        ensure!(
            at.checked_add(0x40).is_some_and(|end| end <= bytes.len()),
            "BSS-Composition layer {layer} header is truncated"
        );
        ensure!(
            bytes[at..].starts_with(crate::image::BSS_GRAPHICS_SIGNATURE),
            "BSS-Composition layer {layer} is not a BSS-Graphics image"
        );
        let stored_size = i32::from_le_bytes(
            bytes[at + 0x36..at + 0x3A]
                .try_into()
                .context("BSS-Composition layer size field is truncated")?,
        );
        ensure!(
            stored_size >= 0,
            "BSS-Composition layer {layer} has negative size {stored_size}"
        );
        let end = at
            .checked_add(0x40 + usize::try_from(stored_size)?)
            .context("BSS-Composition layer extent overflow")?;
        ensure!(
            end <= bytes.len(),
            "BSS-Composition layer {layer} extent {at}..{end} leaves the {}-byte container",
            bytes.len()
        );
        parts.push(at..end);
        at = end;
    }
    Ok(at)
}

/// An opened BSA archive. Entries are exposed through the shared `Archive`
/// contract as read-only subranges of the source.
pub struct BsaArchive {
    source: Arc<dyn AssetReader>,
    index: Index,
    entries: Vec<ArchiveEntry>,
    ids: BTreeMap<String, u32>,
}

impl BsaArchive {
    pub fn open(source: Arc<dyn AssetReader>, context: &DecodeContext) -> Result<Self> {
        let index = BsaFormat::read_index(source.as_ref(), NAMES_LIMIT)?;
        ensure!(
            index.entries.len() <= context.limits.max_entries,
            "BSA entry count {} exceeds the {}-entry limit",
            index.entries.len(),
            context.limits.max_entries
        );        let mut entries = Vec::with_capacity(index.entries.len());
        let mut ids = BTreeMap::new();
        for (i, entry) in index.entries.iter().enumerate() {
            let id = i as u32;
            ensure!(
                ids.insert(entry.path.clone(), id).is_none(),
                "duplicate BSA entry path {:?}",
                entry.path
            );
            entries.push(ArchiveEntry {
                id,
                path: entry.path.clone(),
                size: entry.size,
                stored_size: entry.size,
                metadata: serde_json::Value::Null,
            });
        }
        Ok(Self {
            source,
            index,
            entries,
            ids,
        })
    }

    pub fn index(&self) -> &Index {
        &self.index
    }

    pub fn entry(&self, path: &str) -> Option<&IndexEntry> {
        self.ids
            .get(path)
            .and_then(|id| self.index.entries.get(*id as usize))
    }

    /// Read one entry whole. Mounts use [`Archive::open`] instead; this is the
    /// direct path for index-sized resources such as `.link` units.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let entry = self
            .entry(path)
            .with_context(|| format!("unknown BSA entry {path:?}"))?;
        let mut bytes = vec![
            0u8;
            usize::try_from(entry.size).context("BSA entry size is too large")?
        ];
        read_exact_at(self.source.as_ref(), entry.offset, &mut bytes)?;
        Ok(bytes)
    }
}

impl Archive for BsaArchive {
    fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }

    fn resolve(&self, path: &str) -> Option<u32> {
        self.ids.get(path).copied()
    }

    fn open(&self, entry_id: u32, context: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        context.check_cancelled()?;
        let entry = self
            .entries
            .get(entry_id as usize)
            .context("unknown BSA entry id")?;
        ensure!(
            entry.size <= context.limits.max_entry_size,
            "BSA entry {:?} size {} exceeds the {}-byte limit",
            entry.path,
            entry.size,
            context.limits.max_entry_size
        );
        let index = self
            .index
            .entries
            .get(entry_id as usize)
            .context("unknown BSA index entry id")?;
        subrange(self.source.clone(), index.offset, index.size)
    }
}

impl ArchiveFormat for BsaFormat {
    fn id(&self) -> &'static str {
        FORMAT_ID
    }

    fn probe(&self, source: &dyn AssetReader) -> Result<Probe> {
        Ok(if probe_header(source)? {
            Probe::YES
        } else {
            Probe::NO
        })
    }

    fn open(
        &self,
        source: Arc<dyn AssetReader>,
        context: &DecodeContext,
    ) -> Result<Box<dyn Archive>> {
        Ok(Box::new(BsaArchive::open(source, context)?))
    }
}

fn probe_header(source: &dyn AssetReader) -> Result<bool> {
    let Ok(len) = source.len() else {
        return Ok(false);
    };
    if len < HEADER_LEN {
        return Ok(false);
    }
    let mut header = [0u8; HEADER_LEN as usize];
    if read_exact_at(source, 0, &mut header).is_err() {
        return Ok(false);
    }
    let version = i16::from_le_bytes([header[8], header[9]]);
    let count = i16::from_le_bytes([header[0xA], header[0xB]]);
    let index_offset = u64::from(u32::from_le_bytes([
        header[0xC],
        header[0xD],
        header[0xE],
        header[0xF],
    ]));
    Ok(&header[..4] == b"BSAr"
        && &header[4..6] == b"c\0"
        && (1..=3).contains(&version)
        && count > 0
        && index_offset < len)
}

/// Register the BSA format. A second registration is refused by the shared
/// registry and the error is returned unchanged.
pub fn register_formats(registry: &mut FormatRegistry) -> Result<()> {
    registry.register(Arc::new(BsaFormat))
}
