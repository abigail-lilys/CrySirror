// SPDX-License-Identifier: MPL-2.0
//! The project sound table, runtime audio pool (`runtime.rts` set B), and
//! project audio library (`data.dts` bulk groups 30/31).
//!
//! Native `0x406C60` resolves a `(first, reference)` handle pair for slot
//! `0` (BGM) or `1` (SE):
//!
//! * `first == 0 && reference == 0x20000`: unassigned no-op (`0x406CFC -> 0x4071A9`).
//! * `first == 0 && reference == 0x30000`: stop BGM (`0x406D0C -> 0x406D48`).
//! * `first == 0 && reference == 0x40000`: resume (`0x406D18`).
//! * `reference >> 16 == 0`: project library `project+0x510[slot]`, backed by
//!   `data.dts` bulk group `30` (BGM) and group `31` (SE), RC4-encrypted under
//!   the `system.dat` record key.
//! * `reference >> 16 == 1`: runtime pool `project+0x518[slot]`, backed by
//!   `runtime.rts` pool set B slot `0` (BGM) and slot `1` (SE).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use crysirror_core::path::{Mount, VfsPath};

use crate::archive::sdts::{self, Sdts};
use crate::archive::srts::{self, MediaKind};
use crate::crypto::{self, KeySchedule};
use crate::event::DataSection;

/// Gap: undecoded non-zero handle words or unrecognized sound-table shapes.
pub const GAP_SOUND: &str = "sound table";
const MAX_KEY: usize = 128;
const MAX_DISPLAY_BYTES: u32 = 512;
const MAX_KEY_BYTES: u32 = 64;
const MAX_RECORDS: u32 = 4096;

/// Reference word of an unassigned handle (`0x484859`: `+0x14 = 0x20000`).
pub const UNSET_REFERENCE: u32 = 0x2_0000;
/// Reference word instructing `0x406D0C` to stop the BGM channel.
pub const STOP_REFERENCE: u32 = 0x3_0000;
/// Reference word instructing `0x406D18` to resume the BGM channel.
pub const RESUME_REFERENCE: u32 = 0x4_0000;

/// `data.dts` bulk group holding original project BGM records (`project+0x510[0]`).
pub const PROJECT_MUSIC_GROUP: usize = 30;
/// `data.dts` bulk group holding original project SE records (`project+0x510[1]`).
pub const PROJECT_SOUND_GROUP: usize = 31;

/// What one sound slot plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    /// `+0x20 == 0`: BGM (`project+0x510[0]` / `project+0x518[0]`).
    Music,
    /// `+0x20 == 1`: SE (`project+0x510[1]` / `project+0x518[1]`).
    Sound,
}

impl SoundKind {
    fn tag(self) -> &'static str {
        match self {
            SoundKind::Music => "bgm",
            SoundKind::Sound => "se",
        }
    }
}

/// Where a handle's `(first, reference)` pair points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundTarget {
    /// `0x20000`: no sound (native no-op at `0x406CFC -> 0x4071A9`).
    Unassigned,
    /// `0x30000`: stop the BGM channel (`0x406D0C -> 0x406D48`).
    Stop,
    /// `0x40000`: resume the BGM channel (`0x406D18`).
    Resume,
    /// `reference >> 16 == 1`: runtime pool (`runtime.rts` set B).
    RuntimePool { id: u16 },
    /// `reference >> 16 == 0`: project library (`data.dts` groups 30/31).
    ProjectLibrary { id: u16 },
}

impl SoundTarget {
    /// Resolve one native `(first, reference)` handle pair.
    pub fn from_raw(first: u32, reference: u32) -> Result<Self> {
        if first != 0 {
            bail!(
                "srpgstudio sound: handle carries +0x18 = {first:#x}; non-zero handle words are \
                 not decoded for audio ({GAP_SOUND})"
            );
        }
        let kind = reference >> 16;
        let id = (reference & 0xFFFF) as u16;
        match (kind, id) {
            (2, 0) => Ok(SoundTarget::Unassigned),
            (3, 0) => Ok(SoundTarget::Stop),
            (4, 0) => Ok(SoundTarget::Resume),
            (0, id) => Ok(SoundTarget::ProjectLibrary { id }),
            (1, id) => Ok(SoundTarget::RuntimePool { id }),
            (kind, id) => bail!(
                "srpgstudio sound: handle reference {reference:#010x} (kind {kind}, id {id}) has \
                 no resolver branch"
            ),
        }
    }
}

/// One decoded sound-table record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRecord {
    pub id: u32,
    pub first: u32,
    pub reference: u32,
    pub kind: SoundKind,
    pub display: String,
    pub key: String,
    pub offset: usize,
}

impl SoundRecord {
    pub fn target(&self) -> Result<SoundTarget> {
        if self.first != 0 {
            bail!(
                "srpgstudio sound: record {} ({:?}) at {:#x} carries +0x18 = {:#x}; the handle's \
                 first word is not decoded ({GAP_SOUND})",
                self.id,
                self.key,
                self.offset,
                self.first
            );
        }
        SoundTarget::from_raw(self.first, self.reference).map_err(|error| {
            anyhow::anyhow!(
                "srpgstudio sound: record {} ({:?}) at {:#x}: {error:#}",
                self.id,
                self.key,
                self.offset
            )
        })
    }

    pub fn is_unassigned(&self) -> bool {
        self.first == 0 && self.reference == UNSET_REFERENCE
    }
}

/// The decoded project sound table (`project+0x448`, class `0x2BE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundTable {
    pub offset: usize,
    pub records: Vec<SoundRecord>,
}

impl SoundTable {
    pub fn record(&self, key: &str) -> Option<&SoundRecord> {
        self.records.iter().find(|record| record.key == key)
    }

    pub fn records(&self) -> &[SoundRecord] {
        &self.records
    }
}

/// Decode the project sound table from `section`.
pub fn decode(section: &DataSection) -> Result<SoundTable> {
    let bytes = section.bytes();
    let mut found: Vec<SoundTable> = Vec::new();
    let mut first_error: Option<anyhow::Error> = None;
    let mut at = 0usize;
    while at + 24 <= bytes.len() {
        let count = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        if count == 0 || count > MAX_RECORDS {
            at += 2;
            continue;
        }
        let id0 =
            u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]);
        if id0 != 0 {
            at += 2;
            continue;
        }
        // Once a plausible candidate has recorded the first structural error,
        // reject non-matching offsets without heap-allocating error strings.
        if first_error.is_some() {
            let ref0 = u32::from_le_bytes([
                bytes[at + 12],
                bytes[at + 13],
                bytes[at + 14],
                bytes[at + 15],
            ]);
            let cls0 = u32::from_le_bytes([
                bytes[at + 16],
                bytes[at + 17],
                bytes[at + 18],
                bytes[at + 19],
            ]);
            let disp_len = u32::from_le_bytes([
                bytes[at + 20],
                bytes[at + 21],
                bytes[at + 22],
                bytes[at + 23],
            ]);
            if (ref0 >> 16) > 4
                || cls0 > 1
                || disp_len < 2
                || disp_len > MAX_DISPLAY_BYTES
                || disp_len % 2 != 0
            {
                at += 2;
                continue;
            }
        }
        match decode_at(bytes, at) {
            Ok(table) => {
                if found
                    .last()
                    .is_none_or(|previous| previous.offset != table.offset)
                {
                    found.push(table);
                }
                if found.len() > 1 {
                    break;
                }
            }
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        at += 2;
    }
    match found.len() {
        1 => Ok(found.pop().expect("one candidate")),
        0 => match first_error {
            Some(error) => Err(error.context(format!(
                "srpgstudio sound: the project sound table is not decoded ({GAP_SOUND})"
            ))),
            None => bail!(
                "srpgstudio sound: no complete project sound table in the {}-byte data section; \
                 the class-0x2BE list grammar is not present ({GAP_SOUND})",
                bytes.len()
            ),
        },
        _ => {
            let offsets: Vec<String> = found
                .iter()
                .map(|table| format!("{:#x}", table.offset))
                .collect();
            bail!(
                "srpgstudio sound: {} structurally complete project sound tables at {}; the \
                 port refuses to pick one ({GAP_SOUND})",
                found.len(),
                offsets.join(", ")
            )
        }
    }
}

fn decode_at(bytes: &[u8], start: usize) -> Result<SoundTable> {
    let count = word(bytes, start, "sound table count")?;
    if count == 0 || count > MAX_RECORDS {
        bail!("srpgstudio sound: count {count} at {start:#x} is outside 1..={MAX_RECORDS}");
    }
    let mut at = start + 4;
    let mut records = Vec::with_capacity(count as usize);
    for index in 0..count {
        let record_at = at;
        let id = word(bytes, at, "sound record id")?;
        let first = word(bytes, at + 4, "sound record first word")?;
        let reference = word(bytes, at + 8, "sound record reference")?;
        let class = word(bytes, at + 12, "sound record class")?;
        at += 16;
        if id != index {
            bail!(
                "srpgstudio sound: record {index} at {record_at:#x} carries id {id}; the loader \
                 stores the record index as the id"
            );
        }
        let kind = match class {
            0 => SoundKind::Music,
            1 => SoundKind::Sound,
            other => bail!(
                "srpgstudio sound: record {index} at {record_at:#x} carries class {other}; this \
                 copy's slots are 0 (music) or 1 (SE)"
            ),
        };
        let reference_kind = reference >> 16;
        if reference_kind > 4 {
            bail!(
                "srpgstudio sound: record {index} at {record_at:#x} carries reference \
                 {reference:#010x}; the resolver has no kind {reference_kind}"
            );
        }
        let (display, next) = text(bytes, at, "sound record display name", MAX_DISPLAY_BYTES)?;
        at = next;
        let (key, next) = text(bytes, at, "sound record key", MAX_KEY_BYTES)?;
        at = next;
        let display = display.trim_end_matches('\0').to_string();
        if display.is_empty() || display.chars().any(char::is_control) {
            bail!(
                "srpgstudio sound: record {index} at {record_at:#x} display {display:?} is not a \
                 display string"
            );
        }
        let key = key.trim_end_matches('\0').to_string();
        if !sound_key(&key) {
            bail!(
                "srpgstudio sound: record {index} at {record_at:#x} key {key:?} is not an \
                 identifier"
            );
        }
        if records
            .iter()
            .any(|record: &SoundRecord| record.key == key)
        {
            bail!("srpgstudio sound: record {index} repeats key {key:?}");
        }
        records.push(SoundRecord {
            id,
            first,
            reference,
            kind,
            display,
            key,
            offset: record_at,
        });
    }
    Ok(SoundTable {
        offset: start,
        records,
    })
}

fn word(bytes: &[u8], at: usize, what: &str) -> Result<u32> {
    let Some(slice) = bytes.get(at..at + 4) else {
        bail!("srpgstudio sound: {what} at {at:#x} runs past the section");
    };
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn text(bytes: &[u8], at: usize, what: &str, limit: u32) -> Result<(String, usize)> {
    let len = word(bytes, at, what)?;
    if len % 2 != 0 || len > limit {
        bail!(
            "srpgstudio sound: {what} at {at:#x} declares {len} bytes, not a bounded UTF-16LE \
             length (limit {limit})"
        );
    }
    let start = at + 4;
    let Some(slice) = bytes.get(start..start + len as usize) else {
        bail!("srpgstudio sound: {what} at {at:#x} runs past the section");
    };
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units)
        .map_err(|_| anyhow::anyhow!("srpgstudio sound: {what} at {at:#x} is not UTF-16LE"))?;
    Ok((text, start + len as usize))
}

fn sound_key(key: &str) -> bool {
    let mut units = key.chars();
    match units.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    key.len() <= MAX_KEY && units.all(|unit| unit.is_ascii_alphanumeric() || unit == '_')
}

/// One audio division of `runtime.rts`, addressed by its record id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolDivision {
    pub record_id: u32,
    pub offset: usize,
    pub len: usize,
    pub kind: MediaKind,
}

/// The runtime pool's audio sets (`runtime.rts` set B slot 0 = BGM, slot 1 = SE).
#[derive(Debug, Clone, Default)]
pub struct SoundPool {
    music: BTreeMap<u16, PoolDivision>,
    sound: BTreeMap<u16, PoolDivision>,
}

impl SoundPool {
    /// Decode both set-B audio slots of `runtime.rts` (slot 0 = BGM, slot 1 = SE).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let pool =
            srts::parse(bytes).map_err(|error| anyhow::anyhow!("srpgstudio sound: {error:#}"))?;
        let mut music = BTreeMap::new();
        let mut sound = BTreeMap::new();
        for set in pool.pools() {
            if set.set != srts::PoolSet::B {
                continue;
            }
            let target = match set.slot {
                0 => &mut music,
                1 => &mut sound,
                _ => continue,
            };
            for record in &pool.records()[set.records.start as usize..set.records.end as usize] {
                let Some(part) = record.parts.first() else {
                    continue;
                };
                if record.parts.len() != 1 || part.kind.audio_suffix().is_none() {
                    continue;
                }
                let id = u16::try_from(record.id).map_err(|_| {
                    anyhow::anyhow!(
                        "srpgstudio sound: pool record {} id {} does not fit the reference's \
                         low word",
                        record.index,
                        record.id
                    )
                })?;
                if let Some(previous) = target.insert(
                    id,
                    PoolDivision {
                        record_id: record.id,
                        offset: part.offset as usize,
                        len: part.len as usize,
                        kind: part.kind,
                    },
                ) {
                    bail!(
                        "srpgstudio sound: runtime pool set-B slot {} id {id} names both \
                         division {:#x} and {:#x}",
                        set.slot,
                        previous.offset,
                        part.offset
                    );
                }
            }
        }
        if music.is_empty() && sound.is_empty() {
            bail!("srpgstudio sound: runtime.rts carries no set-B audio division");
        }
        Ok(Self { music, sound })
    }

    pub fn division_for(&self, kind: SoundKind, id: u16) -> Result<PoolDivision> {
        let map = self.divisions_for(kind);
        map.get(&id).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "srpgstudio sound: runtime pool {} slot has no record id {id} ({} divisions)",
                kind.tag(),
                map.len()
            )
        })
    }

    /// Look up one SE division in set B slot 1.
    pub fn division(&self, id: u16) -> Result<PoolDivision> {
        self.division_for(SoundKind::Sound, id)
    }

    pub fn divisions_for(&self, kind: SoundKind) -> &BTreeMap<u16, PoolDivision> {
        match kind {
            SoundKind::Music => &self.music,
            SoundKind::Sound => &self.sound,
        }
    }
}

/// One indexed audio record in `data.dts` bulk group 30 (BGM) or 31 (SE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectAudioRecord {
    pub record_id: u32,
    pub offset: u64,
    pub len: u32,
    pub kind: MediaKind,
}

#[derive(Clone)]
enum ProjectSource {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

/// Lazy index over `data.dts` bulk groups 30 (BGM) and 31 (SE).
///
/// Only the 16-byte leading header of each record is decrypted at boot to sniff
/// its format (`mp3`/`ogg`/`wav`); the full payload is decrypted on demand when
/// the host opens the asset for playback.
#[derive(Clone)]
pub struct ProjectAudioLibrary {
    source: ProjectSource,
    schedule: KeySchedule,
    music: BTreeMap<u16, ProjectAudioRecord>,
    sound: BTreeMap<u16, ProjectAudioRecord>,
}

impl ProjectAudioLibrary {
    pub fn decode_from_file(
        path: PathBuf,
        file: &mut File,
        header: &Sdts,
        schedule: KeySchedule,
    ) -> Result<Self> {
        let (music, sound) = index_project_groups(file, header, &schedule)?;
        Ok(Self {
            source: ProjectSource::File(path),
            schedule,
            music,
            sound,
        })
    }

    pub fn decode_from_bytes(bytes: Arc<[u8]>, schedule: KeySchedule) -> Result<Self> {
        let mut cursor = Cursor::new(bytes.as_ref());
        let header = sdts::read_header(&mut cursor)?;
        let (music, sound) = index_project_groups(&mut cursor, &header, &schedule)?;
        Ok(Self {
            source: ProjectSource::Bytes(bytes),
            schedule,
            music,
            sound,
        })
    }

    pub fn record(&self, kind: SoundKind, id: u16) -> Result<ProjectAudioRecord> {
        let map = self.records(kind);
        map.get(&id).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "srpgstudio sound: project library {} group has no record id {id} ({} records)",
                kind.tag(),
                map.len()
            )
        })
    }

    pub fn records(&self, kind: SoundKind) -> &BTreeMap<u16, ProjectAudioRecord> {
        match kind {
            SoundKind::Music => &self.music,
            SoundKind::Sound => &self.sound,
        }
    }

    /// Decrypt one indexed project audio record on demand.
    pub fn read_record(&self, record: ProjectAudioRecord) -> Result<Vec<u8>> {
        let raw = match &self.source {
            ProjectSource::File(path) => {
                let mut file = File::open(path).with_context(|| {
                    format!("srpgstudio sound: open {} read-only", path.display())
                })?;
                file.seek(SeekFrom::Start(record.offset))?;
                let mut buf = vec![0u8; record.len as usize];
                file.read_exact(&mut buf)?;
                buf
            }
            ProjectSource::Bytes(bytes) => {
                let start = record.offset as usize;
                let end = start
                    .checked_add(record.len as usize)
                    .context("srpgstudio sound: project record offset overflow")?;
                bytes
                    .get(start..end)
                    .context("srpgstudio sound: project record past container end")?
                    .to_vec()
            }
        };
        crypto::decrypt(&self.schedule, &raw)
    }
}

fn index_project_groups<R: Read + Seek>(
    reader: &mut R,
    header: &Sdts,
    schedule: &KeySchedule,
) -> Result<(
    BTreeMap<u16, ProjectAudioRecord>,
    BTreeMap<u16, ProjectAudioRecord>,
)> {
    let music = index_one_group(reader, header, PROJECT_MUSIC_GROUP, schedule)?;
    let sound = index_one_group(reader, header, PROJECT_SOUND_GROUP, schedule)?;
    Ok((music, sound))
}

fn index_one_group<R: Read + Seek>(
    reader: &mut R,
    header: &Sdts,
    group_index: usize,
    schedule: &KeySchedule,
) -> Result<BTreeMap<u16, ProjectAudioRecord>> {
    let mut map = BTreeMap::new();
    let Some(&start) = header.groups.get(group_index) else {
        return Ok(map);
    };
    let end = header
        .groups
        .get(group_index + 1)
        .copied()
        .unwrap_or(header.payload_end);
    if start >= end {
        return Ok(map);
    }
    let group = sdts::read_group(reader, start, end)
        .with_context(|| format!("srpgstudio sound: group[{group_index}]"))?;
    for record in &group.records {
        let Some(&part_len) = record.parts.first() else {
            continue;
        };
        if part_len == 0 {
            continue;
        }
        let Ok(id) = u16::try_from(record.index) else {
            continue;
        };
        let sniff_len = (part_len as usize).min(16);
        let mut head = vec![0u8; sniff_len];
        reader.seek(SeekFrom::Start(record.payload_offset))?;
        reader.read_exact(&mut head)?;
        let plain_head = crypto::decrypt(schedule, &head)?;
        let Some(kind) = MediaKind::sniff(&plain_head) else {
            continue;
        };
        if kind.audio_suffix().is_none() {
            continue;
        }
        map.insert(
            id,
            ProjectAudioRecord {
                record_id: record.index,
                offset: record.payload_offset,
                len: part_len,
                kind,
            },
        );
    }
    Ok(map)
}

/// Relative asset path inside `SoundProvider` for one resolved audio item.
pub fn relative_path_for(target: SoundTarget, kind: SoundKind, media: MediaKind) -> Result<String> {
    let ext = media.audio_suffix().ok_or_else(|| {
        anyhow::anyhow!(
            "srpgstudio sound: {} payload is not an audio format",
            media.label()
        )
    })?;
    let (source, id) = match target {
        SoundTarget::RuntimePool { id } => ("runtime", id),
        SoundTarget::ProjectLibrary { id } => ("project", id),
        other => bail!("srpgstudio sound: {other:?} has no playable asset path"),
    };
    Ok(format!("srpg-audio/{source}-{}-{id}.{ext}", kind.tag()))
}

/// The `VfsPath` one resolved audio item is published under.
pub fn asset_path_for(target: SoundTarget, kind: SoundKind, media: MediaKind) -> Result<VfsPath> {
    let relative = relative_path_for(target, kind, media)?;
    VfsPath::new(Mount::Asset, &relative)
        .map_err(|error| anyhow::anyhow!("srpgstudio sound: asset path {relative:?}: {error}"))
}

/// Client-scoped asset provider serving both `runtime.rts` set-B divisions and
/// on-demand decrypted `data.dts` group 30/31 audio records.
pub struct SoundProvider {
    runtime: Option<(Arc<[u8]>, SoundPool)>,
    project: Option<Arc<ProjectAudioLibrary>>,
}

impl SoundProvider {
    pub fn new(
        runtime: Option<(Arc<[u8]>, SoundPool)>,
        project: Option<Arc<ProjectAudioLibrary>>,
    ) -> Self {
        Self { runtime, project }
    }

    fn parse_relative(relative: &str) -> Option<(bool, SoundKind, u16)> {
        let rest = relative.strip_prefix("srpg-audio/")?;
        let (stem, _ext) = rest.rsplit_once('.')?;
        let mut parts = stem.split('-');
        let is_runtime = match parts.next()? {
            "runtime" => true,
            "project" => false,
            _ => return None,
        };
        let kind = match parts.next()? {
            "bgm" => SoundKind::Music,
            "se" => SoundKind::Sound,
            _ => return None,
        };
        let id: u16 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((is_runtime, kind, id))
    }
}

impl crysirror_core::vfs::VfsProvider for SoundProvider {
    fn kind(&self) -> &'static str {
        "srpgstudio-sound"
    }

    fn container_source(&self) -> Option<&str> {
        Some("runtime.rts+data.dts")
    }

    fn read(&self, relative: &str) -> crysirror_core::Result<Vec<u8>> {
        let (is_runtime, kind, id) =
            Self::parse_relative(relative).ok_or(crysirror_core::Error::NotFound)?;
        if is_runtime {
            let (bytes, pool) = self.runtime.as_ref().ok_or(crysirror_core::Error::NotFound)?;
            let division = pool
                .division_for(kind, id)
                .map_err(|_| crysirror_core::Error::NotFound)?;
            bytes
                .get(division.offset..division.offset + division.len)
                .map(<[u8]>::to_vec)
                .ok_or(crysirror_core::Error::NotFound)
        } else {
            let library = self.project.as_ref().ok_or(crysirror_core::Error::NotFound)?;
            let record = library
                .record(kind, id)
                .map_err(|_| crysirror_core::Error::NotFound)?;
            library
                .read_record(record)
                .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))
        }
    }

    fn list(&self) -> crysirror_core::Result<Vec<String>> {
        let mut entries = Vec::new();
        if let Some((_, pool)) = &self.runtime {
            for kind in [SoundKind::Music, SoundKind::Sound] {
                for (&id, div) in pool.divisions_for(kind) {
                    if let Ok(path) =
                        relative_path_for(SoundTarget::RuntimePool { id }, kind, div.kind)
                    {
                        entries.push(path);
                    }
                }
            }
        }
        if let Some(library) = &self.project {
            for kind in [SoundKind::Music, SoundKind::Sound] {
                for (&id, rec) in library.records(kind) {
                    if let Ok(path) =
                        relative_path_for(SoundTarget::ProjectLibrary { id }, kind, rec.kind)
                    {
                        entries.push(path);
                    }
                }
            }
        }
        Ok(entries)
    }
}
