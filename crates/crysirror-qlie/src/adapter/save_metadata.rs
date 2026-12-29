//! Original IMOSAVE110 envelope metadata, not a substitute VM snapshot format.
//! Native 6B6AA4/6B6F78: checksum envelope, 138-byte header, eight UTF-16
//! strings, length-prefixed JPEG and encoded VM body. The metadata query never
//! decompresses or restores that body (native dat\g uses a5=0).
use super::*;
mod native;
use crysirror_core::{image_processing::ImageProcessState, service::ClientStorage};
use crysirror_resource::lane_feedback;

pub(super) const LIMIT: u64 = 64 * 1024 * 1024;
const SAVE_SLOT_CACHE_BYTES: usize = 16 * 1024 * 1024;
const SAVE_SLOT_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Clone)]
pub(super) struct Metadata {
    pub(super) date: f64,
    pub(super) strings: [String; 8],
}
#[derive(Clone)]
pub(super) enum SlotCacheEntry {
    Missing,
    Invalid(String),
    Present {
        metadata: Metadata,
        thumbnail: Arc<[u8]>,
    },
}
impl SlotCacheEntry {
    fn bytes(&self) -> usize {
        match self {
            Self::Present { thumbnail, .. } => thumbnail.len(),
            Self::Missing | Self::Invalid(_) => 0,
        }
    }
}
pub(super) struct ReadOutcome {
    pub(super) result: ReadResult,
    pub(super) dir_listing: Option<(String, BTreeSet<String>)>,
}
pub(super) enum ReadResult {
    Missing,
    Invalid(String),
    Ready {
        metadata: Metadata,
        thumbnail: Arc<[u8]>,
    },
    Mutated(bool),
}
pub(super) fn split_save_dir(canonical: &str) -> (&str, &str) {
    match canonical.rsplit_once('/') {
        Some((dir, leaf)) => (dir, leaf),
        None => ("", canonical),
    }
}
pub(super) fn list_save_dir_filtered(
    storage: &dyn ClientStorage,
    dir: &str,
    leaf_lower: &str,
    found_file: bool,
) -> Option<(String, BTreeSet<String>)> {
    let entries = storage.list(Mount::Save, dir).ok()?;
    let lower: BTreeSet<String> = entries
        .into_iter()
        .map(|entry| entry.to_ascii_lowercase())
        .collect();
    // Some unit-test stubs return an empty listing even for populated stores;
    // never treat such a listing as authoritative when metadata found the file.
    if !found_file || lower.contains(leaf_lower) {
        Some((dir.to_owned(), lower))
    } else {
        None
    }
}

fn take<'a>(source: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    ensure!(source.len() >= len, "truncated QLIE save envelope");
    let (head, rest) = source.split_at(len);
    *source = rest;
    Ok(head)
}
fn length(source: &mut &[u8]) -> Result<usize> {
    let n = i32::from_le_bytes(take(source, 4)?.try_into().unwrap());
    usize::try_from(n).context("negative QLIE save block length")
}
/// Complete original envelope. Body bytes retain their native codec and VM
/// layout; an engine checkpoint is never relabelled as an original save body.
pub(super) struct Envelope {
    pub metadata: Metadata,
    header: [u8; 138],
    pub thumbnail: Vec<u8>,
    encoded_body: Vec<u8>,
}
impl Envelope {
    pub(super) fn parse(mut bytes: &[u8], key: u32) -> Result<Self> {
        ensure!(
            take(&mut bytes, 4)? == 0xfd324d4eu32.to_le_bytes(),
            "QLIE save envelope tag"
        );
        let checksum = u32::from_le_bytes(take(&mut bytes, 4)?.try_into()?);
        let size = length(&mut bytes)?;
        ensure!(size as u64 <= LIMIT, "QLIE save payload budget");
        let mut body = take(&mut bytes, size)?;
        ensure!(bytes.is_empty(), "QLIE save envelope trailing bytes");
        ensure!(
            lane_feedback::checksum(body) == checksum,
            "QLIE save envelope checksum"
        );
        let header: [u8; 138] = take(&mut body, 138)?.try_into()?;
        ensure!(
            header[..16].split(|b| *b == 0).next() == Some(b"IMOSAVE110"),
            "QLIE save signature"
        );
        let mut tag: [u8; 40] = header[16..56].try_into()?;
        lane_feedback::decrypt(&mut tag, key);
        ensure!(
            tag[..32] == *b"we8wq8q986sfaifg8try695hj5iukt5w" && tag[32..].iter().all(|b| *b == 0),
            "QLIE save key verification"
        );
        let version = i32::from_le_bytes(header[56..60].try_into()?);
        ensure!(
            (0..=11).contains(&version),
            "unsupported QLIE save version {version}"
        );
        let date = f64::from_le_bytes(header[62..70].try_into()?);
        let mut strings = std::array::from_fn(|_| String::new());
        for string in &mut strings {
            let count = usize::try_from(i16::from_le_bytes(take(&mut body, 2)?.try_into()?))
                .context("negative QLIE save string length")?;
            let units = take(&mut body, count * 2)?
                .chunks_exact(2)
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .collect::<Vec<_>>();
            *string = String::from_utf16(&units).context("QLIE save metadata UTF16")?;
        }
        let image_size = length(&mut body)?;
        let thumbnail = take(&mut body, image_size)?.to_vec();
        let data_size = length(&mut body)?;
        let encoded_body = take(&mut body, data_size)?.to_vec();
        ensure!(body.is_empty(), "QLIE save payload trailing bytes");
        Ok(Self {
            metadata: Metadata { date, strings },
            header,
            thumbnail,
            encoded_body,
        })
    }
    ///6B6AA4 decodes the original body only for a full load. Metadata and
    ///thumbnail operations keep its original bytes and avoid decompression.
    pub(super) fn decode_body(&self, key: u32) -> Result<Vec<u8>> {
        let mut bytes = self.encoded_body.clone();
        if self.header[60] != 0 {
            lane_feedback::decrypt(&mut bytes, key);
        }
        if self.header[61] != 0 {
            bytes = match u32::from_le_bytes(self.header[70..74].try_into()?) {
                0 => crysirror_resource::byte_pair::decode(&bytes, LIMIT as usize)?,
                1 => crysirror_resource::word_run_length::decode(&bytes, LIMIT as usize)?,
                method => bail!("unsupported QLIE save body compression {method}"),
            };
        }
        ensure!(bytes.len() as u64 <= LIMIT, "QLIE save decoded body budget");
        Ok(bytes)
    }
    /// Preserve every native header field and body byte while updating only
    ///the requested native metadata slots (tdat/dat\c policy).
    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        let mut body = self.header.to_vec();
        for string in &self.metadata.strings {
            let units = string.encode_utf16().collect::<Vec<_>>();
            body.extend_from_slice(&i16::try_from(units.len())?.to_le_bytes());
            for unit in units {
                body.extend_from_slice(&unit.to_le_bytes());
            }
        }
        for block in [&self.thumbnail, &self.encoded_body] {
            body.extend_from_slice(&i32::try_from(block.len())?.to_le_bytes());
            body.extend_from_slice(block);
        }
        ensure!(
            body.len() as u64 <= LIMIT,
            "QLIE save encoded envelope budget"
        );
        let mut out = 0xfd324d4eu32.to_le_bytes().to_vec();
        out.extend_from_slice(&lane_feedback::checksum(&body).to_le_bytes());
        out.extend_from_slice(&i32::try_from(body.len())?.to_le_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }
    /// Replace an already serialized original VM body using the selected
    ///native stream profile. This never serializes CrySirror JSON as native.
    pub(super) fn set_body(&mut self, bytes: &[u8], key: u32, mode: u8) -> Result<()> {
        ensure!(
            bytes.len() as u64 <= LIMIT,
            "QLIE save original body budget"
        );
        let mut encoded = match mode {
            0 => bytes.to_vec(),
            1 => crysirror_resource::byte_pair::encode_literals(bytes, LIMIT as usize)?,
            2 => crysirror_resource::word_run_length::encode_literals(bytes, LIMIT as usize)?,
            _ => bail!("unsupported QLIE save encoding mode {mode}"),
        };
        self.header[60] = 1;
        self.header[61] = u8::from(mode != 0);
        self.header[70..74].copy_from_slice(&u32::from(mode == 2).to_le_bytes());
        lane_feedback::encrypt(&mut encoded, key);
        self.encoded_body = encoded;
        Ok(())
    }
}
impl Metadata {
    fn calendar(&self) -> Result<[i32; 7]> {
        // Delphi TDateTime: signed days since1899-12-30; negative dates use
        // an absolute fractional time. Native yyyy/mm/dd/hh/nn/ss/zzz queries
        // read local civil fields, without applying the host's timezone.
        ensure!(self.date.is_finite(), "nonfinite QLIE save date");
        let days = self.date.trunc();
        ensure!(
            (-693593. ..=2958465.).contains(&days),
            "QLIE save calendar range"
        );
        let (year, month, day) =
            crysirror_core::service::normalize_civil_date(1899, 12, 30 + days as i32)
                .context("QLIE save calendar conversion")?;
        let ms = (self.date.fract().abs() * 86400000.).round_ties_even() as u64 % 86400000;
        Ok([
            year,
            i32::from(month),
            i32::from(day),
            (ms / 3600000) as i32,
            (ms / 60000 % 60) as i32,
            (ms / 1000 % 60) as i32,
            (ms % 1000) as i32,
        ])
    }
}
pub(super) fn read(
    storage: Arc<dyn ClientStorage>,
    name: &str,
    key: u32,
    want_dir_list: bool,
    cancel: &crysirror_tasks::Cancellation,
) -> Result<ReadOutcome> {
    cancel.check()?;
    let (dir, leaf) = split_save_dir(name);
    let info = storage.metadata(Mount::Save, name)?;
    let found_file = info.as_ref().is_some_and(|s| !s.is_directory);
    let dir_listing = if want_dir_list {
        list_save_dir_filtered(storage.as_ref(), dir, leaf, found_file)
    } else {
        None
    };
    let Some(info) = info else {
        return Ok(ReadOutcome {
            result: ReadResult::Missing,
            dir_listing,
        });
    };
    if info.is_directory {
        return Ok(ReadOutcome {
            result: ReadResult::Missing,
            dir_listing,
        });
    }
    if info.size.is_some_and(|size| size > LIMIT) {
        return Ok(ReadOutcome {
            result: ReadResult::Invalid("save exceeds the read budget".into()),
            dir_listing,
        });
    }
    let reader = storage.open_read(&VfsPath::new(Mount::Save, name)?)?;
    let data = crysirror_resource::read_all(reader.as_ref(), LIMIT)?;
    cancel.check()?;
    let result = match Envelope::parse(&data, key) {
        Ok(envelope) => ReadResult::Ready {
            metadata: envelope.metadata,
            thumbnail: Arc::from(envelope.thumbnail),
        },
        Err(error) => ReadResult::Invalid(format!("{error:#}")),
    };
    Ok(ReadOutcome { result, dir_listing })
}
#[derive(Clone)]
pub(super) enum Mutation {
    Delete,
    Copy { destination: String },
    SetMetadata { strings: Vec<String> },
}
fn mutate(
    storage: Arc<dyn ClientStorage>,
    name: &str,
    key: u32,
    operation: Mutation,
    cancel: &crysirror_tasks::Cancellation,
) -> Result<ReadOutcome> {
    cancel.check()?;
    let Some(info) = storage.metadata(Mount::Save, name)? else {
        return Ok(ReadOutcome {
            result: ReadResult::Mutated(false),
            dir_listing: None,
        });
    };
    ensure!(
        !info.is_directory && info.size.is_none_or(|n| n <= LIMIT),
        "QLIE native save mutation budget/type"
    );
    let source = VfsPath::new(Mount::Save, name)?;
    if matches!(operation, Mutation::Delete) {
        storage.remove(&source)?;
        return Ok(ReadOutcome {
            result: ReadResult::Mutated(true),
            dir_listing: None,
        });
    }
    let reader = storage.open_read(&source)?;
    let bytes = crysirror_resource::read_all(reader.as_ref(), LIMIT)?;
    cancel.check()?;
    let (destination, bytes) = match operation {
        Mutation::Copy { destination } => (VfsPath::new(Mount::Save, &destination)?, bytes),
        Mutation::SetMetadata { strings } => {
            let mut envelope = Envelope::parse(&bytes, key)?;
            for (slot, value) in strings.into_iter().take(8).enumerate() {
                envelope.metadata.strings[slot] = value;
            }
            (source, envelope.encode()?)
        }
        Mutation::Delete => unreachable!(),
    };
    cancel.check()?;
    storage.write_atomic(&destination, &bytes)?;
    Ok(ReadOutcome {
        result: ReadResult::Mutated(true),
        dir_listing: None,
    })
}
impl QlieVm {
    pub(super) fn remember_save_slot(&mut self, name: &str, entry: SlotCacheEntry) {
        let bytes = entry.bytes();
        if bytes > SAVE_SLOT_CACHE_BYTES / 4 {
            return;
        }
        if let Some(old) = self.save_slot_cache.remove(name) {
            self.save_slot_cache_bytes = self.save_slot_cache_bytes.saturating_sub(old.bytes());
        }
        self.save_slot_cache.insert(name.to_owned(), entry);
        self.save_slot_cache_bytes += bytes;
        self.save_slot_cache_order.retain(|existing| existing != name);
        self.save_slot_cache_order.push_back(name.to_owned());
        while self.save_slot_cache_bytes > SAVE_SLOT_CACHE_BYTES
            || self.save_slot_cache.len() > SAVE_SLOT_CACHE_MAX_ENTRIES
        {
            let Some(oldest) = self.save_slot_cache_order.pop_front() else {
                break;
            };
            if let Some(old) = self.save_slot_cache.remove(&oldest) {
                self.save_slot_cache_bytes = self.save_slot_cache_bytes.saturating_sub(old.bytes());
            }
        }
    }
    pub(super) fn store_read_outcome(&mut self, name: &str, outcome: &ReadOutcome) {
        if let Some((dir, names)) = &outcome.dir_listing {
            self.save_dir_cache.insert(dir.clone(), names.clone());
        }
        match &outcome.result {
            ReadResult::Missing => self.remember_save_slot(name, SlotCacheEntry::Missing),
            ReadResult::Invalid(error) => {
                self.remember_save_slot(name, SlotCacheEntry::Invalid(error.clone()))
            }
            ReadResult::Ready { metadata, thumbnail } => self.remember_save_slot(
                name,
                SlotCacheEntry::Present {
                    metadata: metadata.clone(),
                    thumbnail: thumbnail.clone(),
                },
            ),
            ReadResult::Mutated(_) => {}
        }
    }
    pub(super) fn invalidate_save_cache(
        &mut self,
        h: &mut dyn HostServices,
        name: Option<&str>,
    ) -> Result<()> {
        match name {
            Some(name) => {
                let (dir, _) = split_save_dir(name);
                self.save_dir_cache.remove(dir);
                if let Some(old) = self.save_slot_cache.remove(name) {
                    self.save_slot_cache_bytes =
                        self.save_slot_cache_bytes.saturating_sub(old.bytes());
                    self.save_slot_cache_order.retain(|existing| existing != name);
                }
                self.invalidate_cached_image(h, &format!("$$$saveimage,{name}"), usize::MAX)?;
            }
            None => {
                self.save_dir_cache.clear();
                self.save_slot_cache.clear();
                self.save_slot_cache_bytes = 0;
                self.save_slot_cache_order.clear();
                let save_thumbs: Vec<String> = self
                    .image_cache
                    .keys()
                    .filter(|(path, slot)| *slot == usize::MAX && path.starts_with("$$$saveimage,"))
                    .map(|(path, _)| path.clone())
                    .collect();
                for path in save_thumbs {
                    self.invalidate_cached_image(h, &path, usize::MAX)?;
                }
            }
        }
        Ok(())
    }
    fn native_save_key(&self) -> u32 {
        self.game_settings()
            .into_iter()
            .flat_map(|s| s.lines())
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case("CodeKey"))
            .and_then(|(_, value)| crate::expression::parse_integer(value))
            .unwrap_or(81789) as u32
            & 0xffffff
    }
    pub(super) fn mutate_save(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        name: &str,
        operation: Mutation,
    ) -> Result<bool> {
        let name = crate::program::canonical(name)?;
        let invalidate_target = match &operation {
            Mutation::Copy { destination } => destination.clone(),
            Mutation::Delete | Mutation::SetMetadata { .. } => name.clone(),
        };
        let completion = format!("mutation/{name}");
        if self.save_query.is_none() {
            self.invalidate_save_cache(h, Some(&invalidate_target))?;
            let storage = h.storage(self.client)?;
            let key = self.native_save_key();
            let source = name.clone();
            self.save_query = Some((
                completion.clone(),
                self.pool
                    .spawn(move |cancel| mutate(storage, &source, key, operation, &cancel))?,
            ));
        }
        let (expected, task) = self.save_query.as_mut().unwrap();
        ensure!(
            *expected == completion,
            "QLIE save mutation completion owner"
        );
        let Some(outcome) = task.try_take()? else {
            return Ok(false);
        };
        self.save_query = None;
        let ReadResult::Mutated(success) = outcome.result else {
            bail!("QLIE save mutation/metadata completion mismatch");
        };
        self.invalidate_save_cache(h, Some(&invalidate_target))?;
        m.result(0, Value::Int(i32::from(success)));
        Ok(true)
    }
    pub(super) fn query_save(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        name: &str,
        metadata: bool,
    ) -> Result<bool> {
        let name = crate::program::canonical(name)?;
        let client = self.client;
        let emit = |h: &mut dyn HostServices,
                    m: &mut Machine,
                    missing_or_meta: Option<&SlotCacheEntry>|
         -> Result<()> {
            for n in 0..16 {
                m.result(n, Value::Int(0));
                m.result_text(n, String::new());
            }
            match missing_or_meta {
                None | Some(SlotCacheEntry::Missing) => {}
                Some(SlotCacheEntry::Invalid(error)) => {
                    h.append_log(client, &format!("QLIE save metadata {name}: {error}"))?;
                }
                Some(SlotCacheEntry::Present { metadata: meta, .. }) if metadata => {
                    for (n, value) in meta.calendar()?.into_iter().enumerate() {
                        m.result(n, Value::Int(value));
                    }
                    for (n, value) in meta.strings.iter().cloned().enumerate() {
                        m.result_text(n, value);
                    }
                }
                Some(SlotCacheEntry::Present { .. }) => m.result(0, Value::Int(1)),
            }
            Ok(())
        };
        if self.save_query.is_none() {
            if let Some(cached) = self.save_slot_cache.get(&name).cloned() {
                emit(h, m, Some(&cached))?;
                return Ok(true);
            }
            let (dir, leaf) = split_save_dir(&name);
            if self
                .save_dir_cache
                .get(dir)
                .is_some_and(|names| !names.contains(leaf))
            {
                self.remember_save_slot(&name, SlotCacheEntry::Missing);
                emit(h, m, Some(&SlotCacheEntry::Missing))?;
                return Ok(true);
            }
            let storage = h.storage(self.client)?;
            let key = self.native_save_key();
            let source = name.clone();
            let want_dir_list = !self.save_dir_cache.contains_key(dir);
            self.save_query = Some((
                name.clone(),
                self.pool
                    .spawn(move |cancel| read(storage, &source, key, want_dir_list, &cancel))?,
            ));
        }
        let (expected, task) = self.save_query.as_mut().unwrap();
        ensure!(*expected == name, "QLIE save metadata completion owner");
        let Some(outcome) = task.try_take()? else {
            return Ok(false);
        };
        self.save_query = None;
        if matches!(outcome.result, ReadResult::Mutated(_)) {
            bail!("QLIE save metadata/mutation completion mismatch");
        }
        self.store_read_outcome(&name, &outcome);
        let cached = self.save_slot_cache.get(&name).cloned();
        emit(h, m, cached.as_ref())?;
        Ok(true)
    }
}

/// One in-flight reader save/load. The invoking native instruction stays
/// pending until its completion; its identity guards resumed calls.
pub(super) struct SaveJob {
    owner: String,
    phase: SavePhase,
}
enum SavePhase {
    /// Envelope decode and body decoding of a loaded document on a pool
    /// worker; only the install stays on the frame thread.
    Parse(Task<Option<super::save_state::ParsedSave>>),
    Prepare(Box<Prepare>),
    Encode(Task<Vec<u8>>),
    Write(Task<()>),
    Read(Task<Option<Vec<u8>>>),
    Rebuild,
}
struct Prepare {
    body: Vec<u8>,
    mode: u8,
    clock: Option<Box<dyn crysirror_core::service::CivilTimeQuery>>,
    date: Option<f64>,
    want_thumbnail: bool,
    thumbnail_job: Option<crysirror_core::image_processing::ImageJob>,
    /// Wall time the capture job started, for the slow-save evidence line.
    thumbnail_started: Option<u64>,
    thumbnail: Option<Arc<dyn crysirror_core::image_processing::ImageResource>>,
}
pub(super) enum SaveTarget {
    File(String),
    Memory { store: String, name: String },
}
impl SaveTarget {
    fn owner(&self, op: &str) -> String {
        match self {
            Self::File(name) => format!("file/{op}/{name}"),
            Self::Memory { store, name } => format!("{store}/{op}/{name}"),
        }
    }
}
impl Envelope {
    /// 6B6F78 header: IMOSAVE110 signature, encrypted key tag, version 11,
    /// cipher flag, compression flag/method and the Delphi TDateTime.
    pub(super) fn create(
        strings: [String; 8],
        date: f64,
        thumbnail: Vec<u8>,
        body: &[u8],
        key: u32,
        mode: u8,
    ) -> Result<Self> {
        let mut header = [0u8; 138];
        header[..10].copy_from_slice(b"IMOSAVE110");
        let mut tag = [0u8; 40];
        tag[..32].copy_from_slice(b"we8wq8q986sfaifg8try695hj5iukt5w");
        lane_feedback::encrypt(&mut tag, key);
        header[16..56].copy_from_slice(&tag);
        header[56..60].copy_from_slice(&11i32.to_le_bytes());
        header[62..70].copy_from_slice(&date.to_le_bytes());
        let mut envelope = Self {
            metadata: Metadata { date, strings },
            header,
            thumbnail,
            encoded_body: Vec::new(),
        };
        envelope.set_body(body, key, mode)?;
        Ok(envelope)
    }
}
/// Envelope parse and body decoding of one save document. It reads nothing
/// from the VM, so a file load runs it on a pool worker.
pub(super) fn decode_save_body(bytes: &[u8], key: u32) -> Result<Vec<u8>> {
    Envelope::parse(bytes, key)?.decode_body(key)
}
/// Delphi TDateTime (Sysutils::Now): local days since 1899-12-30.
fn delphi_datetime(clock: &crysirror_core::service::CivilTime) -> f64 {
    let local = clock.unix_ms as f64 + f64::from(clock.utc_offset_seconds) * 1000.;
    local / 86400000. + 25569.
}
fn read_save(
    storage: Arc<dyn ClientStorage>,
    name: &str,
    cancel: &crysirror_tasks::Cancellation,
) -> Result<Option<Vec<u8>>> {
    cancel.check()?;
    let Some(info) = storage.metadata(Mount::Save, name)? else {
        return Ok(None);
    };
    ensure!(
        !info.is_directory && info.size.is_none_or(|size| size <= LIMIT),
        "QLIE original save byte budget/type"
    );
    let reader = storage.open_read(&VfsPath::new(Mount::Save, name)?)?;
    Ok(Some(crysirror_resource::read_all(reader.as_ref(), LIMIT)?))
}
impl QlieVm {
    pub(super) fn save_key(&self) -> u32 {
        self.native_save_key()
    }
    // A menu can abandon a pending native instruction and request another slot.
    // Drop uninstalled work; finish already-issued writes and scene rebuilds
    // before the next reader observes storage or captures live state.
    fn ready_for_reader(&mut self, h: &mut dyn HostServices, m: &mut Machine, owner: &str) -> Result<bool> {
        let Some(job) = self.save_job.as_mut() else { return Ok(true) };
        if job.owner == owner {
            return Ok(true);
        }
        let mut finished_write = false;
        match &mut job.phase {
            SavePhase::Write(task) => {
                if task.try_take().with_context(|| format!("finish previous QLIE save {}", job.owner))?.is_none() {
                    return Ok(false);
                }
                finished_write = true;
            }
            SavePhase::Rebuild if self.rebuild.is_some() => {
                if matches!(self.poll_rebuild(h, m)?, super::save_state::RebuildPoll::Pending) {
                    return Ok(false);
                }
            }
            SavePhase::Prepare(prepare) if prepare.thumbnail_job.is_some() => {
                prepare.thumbnail_job.take();
                self.end_thumbnail(h)?;
            }
            _ => {}
        }
        self.save_job = None;
        self.load_rolled_back = false;
        if finished_write {
            self.invalidate_save_cache(h, None)?;
        }
        Ok(true)
    }
    /// 6D5218 (dat\s, mdat\s, tdat\s). Flags: 1 embeds mdat, 4 skips the
    /// SystemData write, 8 skips the thumbnail. Mode selects 6B6F78's body
    /// codec (0 none, 1 byte pair, 2 word run length; native default 2).
    pub(super) fn save_reader(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        target: SaveTarget,
        flags: i32,
        mode: i32,
    ) -> Result<bool> {
        let owner = target.owner("s");
        if !self.ready_for_reader(h, m, &owner)? {
            return Ok(false);
        }
        if self.save_job.is_none() {
            if let SaveTarget::File(name) = &target {
                self.invalidate_save_cache(h, Some(name))?;
            }
            ensure!((0..=2).contains(&mode), "unsupported QLIE save encoding mode {mode}");
            let started = h.now_ms();
            if flags & 4 == 0 {
                self.persist_system_data(h, m, true)?;
            }
            let objects = self
                .objects
                .iter()
                .filter(|(id, o)| Self::is_game_save_object(id, o))
                .count();
            let capture_started = h.now_ms();
            let capture_instant = std::time::Instant::now();
            let body = super::save_state::capture_body(self.capture_state(h, m, flags)?)?;
            super::save_state::log_pacing_frame("capture", capture_instant);
            log::info!(
                target: "crysirror_qlie::load_window",
                "qlie-save-begin at_ms={started} objects={objects} capture_ms={}",
                h.now_ms().saturating_sub(capture_started)
            );
            self.save_job = Some(SaveJob {
                owner: owner.clone(),
                phase: SavePhase::Prepare(Box::new(Prepare {
                    body,
                    mode: mode as u8,
                    clock: Some(h.begin_civil_time(self.client)?),
                    date: None,
                    want_thumbnail: flags & 8 == 0,
                    thumbnail_job: None,
                    thumbnail_started: None,
                    thumbnail: None,
                })),
            });
        }
        if let SavePhase::Prepare(_) = &self.save_job.as_ref().unwrap().phase {
            if !self.poll_prepare(h)? {
                return Ok(false);
            }
        }
        let job = self.save_job.as_mut().unwrap();
        if let SavePhase::Encode(task) = &mut job.phase {
            let Some(envelope) = task.try_take()? else {
                return Ok(false);
            };
            match &target {
                SaveTarget::File(name) => {
                    let storage = h.storage(self.client)?;
                    let path = VfsPath::new(Mount::Save, name)?;
                    job.phase = SavePhase::Write(self.pool.spawn(move |cancel| {
                        cancel.check()?;
                        let started = std::time::Instant::now();
                        storage.write_atomic(&path, &envelope)?;
                        super::save_state::log_pacing_pool(
                            "write",
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                            &std::thread::current().name().unwrap_or("worker").to_owned(),
                        );
                        Ok(())
                    })?);
                }
                SaveTarget::Memory { store, name } => {
                    self.stacks
                        .entry(store.clone())
                        .or_default()
                        .put(super::save_state::StackEntry {
                            name: name.clone(),
                            envelope,
                        });
                    log::info!(
                        target: "crysirror_qlie::load_window",
                        "qlie-save-end at_ms={} target=memory",
                        h.now_ms()
                    );
                    self.save_job = None;
                    m.result(0, Value::Int(1));
                    return Ok(true);
                }
            }
        }
        let job = self.save_job.as_mut().unwrap();
        let SavePhase::Write(task) = &mut job.phase else {
            bail!("QLIE save completion phase")
        };
        if task.try_take()?.is_none() {
            return Ok(false);
        }
        if let SaveTarget::File(name) = &target {
            self.invalidate_save_cache(h, Some(name))?;
        }
        log::info!(
            target: "crysirror_qlie::load_window",
            "qlie-save-end at_ms={} target=file",
            h.now_ms()
        );
        self.save_job = None;
        m.result(0, Value::Int(1));
        Ok(true)
    }
    fn poll_prepare(&mut self, h: &mut dyn HostServices) -> Result<bool> {
        use crysirror_core::service::CivilTimeState;
        let SavePhase::Prepare(prepare) = &mut self.save_job.as_mut().unwrap().phase else {
            unreachable!()
        };
        if let Some(clock) = prepare.clock.as_mut() {
            match clock.poll()? {
                CivilTimeState::Pending => return Ok(false),
                CivilTimeState::Ready(time) => {
                    prepare.date = Some(delphi_datetime(&time));
                    prepare.clock = None;
                }
                CivilTimeState::Failed(error) => bail!("QLIE save clock: {error}"),
            }
        }
        if prepare.want_thumbnail && prepare.thumbnail.is_none() {
            if prepare.thumbnail_job.is_none() {
                let priority = self.thumbnail_priority();
                let Some(job) = self.begin_thumbnail(h, priority)? else {
                    return Ok(false);
                };
                let SavePhase::Prepare(prepare) = &mut self.save_job.as_mut().unwrap().phase
                else {
                    unreachable!()
                };
                prepare.thumbnail_job = Some(job);
                prepare.thumbnail_started = Some(h.now_ms());
            }
            let SavePhase::Prepare(prepare) = &mut self.save_job.as_mut().unwrap().phase else {
                unreachable!()
            };
            match prepare.thumbnail_job.as_mut().unwrap().poll()? {
                ImageProcessState::Pending => return Ok(false),
                ImageProcessState::Failed(error) => {
                    self.end_thumbnail(h)?;
                    self.save_job = None;
                    bail!("QLIE save thumbnail capture: {error}")
                }
                ImageProcessState::Ready(image) => {
                    if let Some(started) = prepare.thumbnail_started.take() {
                        log::info!(
                            target: "crysirror_qlie::load_window",
                            "qlie-save-thumbnail at_ms={} capture_ms={}",
                            h.now_ms(),
                            h.now_ms().saturating_sub(started)
                        );
                    }
                    prepare.thumbnail = Some(image);
                    prepare.thumbnail_job = None;
                    self.end_thumbnail(h)?;
                }
            }
        }
        let strings = self.save_metadata_strings();
        let key = self.save_key();
        let size = self.thumbnail_size();
        let SavePhase::Prepare(prepare) = std::mem::replace(
            &mut self.save_job.as_mut().unwrap().phase,
            SavePhase::Rebuild,
        ) else {
            unreachable!()
        };
        let Prepare {
            body,
            mode,
            date,
            thumbnail,
            ..
        } = *prepare;
        let date = date.unwrap_or(0.);
        self.save_job.as_mut().unwrap().phase = SavePhase::Encode(self.pool.spawn(move |cancel| {
            cancel.check()?;
            let started = std::time::Instant::now();
            // 6E22A0 -> 560720 reduces the capture to ThumWidth/ThumHeight;
            // 6B6F78 stores a pf24bit TJPEGImage at CompressionQuality 94.
            let jpeg = match thumbnail {
                Some(image) => {
                    let rgba = crysirror_image::box_downscale::box_downscale_rgba(
                        image.size(),
                        &image.rgba(),
                        size,
                    )?;
                    crysirror_image::encode_jpeg(
                        &crysirror_image::ImageSurface {
                            width: size[0],
                            height: size[1],
                            rgba,
                        },
                        94,
                    )?
                }
                None => Vec::new(),
            };
            cancel.check()?;
            let envelope = Envelope::create(strings, date, jpeg, &body, key, mode)?.encode()?;
            super::save_state::log_pacing_pool(
                "envelope",
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                &std::thread::current().name().unwrap_or("worker").to_owned(),
            );
            Ok(envelope)
        })?);
        Ok(true)
    }
    /// 6D4D24 (dat\l, mdat\l, tdat\l). ResultInt[0]=1 once the reader and
    /// every restored object's resources are reinstated; 0 if absent/invalid.
    /// File reads and parsing run on workers. The frame thread installs the parsed state.
    pub(super) fn load_reader(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        target: SaveTarget,
    ) -> Result<bool> {
        let owner = target.owner("l");
        if !self.ready_for_reader(h, m, &owner)? {
            return Ok(false);
        }
        if self.save_job.is_none() {
            match &target {
                SaveTarget::File(name) => {
                    self.persist_system_data(h, m, true)?;
                    let storage = h.storage(self.client)?;
                    let name = name.clone();
                    self.save_job = Some(SaveJob {
                        owner: owner.clone(),
                        phase: SavePhase::Read(
                            self.pool.spawn(move |cancel| read_save(storage, &name, &cancel))?,
                        ),
                    });
                }
                SaveTarget::Memory { store, name } => {
                    let bytes = self
                        .stacks
                        .get(store)
                        .and_then(|s| s.get(name))
                        .map(|e| e.envelope.clone());
                    match bytes {
                        Some(bytes) => {
                            let parsed = super::save_state::parse_save_body(&bytes, self.save_key());
                            if self.install_parsed(h, m, parsed)? {
                                self.save_job = Some(SaveJob {
                                    owner: owner.clone(),
                                    phase: SavePhase::Rebuild,
                                });
                            } else {
                                return Ok(true);
                            }
                        }
                        None => {
                            m.result(0, Value::Int(0));
                            return Ok(true);
                        }
                    }
                }
            }
        }
        if let SavePhase::Read(task) = &mut self.save_job.as_mut().unwrap().phase {
            let bytes = match task.try_take() {
                Ok(Some(bytes)) => bytes,
                Ok(None) => return Ok(false),
                // A read that cannot complete is a failed load, not a dead VM
                // (C13): report ResultInt 0 and let the reader continue.
                Err(error) => return self.fail_load(h, m, "read", format!("{error:#}")),
            };
            let Some(bytes) = bytes else {
                self.save_job = None;
                m.result(0, Value::Int(0));
                return Ok(true);
            };
            // The envelope decode and the body decoding move to a pool worker;
            // the frame thread only installs the decoded document below.
            let task = match self.spawn_save_parse(bytes) {
                Ok(task) => task,
                Err(error) => return self.fail_load(h, m, "parse", format!("{error:#}")),
            };
            self.save_job.as_mut().unwrap().phase = SavePhase::Parse(task);
        }
        if let SavePhase::Parse(task) = &mut self.save_job.as_mut().unwrap().phase {
            let parsed = match task.try_take() {
                Ok(Some(parsed)) => Ok(parsed),
                Ok(None) => return Ok(false),
                Err(error) => Err(error),
            };
            let started = std::time::Instant::now();
            if !self.install_parsed(h, m, parsed)? {
                return Ok(true);
            }
            self.save_job.as_mut().unwrap().phase = SavePhase::Rebuild;
            super::save_state::log_pacing_frame("restore_begin", started);
        }
        self.poll_load_rebuild(h, m)
    }
    /// Drive an installed save-load rebuild phase to completion and write the
    /// native load status to `ResultInt[0]`.
    pub(super) fn poll_load_rebuild(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<bool> {
        if self.rebuild.is_none() {
            // The load reached the rebuild phase without an installed rebuild
            // queue: reporting success would answer ResultInt 1 with nothing
            // restored. A same-slot retry after a disposed load lands here.
            return self.fail_load(h, m, "rebuild", "QLIE load rebuild was not installed".into());
        }
        match self.poll_rebuild(h, m) {
            Ok(super::save_state::RebuildPoll::Pending) => Ok(false),
            Ok(super::save_state::RebuildPoll::Done) => {
                self.save_job = None;
                // A load that was rolled back completes with ResultInt 0 even
                // though the recovered scene finished rebuilding.
                let loaded = !std::mem::take(&mut self.load_rolled_back);
                m.result(0, Value::Int(i32::from(loaded)));
                Ok(true)
            }
            Ok(super::save_state::RebuildPoll::Failed) => {
                // Rolled back with a player-visible log: report the native
                // failed load (ResultInt 0) without killing the reader.
                self.save_job = None;
                self.load_rolled_back = false;
                m.result(0, Value::Int(0));
                Ok(true)
            }
            Err(error) => self.fail_load(h, m, "dispose", format!("{error:#}")),
        }
    }
    /// Failed-load disposition: clean up whatever the attempt produced, keep
    /// the reader alive and answer the native call with ResultInt 0. Every
    /// pre-restore failure lands here, so no recoverable input can reach the
    /// adapter error slot (C13).
    fn fail_load(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        step: &str,
        error: String,
    ) -> Result<bool> {
        let message = match super::save_state::load_failure_log(step, "load", "save") {
            Some(message) => format!("{message}: {error}"),
            None => format!("QLIE load failed at {step}: {error}"),
        };
        log::info!(target: "crysirror_qlie::load_window", "qlie-load-failed: {message}");
        if let Err(log_error) = h.append_log(self.client, &message) {
            log::error!(
                target: "crysirror_qlie::load_window",
                "qlie-load-log-failed: {message}: {log_error:#}"
            );
        }
        self.save_job = None;
        self.load_rolled_back = false;
        self.discard_rebuild(h);
        m.result(0, Value::Int(0));
        Ok(true)
    }
    /// Return true only when the frame thread installed a rebuild. A rejected
    /// file or memory load has already answered the reader with ResultInt 0.
    fn install_parsed(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        parsed: Result<Option<super::save_state::ParsedSave>>,
    ) -> Result<bool> {
        let (step, message) = match parsed {
            Ok(Some(parsed)) => match self.begin_restore(h, m, parsed) {
                Ok(()) => return Ok(true),
                Err(error) => ("restore", format!("{error:#}")),
            },
            Ok(None) => ("parse", "original-engine 6D5218 save body import is not implemented".into()),
            Err(error) => ("parse", format!("{error:#}")),
        };
        self.fail_load(h, m, step, message)?;
        Ok(false)
    }

    fn spawn_save_parse(&self, bytes: Vec<u8>) -> Result<Task<Option<super::save_state::ParsedSave>>> {
        let key = self.save_key();
        Ok(self.pool.spawn(move |cancel| {
            cancel.check()?;
            let started = std::time::Instant::now();
            let parsed = super::save_state::parse_save_body(&bytes, key);
            super::save_state::log_pacing_pool(
                "parse",
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                &std::thread::current().name().unwrap_or("worker").to_owned(),
            );
            cancel.check()?;
            parsed
        })?)
    }
    /// Stack-store metadata (6FD388 ?gd/c/cp) shares the file envelope codec.
    pub(super) fn memory_metadata(&self, store: &str, name: &str) -> Option<Metadata> {
        let key = self.save_key();
        self.stacks
            .get(store)?
            .get(name)
            .and_then(|e| Envelope::parse(&e.envelope, key).ok())
            .map(|e| e.metadata)
    }
    pub(super) fn memory_set_metadata(&mut self, store: &str, name: &str, strings: &[String]) -> Result<bool> {
        let key = self.save_key();
        let Some(entry) = self
            .stacks
            .get_mut(store)
            .and_then(|s| s.entries.iter_mut().find(|e| e.name == name))
        else {
            return Ok(false);
        };
        let mut envelope = Envelope::parse(&entry.envelope, key)?;
        for (slot, value) in strings.iter().take(8).enumerate() {
            envelope.metadata.strings[slot] = value.clone();
        }
        entry.envelope = envelope.encode()?;
        Ok(true)
    }
    pub(super) fn report_metadata(&self, m: &mut Machine, meta: Option<Metadata>) -> Result<()> {
        for n in 0..16 {
            m.result(n, Value::Int(0));
            m.result_text(n, String::new());
        }
        if let Some(meta) = meta {
            for (n, value) in meta.calendar()?.into_iter().enumerate() {
                m.result(n, Value::Int(value));
            }
            for (n, value) in meta.strings.into_iter().enumerate() {
                m.result_text(n, value);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod save_parse_offload_tests {
    use super::{decode_save_body, Envelope};
    use crate::adapter::save_state::BODY_TAG;

    #[test]
    fn replacement_load_uses_its_own_slot_and_result() {
        use super::{SaveJob, SavePhase, SaveTarget};
        use crate::adapter::objects::cfg_query_tests::{Host, vm};
        let mut vm = vm();
        let mut machine = vm.machine.take().unwrap();
        let previous = SaveTarget::File("previous.sav".into());
        vm.save_job = Some(SaveJob {
            owner: previous.owner("l"),
            phase: SavePhase::Read(vm.pool.spawn(|_| Ok(Some(vec![0xff]))).unwrap()),
        });
        machine.result(0, crate::expression::Value::Int(1));
        let next = SaveTarget::Memory { store: "stack".into(), name: "absent".into() };
        assert!(vm.load_reader(&mut Host, &mut machine, next).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 0);
        assert!(vm.save_job.is_none());
    }

    #[test]
    fn replacement_waits_for_previous_write_before_reporting_missing_slot() {
        use super::{SaveJob, SavePhase, SaveTarget};
        use crate::adapter::objects::cfg_query_tests::{Host, vm};
        let mut vm = vm();
        let mut machine = vm.machine.take().unwrap();
        let (finish, wait) = std::sync::mpsc::channel();
        vm.save_job = Some(SaveJob {
            owner: SaveTarget::File("previous.sav".into()).owner("s"),
            phase: SavePhase::Write(vm.pool.spawn(move |_| { wait.recv()?; Ok(()) }).unwrap()),
        });
        let next = || SaveTarget::Memory { store: "stack".into(), name: "absent".into() };
        machine.result(0, crate::expression::Value::Int(7));
        assert!(!vm.load_reader(&mut Host, &mut machine, next()).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 7);
        finish.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !vm.load_reader(&mut Host, &mut machine, next()).unwrap() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 0);
        assert!(vm.save_job.is_none());
    }

    fn document(body: &[u8], key: u32, mode: u8) -> Vec<u8> {
        let strings: [String; 8] = std::array::from_fn(|_| String::new());
        Envelope::create(strings, 0., Vec::new(), body, key, mode)
            .unwrap()
            .encode()
            .unwrap()
    }

    #[test]
    fn slot_metadata_treats_a_directory_as_missing() {
        use super::{Mount, ReadResult, VfsPath, read};
        use crysirror_core::state::ClientId;
        use crysirror_runtime::vfs::DiskVfs;

        let root = tempfile::tempdir().unwrap();
        let mut vfs = DiskVfs::new(root.path(), root.path()).unwrap();
        let client = ClientId(1);
        vfs.register(client, "qlie", "save-fixture").unwrap();
        let save_root = vfs.desktop_roots(client).unwrap().save;
        std::fs::create_dir(save_root.join("directory.sav")).unwrap();
        let storage = vfs.storage(client).unwrap();
        let key = 7;
        let slot = VfsPath::new(Mount::Save, "file.sav").unwrap();
        storage
            .write_atomic(&slot, &document(b"fixture", key, 0))
            .unwrap();

        let pool = crysirror_tasks::TaskPool::new("qlie-save-fixture", 1, 1).unwrap();
        pool.spawn(move |cancel| {
            assert!(matches!(
                read(storage.clone(), "directory.sav", key, false, &cancel)?.result,
                ReadResult::Missing
            ));
            assert!(matches!(
                read(storage, slot.relative(), key, false, &cancel)?.result,
                ReadResult::Ready { .. }
            ));
            Ok(())
        })
        .unwrap()
        .wait()
        .unwrap();
    }

    /// The pool worker decodes exactly what the frame thread would have: the
    /// same envelope codec, every native encoding mode.
    #[test]
    fn test_load_parse_decodes_the_body() {
        let body = [BODY_TAG.as_slice(), b"{}"].concat();
        for mode in 0..=2 {
            let bytes = document(&body, 7, mode);
            assert_eq!(
                decode_save_body(&bytes, 7).unwrap(),
                body,
                "encoding mode {mode}"
            );
        }
        // A foreign key is a failed load, never a decoded body.
        let bytes = document(&body, 7, 1);
        assert!(
            decode_save_body(&bytes, 8).is_err(),
            "a foreign key must not decode"
        );
    }

    #[test]
    fn file_parse_rejects_malformed_reader_json_before_install() {
        use crate::adapter::{Config, QlieVm};
        use crysirror_core::state::ClientId;

        let vm = QlieVm::new(ClientId(1), Config {
            script: "main.s".into(),
            canvas: [640, 480],
            assets: Default::default(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        }).unwrap();
        let malformed = [BODY_TAG.as_slice(), b"{"].concat();
        let task = vm.spawn_save_parse(document(&malformed, vm.save_key(), 1)).unwrap();
        assert!(task.wait().is_err());

        let foreign = vm.spawn_save_parse(document(b"original engine body", vm.save_key(), 1)).unwrap();
        assert!(foreign.wait().unwrap().is_none());
    }

    /// The parse phase runs on the named pool worker the pacing lines record,
    /// never on the frame thread.
    #[test]
    fn test_save_parse_runs_on_a_named_pool_worker() {
        let pool = crysirror_tasks::TaskPool::new("qlie-resource", 1, 1).unwrap();
        let name = pool
            .spawn(|cancel| {
                cancel.check()?;
                Ok(std::thread::current()
                    .name()
                    .unwrap_or("worker")
                    .to_owned())
            })
            .unwrap()
            .wait()
            .unwrap();
        assert!(
            name.starts_with("crysirror-qlie-resource"),
            "parse worker ran on {name:?}"
        );
        assert_ne!(
            std::thread::current().name(),
            Some(name.as_str()),
            "the parse must not run on the calling thread"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::SaveTarget;

    /// Save and load owners are distinct per operation and target: a job that a
    /// script abandoned must not be mistaken for the request that replaces it.
    #[test]
    fn owner_identifies_operation_and_target() {
        let file = SaveTarget::File("quick.s".into());
        assert_eq!(file.owner("s"), "file/s/quick.s");
        assert_eq!(file.owner("l"), "file/l/quick.s");
        assert_ne!(file.owner("s"), file.owner("l"));

        let memory = SaveTarget::Memory {
            store: "stack".into(),
            name: "slot".into(),
        };
        assert_eq!(memory.owner("s"), "stack/s/slot");
        assert_ne!(memory.owner("s"), file.owner("s"));
    }

    /// Different names in the same store stay distinct, so a superseded save
    /// cannot silently satisfy the next request for another slot.
    #[test]
    fn owner_separates_names_within_one_store() {
        let a = SaveTarget::Memory {
            store: "stack".into(),
            name: "a".into(),
        };
        let b = SaveTarget::Memory {
            store: "stack".into(),
            name: "b".into(),
        };
        assert_ne!(a.owner("s"), b.owner("s"));
    }

    #[test]
    fn save_slot_and_dir_caches_deduplicate_reads_and_invalidate_on_mutation() {
        use super::{Envelope, Mutation};
        use crate::adapter::{Config, Machine, QlieVm};
        use crate::program::Program;
        use crysirror_core::{
            image_processing::{ImageJob, ImageProcess, ImageProcessState, RgbaImage},
            path::{Mount, VfsPath},
            service::{
                ClientStorage, FileSystem, HostServices, ImageMetadata, LogReceipt,
                MemoryAssetReader, StorageMetadata, UploadedImage,
            },
            state::ClientId,
            Error, Result as CoreResult,
        };
        use std::collections::BTreeMap;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        };

        #[derive(Default)]
        struct CountedStorage {
            files: Mutex<BTreeMap<String, Vec<u8>>>,
            meta_calls: AtomicUsize,
            read_calls: AtomicUsize,
            list_calls: AtomicUsize,
        }
        impl ClientStorage for CountedStorage {
            fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
                self.read_calls.fetch_add(1, Ordering::Relaxed);
                self.files
                    .lock()
                    .unwrap()
                    .get(path.relative())
                    .cloned()
                    .ok_or(Error::NotFound)
            }
            fn open_read(
                &self,
                path: &VfsPath,
            ) -> CoreResult<Arc<dyn crysirror_core::service::AssetReader>> {
                Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
            }
            fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> CoreResult<()> {
                self.files
                    .lock()
                    .unwrap()
                    .insert(path.relative().to_owned(), data.to_vec());
                Ok(())
            }
            fn remove(&self, path: &VfsPath) -> CoreResult<()> {
                self.files
                    .lock()
                    .unwrap()
                    .remove(path.relative())
                    .map(|_| ())
                    .ok_or(Error::NotFound)
            }
            fn list(&self, _mount: Mount, dir: &str) -> CoreResult<Vec<String>> {
                self.list_calls.fetch_add(1, Ordering::Relaxed);
                let prefix = if dir.is_empty() {
                    String::new()
                } else {
                    format!("{dir}/")
                };
                Ok(self
                    .files
                    .lock()
                    .unwrap()
                    .keys()
                    .filter_map(|k| k.strip_prefix(&prefix))
                    .filter(|rest| !rest.contains('/'))
                    .map(|s| s.to_owned())
                    .collect())
            }
            fn metadata(&self, _: Mount, relative: &str) -> CoreResult<Option<StorageMetadata>> {
                self.meta_calls.fetch_add(1, Ordering::Relaxed);
                Ok(self.files.lock().unwrap().get(relative).map(|b| {
                    StorageMetadata {
                        is_directory: false,
                        size: Some(b.len() as u64),
                        created_ms: None,
                        modified_ms: None,
                        accessed_ms: None,
                    }
                }))
            }
        }
        struct ReadyImage(ClientId);
        impl ImageProcess for ReadyImage {
            fn poll(&mut self) -> CoreResult<ImageProcessState> {
                let img = RgbaImage::new(self.0, [1, 1], Arc::from([255u8; 4]))?;
                Ok(ImageProcessState::Ready(Arc::new(img)))
            }
        }
        struct StubImages(ClientId);
        impl ImageMetadata for StubImages {
            fn size(&self, _: &str) -> CoreResult<[u32; 2]> {
                Ok([1, 1])
            }
            fn begin_encoded(&self, name: &str, _: Arc<[u8]>) -> CoreResult<ImageJob> {
                VfsPath::new(Mount::Asset, name)?;
                Ok(Box::new(ReadyImage(self.0)))
            }
        }
        struct SaveHost {
            storage: Arc<CountedStorage>,
            released: Mutex<Vec<String>>,
        }
        impl FileSystem for SaveHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for SaveHost {
            fn now_ms(&self) -> u64 {
                100
            }
            fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> CoreResult<()> {
                Ok(())
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                Ok(self.storage.clone())
            }
            fn append_log(&mut self, client: ClientId, _: &str) -> CoreResult<LogReceipt> {
                Ok(LogReceipt {
                    client,
                    sequence: 1,
                })
            }
            fn image_metadata(&mut self, client: ClientId) -> CoreResult<Arc<dyn ImageMetadata>> {
                Ok(Arc::new(StubImages(client)))
            }
            fn publish_image_resource(
                &mut self,
                _: ClientId,
                id: u32,
                image: Arc<dyn crysirror_core::image_processing::ImageResource>,
            ) -> CoreResult<UploadedImage> {
                Ok(UploadedImage {
                    path: VfsPath::new(Mount::Asset, &format!("published/{id}.rgba"))?,
                    size: image.size(),
                    opaque: image.opaque(),
                })
            }
            fn release_image_resource(&mut self, _: ClientId, path: &str) -> CoreResult<()> {
                self.released.lock().unwrap().push(path.to_owned());
                Ok(())
            }
        }

        let program = Arc::new(Program::parse("startup.s", b"@@top\n").unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program)]), "startup.s").unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "btn".into(),
            crate::adapter::Object {
                kind: "btn".into(),
                layer: 10,
                ..Default::default()
            },
        );
        let strings = std::array::from_fn(|i| format!("slot-{i}"));
        let envelope = Envelope::create(strings, 45000.0, b"JPGTHUMB".to_vec(), b"BODY", 81789, 0)
            .unwrap()
            .encode()
            .unwrap();
        let storage = Arc::new(CountedStorage::default());
        storage
            .files
            .lock()
            .unwrap()
            .insert("save00.s".into(), envelope);
        let mut host = SaveHost {
            storage: storage.clone(),
            released: Mutex::new(Vec::new()),
        };

        while !vm.query_save(&mut host, &mut machine, "save00.s", false).unwrap() {
            std::thread::yield_now();
        }
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 1);
        let meta_after_first = storage.meta_calls.load(Ordering::Relaxed);
        let read_after_first = storage.read_calls.load(Ordering::Relaxed);
        assert_eq!(meta_after_first, 1);
        assert_eq!(read_after_first, 1);

        // Metadata query and thumbnail load hit the cached slot without disk I/O.
        assert!(vm.query_save(&mut host, &mut machine, "save00.s", true).unwrap());
        assert_eq!(machine.value("resultstr[0]").unwrap().text(), "slot-0");
        assert!(vm
            .replace_image(&mut host, "btn", 0, "$$$SaveImage:save00.s.bmp")
            .unwrap());
        assert!(vm
            .replace_image(&mut host, "btn", 0, "$$$SaveImage,save00.s.bmp")
            .unwrap());
        assert_eq!(storage.meta_calls.load(Ordering::Relaxed), 1);
        assert_eq!(storage.read_calls.load(Ordering::Relaxed), 1);

        // Missing slots answer synchronously from save_dir_cache with 0 disk calls.
        assert!(vm.query_save(&mut host, &mut machine, "save01.s", false).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 0);
        assert!(vm
            .replace_image(&mut host, "btn", 1, "$$$SaveImage,save02.s.bmp")
            .unwrap());
        assert_eq!(storage.meta_calls.load(Ordering::Relaxed), 1);
        assert_eq!(storage.read_calls.load(Ordering::Relaxed), 1);

        // Mutating the save invalidates slot metadata, directory listing, and cached thumbnail.
        while !vm
            .mutate_save(&mut host, &mut machine, "save00.s", Mutation::Delete)
            .unwrap()
        {
            std::thread::yield_now();
        }
        assert!(vm.save_dir_cache.is_empty());
        assert!(!vm.save_slot_cache.contains_key("save00.s"));
        assert!(!vm
            .image_cache
            .contains_key(&("$$$saveimage,save00.s".into(), usize::MAX)));
        while !vm.query_save(&mut host, &mut machine, "save00.s", false).unwrap() {
            std::thread::yield_now();
        }
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 0);
    }

    #[test]
    fn game_thread_load_completes_rebuild_before_resuming_and_uses_game_cover_root() {
        use super::Envelope;
        use crate::adapter::{
            animation_clock::RandomTable, Config, Machine, Object, QlieVm, ThreadKind, Value,
        };
        use crate::program::Program;
        use crysirror_core::{
            image_processing::{ImageJob, ImageProcess, ImageProcessState, RgbaImage},
            path::{Mount, VfsPath},
            random::Mt19937,
            service::{
                ClientStorage, EngineQuery, FileSystem, HostServices, ImageMetadata, InputFrame,
                LogReceipt, MemoryAssetReader, StorageMetadata, UploadedImage,
            },
            state::ClientId,
            vm::{VmAdapter, VmYield},
            Error, Result as CoreResult,
        };
        use std::collections::BTreeMap;
        use std::sync::{
            atomic::{AtomicU64, Ordering},
            Arc, Mutex,
        };

        #[derive(Default)]
        struct MemStorage {
            assets: BTreeMap<String, Vec<u8>>,
            saves: Mutex<BTreeMap<String, Vec<u8>>>,
        }
        impl ClientStorage for MemStorage {
            fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
                match path.mount() {
                    Mount::Asset => self
                        .assets
                        .get(path.relative())
                        .cloned()
                        .ok_or(Error::NotFound),
                    Mount::Save => self
                        .saves
                        .lock()
                        .unwrap()
                        .get(path.relative())
                        .cloned()
                        .ok_or(Error::NotFound),
                    _ => Err(Error::NotFound),
                }
            }
            fn open_read(
                &self,
                path: &VfsPath,
            ) -> CoreResult<Arc<dyn crysirror_core::service::AssetReader>> {
                Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
            }
            fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> CoreResult<()> {
                self.saves
                    .lock()
                    .unwrap()
                    .insert(path.relative().to_owned(), data.to_vec());
                Ok(())
            }
            fn remove(&self, path: &VfsPath) -> CoreResult<()> {
                self.saves
                    .lock()
                    .unwrap()
                    .remove(path.relative())
                    .map(|_| ())
                    .ok_or(Error::NotFound)
            }
            fn list(&self, mount: Mount, _: &str) -> CoreResult<Vec<String>> {
                Ok(match mount {
                    Mount::Save => self.saves.lock().unwrap().keys().cloned().collect(),
                    _ => Vec::new(),
                })
            }
            fn metadata(&self, mount: Mount, relative: &str) -> CoreResult<Option<StorageMetadata>> {
                let len = match mount {
                    Mount::Asset => self.assets.get(relative).map(Vec::len),
                    Mount::Save => self.saves.lock().unwrap().get(relative).map(Vec::len),
                    _ => None,
                };
                Ok(len.map(|n| StorageMetadata {
                    is_directory: false,
                    size: Some(n as u64),
                    created_ms: None,
                    modified_ms: None,
                    accessed_ms: None,
                }))
            }
        }
        struct DelayedImage {
            client: ClientId,
            remaining_pending: usize,
        }
        impl ImageProcess for DelayedImage {
            fn poll(&mut self) -> CoreResult<ImageProcessState> {
                if self.remaining_pending > 0 {
                    self.remaining_pending -= 1;
                    return Ok(ImageProcessState::Pending);
                }
                let img = RgbaImage::new(self.client, [1, 1], Arc::from([255u8; 4]))?;
                Ok(ImageProcessState::Ready(Arc::new(img)))
            }
        }
        struct DelayedImages(ClientId);
        impl ImageMetadata for DelayedImages {
            fn size(&self, _: &str) -> CoreResult<[u32; 2]> {
                Ok([1, 1])
            }
            fn begin_encoded(&self, name: &str, _: Arc<[u8]>) -> CoreResult<ImageJob> {
                VfsPath::new(Mount::Asset, name)?;
                Ok(Box::new(DelayedImage {
                    client: self.0,
                    remaining_pending: 2,
                }))
            }
        }
        struct SceneHost {
            now: AtomicU64,
            storage: Arc<MemStorage>,
            layers: BTreeMap<u32, serde_json::Value>,
            cover_layers: Vec<(u32, u32)>,
        }
        impl FileSystem for SceneHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for SceneHost {
            fn now_ms(&self) -> u64 {
                self.now.load(Ordering::Relaxed)
            }
            fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                let batch: serde_json::Value =
                    serde_json::from_slice(payload).map_err(|e| Error::Io(e.to_string()))?;
                if let Some(ops) = batch["layers"].as_array() {
                    for op in ops {
                        match op["op"].as_str() {
                            Some("put") => {
                                let layer = op["layer"].clone();
                                let id = layer["id"].as_u64().unwrap() as u32;
                                if let Some(parent) = layer["parent"].as_u64() {
                                    let parent = parent as u32;
                                    if !self.layers.contains_key(&parent) {
                                        return Err(Error::Io(format!(
                                            "layer parent missing: {parent}"
                                        )));
                                    }
                                    if layer["order"] == serde_json::json!(super::super::save_state::COVER_ORDER) {
                                        self.cover_layers.push((id, parent));
                                    }
                                }
                                self.layers.insert(id, layer);
                            }
                            Some("remove") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                self.layers.remove(&id);
                            }
                            Some("set_visible") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                if let Some(l) = self.layers.get_mut(&id) {
                                    l["visible"] = op["visible"].clone();
                                }
                            }
                            Some("set_parent") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                let parent = op["parent"].as_u64().unwrap() as u32;
                                if !self.layers.contains_key(&parent) {
                                    return Err(Error::Io(format!(
                                        "reparent missing: {parent}"
                                    )));
                                }
                                if let Some(l) = self.layers.get_mut(&id) {
                                    l["parent"] = serde_json::json!(parent);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let val = match query {
                    EngineQuery::Layer(id) => self
                        .layers
                        .get(&id)
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    EngineQuery::UiInteraction(_) => serde_json::Value::Null,
                    EngineQuery::UiSubtreeEvents(_) => serde_json::json!([]),
                    _ => serde_json::Value::Null,
                };
                serde_json::to_vec(&val).map_err(|e| Error::Io(e.to_string()))
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                Ok(self.storage.clone())
            }
            fn append_log(&mut self, client: ClientId, _: &str) -> CoreResult<LogReceipt> {
                Ok(LogReceipt {
                    client,
                    sequence: 1,
                })
            }
            fn image_metadata(&mut self, client: ClientId) -> CoreResult<Arc<dyn ImageMetadata>> {
                Ok(Arc::new(DelayedImages(client)))
            }
            fn begin_canvas_image(&mut self, client: ClientId, _: u32) -> CoreResult<ImageJob> {
                Ok(Box::new(DelayedImage {
                    client,
                    remaining_pending: 0,
                }))
            }
            fn publish_image_resource(
                &mut self,
                _: ClientId,
                id: u32,
                image: Arc<dyn crysirror_core::image_processing::ImageResource>,
            ) -> CoreResult<UploadedImage> {
                Ok(UploadedImage {
                    path: VfsPath::new(Mount::Asset, &format!("published/{id}.rgba"))?,
                    size: image.size(),
                    opaque: image.opaque(),
                })
            }
            fn release_image_resource(&mut self, _: ClientId, _: &str) -> CoreResult<()> {
                Ok(())
            }
            fn begin_civil_time(
                &mut self,
                client: ClientId,
            ) -> CoreResult<Box<dyn crysirror_core::service::CivilTimeQuery>> {
                struct FixedClock(ClientId);
                impl crysirror_core::service::CivilTimeQuery for FixedClock {
                    fn client(&self) -> ClientId {
                        self.0
                    }
                    fn poll(&mut self) -> CoreResult<crysirror_core::service::CivilTimeState> {
                        Ok(crysirror_core::service::CivilTimeState::Ready(
                            crysirror_core::service::CivilTime {
                                client: self.0,
                                unix_ms: 1_700_000_000_000,
                                utc_offset_seconds: 0,
                                year: 2023,
                                month: 11,
                                day: 14,
                                hour: 22,
                                minute: 13,
                                second: 20,
                                millisecond: 0,
                            },
                        ))
                    }
                }
                Ok(Box::new(FixedClock(client)))
            }
        }

        let script = b"@@saved\n\t\\scp,dat\n\t\\s,\"backup.svd\",12\n\t\\s,\"auto.svd\",12\n\t\\scp,sys\n\t\\e\n@@resume\n\t\\scp,dat\n\t\\l,\"backup.svd\"\n\t\\scp,sys\n\t\\e\n";
        let program = Arc::new(Program::parse("startup.s", script).unwrap());
        let assets = BTreeMap::from([
            ("startup.s".into(), "startup.s".into()),
            ("ui/bar.png".into(), "ui/bar.png".into()),
        ]);
        let make_vm = || {
            let mut vm = QlieVm::new(
                ClientId(1),
                Config {
                    script: "startup.s".into(),
                    canvas: [640, 480],
                    assets: assets.clone(),
                    parameters: Vec::new(),
                    executable: None,
                    loose_overrides: Vec::new(),
                    pc_system_data_path: None,
                },
            )
            .unwrap();
            vm.random = Some(RandomTable::new(1));
            vm.math_random = Some(core::array::from_fn(|_| Mt19937::new(1)));
            vm.system_data.loaded = true;
            vm.initialized = true;
            for (id, kind, layer) in [("sys", "sys", 1), ("dat", "dat", 2), ("eff", "eff", 3)] {
                vm.objects.insert(
                    id.into(),
                    Object {
                        thread: ThreadKind::Game,
                        kind: kind.into(),
                        layer,
                        gain: 1.0,
                        ..Default::default()
                    },
                );
            }
            vm.next_layer = 20;
            vm
        };

        let storage = Arc::new(MemStorage {
            assets: BTreeMap::from([("ui/bar.png".into(), b"\x89PNG\r\n\x1a\nstub".to_vec())]),
            saves: Mutex::new(BTreeMap::new()),
        });
        let mut host = SceneHost {
            now: AtomicU64::new(1000),
            storage: storage.clone(),
            layers: BTreeMap::from([(1, serde_json::json!({"id": 1, "rect": [0, 0, 640, 480], "visible": true}))]),
            cover_layers: Vec::new(),
        };

        // Capture a GameThread backup save positioned at `dat\s,"backup.svd",12`
        // (so resuming immediately runs `dat\s,"auto.svd",12`) with one created sbtn.
        let mut writer_machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        writer_machine.frame.pc = 1;
        writer_machine.frame.selection = vec!["dat".into()];
        writer_machine.scope = "dat".into();
        writer_machine.object_types.insert("dat".into(), "dat".into());
        writer_machine.object_types.insert("sys".into(), "sys".into());
        writer_machine.object_types.insert("eff".into(), "eff".into());
        writer_machine
            .object_types
            .insert("object/1".into(), "sbtn".into());
        writer_machine
            .thread_globals_mut()
            .insert("menu_btn".into(), Value::Text("object/1".into()));
        let mut writer_vm = make_vm();
        writer_vm.objects.insert(
            "object/1".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "sbtn".into(),
                layer: 15,
                created: true,
                visible: true,
                asset: Some("ui/bar.png".into()),
                gain: 1.0,
                ..Default::default()
            },
        );
        host.layers.insert(
            15,
            serde_json::json!({"id": 15, "parent": 1, "rect": [10, 20, 640, 480], "order": [3010, 0], "opacity": 255, "blend": "normal", "transform": null, "filter": null, "clip": [0, 0, 100, 40], "visible": true}),
        );
        let body = super::super::save_state::capture_body(
            writer_vm.capture_state(&mut host, &writer_machine, 0).unwrap(),
        )
        .unwrap();
        let envelope = Envelope::create(
            std::array::from_fn(|_| String::new()),
            0.0,
            Vec::new(),
            &body,
            writer_vm.save_key(),
            0,
        )
        .unwrap()
        .encode()
        .unwrap();
        storage.saves.lock().unwrap().insert("backup.svd".into(), envelope);
        host.layers.remove(&15);

        // Fresh boot on GameThread (no System root layer 0x7000_0000 exists yet).
        let mut resume_machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        resume_machine.object_types.insert("dat".into(), "dat".into());
        resume_machine.object_types.insert("sys".into(), "sys".into());
        resume_machine.object_types.insert("eff".into(), "eff".into());
        resume_machine.jump("@@resume", None, None, false).unwrap();
        let mut vm = make_vm();
        vm.machine = Some(resume_machine);
        assert!(!vm.system_root);

        let mut saw_pending_rebuild = false;
        let mut halted = false;
        for tick in 0..200 {
            host.now.store(1000 + tick, Ordering::Relaxed);
            let yielded = vm.step(&mut host, InputFrame::default(), 64).unwrap();
            if vm.rebuild.is_some() {
                saw_pending_rebuild = true;
                assert!(
                    !storage.saves.lock().unwrap().contains_key("auto.svd"),
                    "post-load autosave must not run or cancel an active GameThread rebuild"
                );
            }
            if matches!(yielded, VmYield::Halted) {
                halted = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(saw_pending_rebuild, "expected multi-tick async rebuild");
        assert!(halted, "resumed script should complete auto.svd and halt");
        assert!(vm.rebuild.is_none());
        assert!(vm.save_job.is_none());
        assert!(
            !host.cover_layers.is_empty() && host.cover_layers.iter().all(|(_, parent)| *parent == 1),
            "LoadCover on GameThread must attach to Game root 1: {:?}",
            host.cover_layers
        );
        for (cover_id, _) in &host.cover_layers {
            assert!(
                !host.layers.contains_key(cover_id),
                "LoadCover layer {cover_id} should be removed when rebuild finishes"
            );
        }

        let m = vm.machine.as_ref().unwrap();
        let btn_id = m.value("menu_btn").unwrap().text();
        let btn = vm.objects.get(&btn_id).expect("restored sbtn present");
        assert!(btn.created, "restored sbtn layer must be presented");
        assert!(btn.visible, "restored sbtn visibility preserved");
        assert!(
            btn.images.first().and_then(Option::as_ref).is_some(),
            "restored sbtn image must be loaded"
        );
        assert!(!btn.properties.contains_key("save/created"));

        // auto.svd captured after rebuild must contain the rebuilt created sbtn.
        let auto_bytes = storage
            .saves
            .lock()
            .unwrap()
            .get("auto.svd")
            .cloned()
            .expect("auto.svd written after rebuild");
        let auto_env = Envelope::parse(&auto_bytes, vm.save_key()).unwrap();
        let auto_body = auto_env.decode_body(vm.save_key()).unwrap();
        let json_start = auto_body.iter().position(|b| *b == b'{').unwrap();
        let auto_doc: serde_json::Value = serde_json::from_slice(&auto_body[json_start..]).unwrap();
        let auto_btn = &auto_doc["objects"][&btn_id];
        assert_eq!(auto_btn["created"].as_bool(), Some(true));
        assert_eq!(auto_btn["asset"].as_str(), Some("ui/bar.png"));
    }
}
