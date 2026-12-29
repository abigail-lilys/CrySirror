// SPDX-License-Identifier: MPL-2.0
//! Harmonia Full HD (Win64). Metadata 0x277820, container 0x279010,
//! system data 0x156df0/0x1583a0, scenario 0x17d9a0/0x102100.
//! A script position alone is insufficient to resume a suspended VM.
use crate::{
    Harmonia,
    vm::{self, Location},
};
use anyhow::{Context, Result, ensure};
use crysirror_resource::{DecodeContext, luca_lzw, read_all};
use xxhash_rust::xxh64::xxh64;
pub(crate) mod options;
mod story;
mod tasks;
pub(crate) use tasks::{NAMES as TASK_NAMES, SceneTask};
pub(crate) mod write;
pub use story::{
    ChapterIdentity, StoryAsset, StoryAudio, StoryCaption, StoryEffect, StoryFrame, StoryReturn,
    StorySummary,
};

const MAGIC: &[u8] = b"SAVEDATA\0";
const LIMIT: usize = 8 << 20;
pub(crate) const BACKLOG_LIMIT: usize = 500;
pub(crate) const PAGE_BYTES: usize = 8192;
const TITLE_VARS: [u16; 24] = [
    0, 2, 0, 1, 0, 0, 13, 0, 0, 0, 0, 10, 5, 41, 1, 32, 3, 30, 0, 0, 2000, 1000, 6000, 2000,
];

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        self.0.split_off(..n).context("truncated LUCA save")
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn word(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn u24(&mut self) -> Result<u32> {
        Ok(u32::from(self.word()?) | (u32::from(self.byte()?) << 16))
    }
    fn count(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?) as usize)
    }
    fn name(&mut self) -> Result<&'a str> {
        let n = self
            .0
            .iter()
            .position(|&v| v == 0)
            .context("unterminated LUCA name")?;
        ensure!(n > 0, "empty LUCA name");
        Ok(std::str::from_utf8(&self.take(n + 1)?[..n])?)
    }
    fn text(&mut self, limit: usize) -> Result<&'a str> {
        let n = usize::from(self.word()?);
        ensure!(n <= limit, "oversized LUCA save text");
        let bytes = self.take(n)?;
        Ok(std::str::from_utf8(
            bytes.split(|&b| b == 0).next().unwrap_or_default(),
        )?)
    }
    fn array(&mut self, expected: usize) -> Result<&'a [u8]> {
        ensure!(self.count()? == expected, "LUCA system field size");
        self.take(expected)
    }
}

/// Verify a dataNNN.info header, three localized label pairs and the local
/// timestamp. The checksum covers only the bytes after the language count.
pub fn check_info(info: &[u8]) -> Result<()> {
    SlotInfo::parse(info).map(|_| ())
}

/// Native local wall clock (no time zone or UTC conversion).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SlotTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millis: u32,
}

/// The three (title, description) pairs from dataNNN.info, in script order.
pub struct SlotInfo {
    labels: [(String, String); 3],
    pub time: SlotTime,
}

impl SlotInfo {
    pub fn localized(&self, language: crate::Language) -> (&str, &str) {
        let (title, description) = &self.labels[language as usize];
        (title, description)
    }

    // 0x1DCDB0 supplies two localized titles. 0x1791A0 falls
    // back to the English title for the unassigned third language.
    fn system(clock: crysirror_core::service::CivilTime) -> Result<Self> {
        Ok(Self {
            labels: ["システムデータ", "System Data", "System Data"]
                .map(|title| (title.to_owned(), String::new())),
            time: SlotTime {
                year: u16::try_from(clock.year)?,
                month: clock.month.into(),
                day: clock.day.into(),
                hour: clock.hour.into(),
                minute: clock.minute.into(),
                second: clock.second.into(),
                millis: clock.millisecond.into(),
            },
        })
    }

    /// Emit the fixed-capacity UTF-8 fields used by the FHD writer.
    /// New padding is zero. Existing on-disk metadata is never normalized.
    pub fn encode(&self) -> Result<Vec<u8>> {
        // 0x277760 and 0x2776F0 bind buffers of 128, 128 and 1024 bytes.
        fn field(out: &mut Vec<u8>, text: &str, width: u16) -> Result<()> {
            ensure!(
                !text.contains('\0') && text.len() <= usize::from(width),
                "invalid LUCA metadata text"
            );
            out.extend(width.to_le_bytes());
            let end = out.len() + usize::from(width);
            out.extend_from_slice(text.as_bytes());
            out.resize(end, 0);
            Ok(())
        }
        let mut out = vec![0; 8];
        out.extend(3600u32.to_le_bytes());
        out.extend(3u16.to_le_bytes());
        field(&mut out, "Harmonia", 128)?;
        for (title, description) in &self.labels {
            field(&mut out, title, 128)?;
            field(&mut out, description, 1024)?;
        }
        let t = self.time;
        for word in [t.year, t.month, t.day, t.hour, t.minute, t.second] {
            out.extend(word.to_le_bytes());
        }
        out.extend(t.millis.to_le_bytes());
        let checksum = xxh64(&out[14..], 0);
        out[..8].copy_from_slice(&checksum.to_le_bytes());
        check_info(&out)?;
        Ok(out)
    }

    pub fn parse(info: &[u8]) -> Result<Self> {
        ensure!(info.len() <= 4096, "oversized LUCA slot metadata");
        let mut r = Reader(info);
        let hash = u64::from_le_bytes(r.take(8)?.try_into()?);
        ensure!(
            r.count()? == 3600 && r.word()? == 3,
            "LUCA metadata version/languages"
        );
        ensure!(xxh64(r.0, 0) == hash, "LUCA metadata checksum");
        ensure!(r.text(128)? == "Harmonia", "different LUCA save title");
        let mut labels: [(String, String); 3] = Default::default();
        for pair in &mut labels {
            *pair = (r.text(128)?.to_owned(), r.text(1024)?.to_owned());
        }
        let (year, month, day) = (r.word()?, r.word()?, r.word()?);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            2 => 28 + u16::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => 0,
        };
        let time = SlotTime {
            year,
            month,
            day,
            hour: r.word()?,
            minute: r.word()?,
            second: r.word()?,
            millis: u32::from_le_bytes(r.take(4)?.try_into()?),
        };
        ensure!(
            year >= 1601
                && (1..=days).contains(&day)
                && time.hour < 24
                && time.minute < 60
                && time.second < 60
                && time.millis < 1000
                && r.0.is_empty(),
            "LUCA slot timestamp"
        );
        Ok(Self { labels, time })
    }
}

// FHD 0x2D4380 overrides the common 228x128 defaults. 0x1DE4A0
// captures a 24-bit DIB and 0x1DFF10/0x251D80 write RGB8 PNG.
pub const THUMBNAIL_SIZE: [u32; 2] = [368, 208];
pub const THUMBNAIL_LIMIT: usize = 368 * 208 * 3 + 1024;

/// Encode an already scaled story snapshot. The native thumbnail has no alpha.
pub fn encode_thumbnail(image: &crysirror_image::ImageSurface) -> Result<Vec<u8>> {
    ensure!(
        [image.width, image.height] == THUMBNAIL_SIZE,
        "LUCA thumbnail dimensions"
    );
    let png = crysirror_image::encode_png_channels(image, crysirror_image::PngChannels::Rgb)?;
    ensure!(
        png.len() <= THUMBNAIL_LIMIT,
        "LUCA thumbnail exceeds native buffer"
    );
    Ok(png)
}

pub fn decode_thumbnail(cx: &DecodeContext, data: &[u8]) -> Result<crysirror_image::ImageSurface> {
    ensure!(data.len() <= THUMBNAIL_LIMIT, "oversized LUCA thumbnail");
    crysirror_image::png_rows::decode_rgb8_exact(data, THUMBNAIL_SIZE, &|| cx.check_cancelled())
        .context("LUCA story thumbnail")
}

/// Validated presentation and script location, not a resumable VM snapshot.
pub struct StoryPreview {
    pub info: SlotInfo,
    pub location: Location,
    pub thumbnail: crysirror_image::ImageSurface,
    pub summary: StorySummary,
    pub assets: std::collections::BTreeSet<StoryAsset>,
    /// Native script text for slots with an empty metadata description.
    pub captions: Vec<crate::script::Dialogue>,
}
impl StoryPreview {
    pub fn parse(
        game: &Harmonia,
        cx: &DecodeContext,
        info: &[u8],
        data: &[u8],
        thumbnail: &[u8],
    ) -> Result<Self> {
        cx.check_cancelled()?;
        let info = SlotInfo::parse(info)?;
        let thumbnail = decode_thumbnail(cx, thumbnail)?;
        let story = StoryData::parse(game, cx, data)?;
        Ok(Self {
            info,
            location: story.location(),
            summary: story.summary(),
            captions: story.captions,
            assets: story.assets,
            thumbnail,
        })
    }
}

fn payload(data: &[u8]) -> Result<&[u8]> {
    ensure!(data.len() <= LIMIT, "oversized LUCA save");
    let mut r = Reader(data.strip_prefix(MAGIC).context("LUCA save signature")?);
    let hash = u64::from_le_bytes(r.take(8)?.try_into()?);
    ensure!(
        !r.0.is_empty() && xxh64(r.0, 0) == hash,
        "LUCA data checksum"
    );
    Ok(r.0)
}

fn profile(game: &Harmonia, cx: &DecodeContext) -> Result<()> {
    cx.check_cancelled()?;
    let vars = game.scripts.open(14, cx)?;
    let bytes = read_all(vars.as_ref(), 48)?;
    ensure!(
        bytes
            .iter()
            .copied()
            .eq(TITLE_VARS.into_iter().flat_map(u16::to_le_bytes)),
        "different LUCA variable layout"
    );
    Ok(())
}

/// Inspect the saved scenario position, without applying graphics, audio or
/// task state. The caller must separately check the .info and thumbnail files.
pub fn slot_location(game: &Harmonia, cx: &DecodeContext, data: &[u8]) -> Result<Location> {
    Ok(StoryData::parse(game, cx, data)?.location())
}

/// Native compressed dataNNN.dat. Preserve unidentified scene and task
/// records byte for byte in the uncompressed stream when repacking.
pub struct StoryData {
    game: Harmonia,
    captions: Vec<crate::script::Dialogue>,
    caption_pcs: Vec<usize>,
    split_wait: bool,
    bytes: Vec<u8>,
    assets: std::collections::BTreeSet<StoryAsset>,
    current: StoryFrame,
    rollback: Vec<StoryFrame>,
    backlog: Vec<StoryFrame>,
    extensions: usize,
}
impl StoryData {
    pub fn location(&self) -> Location {
        self.current.location
    }

    /// Current scenario and both newest-first history rings. The
    /// presentation extension bytes are private to individual native tasks.
    pub fn current(&self) -> &StoryFrame {
        &self.current
    }
    pub fn rollback(&self) -> &[StoryFrame] {
        &self.rollback
    }
    pub fn backlog(&self) -> &[StoryFrame] {
        &self.backlog
    }
    /// Archive references from the current record and both history rings.
    /// Private task payloads are excluded.
    pub fn assets(&self) -> &std::collections::BTreeSet<StoryAsset> {
        &self.assets
    }
    pub fn extensions(&self) -> &[u8] {
        &self.bytes[self.extensions..]
    }

    pub fn parse(game: &Harmonia, cx: &DecodeContext, data: &[u8]) -> Result<Self> {
        profile(game, cx)?;
        let bytes = luca_lzw::file(payload(data)?, LIMIT)?;
        cx.check_cancelled()?;
        story::decode(game, cx, bytes)
    }

    /// Resolve a fresh script context on the worker. This does not
    /// advance it, import system progress, replace live state, publish
    /// images or start audio. Presentation and task restore remain separate.
    pub fn prepare_scenario(&self, cx: &DecodeContext) -> Result<vm::Scenario> {
        vm::Scenario::from_frame(&self.game, cx, &self.current)
    }

    /// Rebuild the native container on a worker. Does not create a VM
    /// checkpoint or write a slot to storage.
    pub fn encode(&self, cx: &DecodeContext) -> Result<Vec<u8>> {
        let packed = luca_lzw::encode_file(&self.bytes, LIMIT - MAGIC.len() - 8, &|| {
            cx.check_cancelled()
        })?;
        let mut data = Vec::with_capacity(MAGIC.len() + 8 + packed.len());
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&xxh64(&packed, 0).to_le_bytes());
        data.extend_from_slice(&packed);
        cx.check_cancelled()?;
        Ok(data)
    }
}

#[derive(Clone, Copy, Default)]
struct Bank {
    offset: usize,
    bits: usize,
}
impl Bank {
    fn locate(self, index: usize) -> Result<(usize, u8)> {
        ensure!(index < self.bits, "LUCA system flag out of bounds");
        Ok((self.offset + index / 8, 1 << (index % 8)))
    }
}

/// A validated native data000.dat. Byte offsets refer to the original file,
/// so unrelated settings, gallery bits, padding and task data survive updates.
#[derive(Clone)]
pub struct SystemData {
    bytes: Vec<u8>,
    variables: Bank,
    music: Bank,
    cg: Bank,
    gallery: crate::gallery::Gallery,
    chapters: [[Bank; 4]; 10],
}

fn read_layout(game: &Harmonia, cx: &DecodeContext) -> Result<[[usize; 4]; 10]> {
    profile(game, cx)?;
    ensure!(
        game.scripts.resolve("_arflag") == Some(12),
        "LUCA read flag table"
    );
    let table = read_all(game.scripts.open(12, cx)?.as_ref(), 160)?;
    ensure!(table.len() == 160, "LUCA read flag table size");
    let mut sizes = [[0; 4]; 10];
    for (i, (banks, row)) in sizes.iter_mut().zip(table.chunks_exact(16)).enumerate() {
        let mut ar = Reader(row);
        ensure!(
            ar.take(6)? == [16, 0, 0x1f, 1, 0, 0] && usize::from(ar.word()?) == i + 1,
            "LUCA read flag record"
        );
        for bits in banks {
            *bits = usize::from(ar.word()?);
            ensure!(*bits <= 16384, "LUCA read flag bank size");
        }
    }
    Ok(sizes)
}

impl SystemData {
    // Initialize only the FHD layout (0x156850 and 0x156DF0). The host
    // has no native tasks to serialize. 0x15BC60 accepts an empty list.
    fn fresh(game: &Harmonia, cx: &DecodeContext) -> Result<Self> {
        fn zeros(out: &mut Vec<u8>, n: usize) {
            out.extend((n as u32).to_le_bytes());
            out.resize(out.len() + n, 0);
        }
        let layout = read_layout(game, cx)?;
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0; 8]);
        for n in [0, 2, 0, 0, 0, 250, 125] {
            zeros(&mut bytes, n);
        }
        bytes.extend((layout.len() as u16).to_le_bytes());
        for (i, banks) in layout.iter().enumerate() {
            let name = &game.scripts.entries()[i].path;
            ensure!(
                !name.is_empty() && !name.contains('\0') && name.len() <= 4096,
                "LUCA system script name"
            );
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
            for bits in banks {
                zeros(&mut bytes, bits.div_ceil(8));
            }
        }
        zeros(&mut bytes, 6000);
        bytes.resize(bytes.len() + 6000, 0);
        // 0x2D6660 initializes only element zero of each UTF-16 array.
        // The writer visits the second array first for each language.
        bytes.push(3);
        for name in ["monia", "Har", "", "", "", ""] {
            bytes.push((name.encode_utf16().count() * 2) as u8);
            bytes.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        }
        zeros(&mut bytes, 250);
        bytes.extend([0; 8]);
        seal_system(&mut bytes);
        Self::from_layout(game, cx, bytes, layout)
    }

    /// Check the installed script names and _arflag dimensions before allowing
    /// any changes. Never infer the save layout from its filename.
    pub fn parse(game: &Harmonia, cx: &DecodeContext, bytes: Vec<u8>) -> Result<Self> {
        Self::from_layout(game, cx, bytes, read_layout(game, cx)?)
    }

    fn from_layout(
        game: &Harmonia,
        cx: &DecodeContext,
        bytes: Vec<u8>,
        layout: [[usize; 4]; 10],
    ) -> Result<Self> {
        let mut r = Reader(payload(&bytes)?);
        r.array(0)?;
        let variables = Bank {
            offset: bytes.len() - r.0.len() + 4,
            bits: 13,
        };
        for n in [2, 0, 0, 0] {
            r.array(n)?;
        }
        let cg = Bank {
            offset: bytes.len() - r.0.len() + 4,
            bits: 2000,
        };
        r.array(250)?;
        let music = Bank {
            offset: bytes.len() - r.0.len() + 4,
            bits: 1000,
        };
        r.array(125)?;
        let mut chapters = [[Bank::default(); 4]; 10];
        ensure!(
            usize::from(r.word()?) == chapters.len(),
            "LUCA read flag chapter count"
        );
        for (i, (banks, sizes)) in chapters.iter_mut().zip(layout).enumerate() {
            ensure!(
                r.name()? == game.scripts.entries()[i].path,
                "LUCA read flag script mismatch"
            );
            for (bank, bits) in banks.iter_mut().zip(sizes) {
                bank.bits = bits;
                bank.offset = bytes.len() - r.0.len() + 4;
                r.array(bank.bits.div_ceil(8))?;
            }
        }
        r.array(6000)?;
        r.take(6000)?;
        ensure!(r.byte()? == 3, "LUCA system language count");
        for _ in 0..6 {
            let n = usize::from(r.byte()?);
            r.take(n)?;
        }
        r.array(250)?;
        loop {
            let size = r.count()?;
            if size == 0 {
                break;
            }
            r.name()?;
            r.take(size)?;
        }
        ensure!(
            r.count()? == 0 && r.0.is_empty(),
            "LUCA system task terminator"
        );
        Ok(Self {
            bytes,
            variables,
            cg,
            gallery: game.gallery(cx)?,
            music,
            chapters,
        })
    }

    fn point(&self, chapter: u32, point: u16) -> Result<(usize, u8)> {
        let banks = self
            .chapters
            .get(chapter.checked_sub(1).context("LUCA chapter zero")? as usize)
            .context("LUCA read flag chapter")?;
        banks[usize::from(point >> 14)].locate(usize::from(point & 0x3fff))
    }
    /// Native two-bit bank selector and fourteen-bit point index (0x185db0).
    pub fn is_read(&self, chapter: u32, point: u16) -> Result<bool> {
        let (byte, mask) = self.point(chapter, point)?;
        Ok(self.bytes[byte] & mask != 0)
    }
    pub fn variable(&self, id: u16) -> Result<bool> {
        let (byte, mask) = self.variables.locate(usize::from(
            id.checked_sub(12001).context("LUCA system variable")?,
        ))?;
        Ok(self.bytes[byte] & mask != 0)
    }
    /// Query an image ID via its attribute, including variations hidden from
    /// the gallery grid. Missing mappings have no flag.
    pub fn cg_unlocked(&self, id: u16) -> bool {
        self.cg_flag(id)
            .is_some_and(|(offset, mask)| self.bytes[offset] & mask != 0)
    }
    pub fn gallery(&self) -> &crate::gallery::Gallery {
        &self.gallery
    }
    /// The default variation is the first unlocked one, in gallery order.
    pub fn gallery_preview(&self, page: usize, entry: usize) -> Option<u16> {
        self.gallery
            .pages()
            .get(page)?
            .get(entry)?
            .iter()
            .copied()
            .find(|&id| self.cg_unlocked(id))
    }
    fn cg_flag(&self, id: u16) -> Option<(usize, u8)> {
        self.cg.locate(usize::from(self.gallery.flag(id)?)).ok()
    }
    pub(crate) fn set_cg(&mut self, id: u16, enabled: bool) {
        if let Some((byte, mask)) = self.cg_flag(id) {
            self.bytes[byte] = (self.bytes[byte] & !mask) | if enabled { mask } else { 0 };
        }
    }
    // 0x156D90 ignores numbers outside the native music bitmap.
    pub(crate) fn set_music(&mut self, id: u32, enabled: bool) {
        if let Some(index) = id.checked_sub(100001)
            && let Ok((byte, mask)) = self.music.locate(index as usize)
        {
            self.bytes[byte] = (self.bytes[byte] & !mask) | if enabled { mask } else { 0 };
        }
    }
    pub fn music_unlocked(&self, id: u32) -> Result<bool> {
        let (byte, mask) = self
            .music
            .locate(id.checked_sub(100001).context("LUCA music ID")? as usize)?;
        Ok(self.bytes[byte] & mask != 0)
    }
}

use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use std::sync::Arc;

fn seal_system(bytes: &mut [u8]) {
    let (header, body) = bytes.split_at_mut(MAGIC.len() + 8);
    header[MAGIC.len()..].copy_from_slice(&xxh64(body, 0).to_le_bytes());
}

#[derive(Clone)]
enum Profile {
    ScriptOnly,
    Fresh,
    AwaitClock,
    Existing(Vec<u8>),
}

#[derive(Clone)]
pub(crate) struct Backing {
    storage: Arc<dyn ClientStorage>,
    profile: Profile,
    original: u64,
}

fn read(storage: &dyn ClientStorage, name: &str, limit: u64) -> Result<Vec<u8>> {
    let reader = storage.open_read(&VfsPath::new(Mount::Save, name)?)?;
    read_all(reader.as_ref(), limit)
}

// Harmonia FHD 0x1DB6D0 scans through 120, or 121 including quick save.
pub(crate) const QUICK_SLOT: u8 = 121;
const INFO: &str = "data000.info";
const DATA: &str = "data000.dat";

// Reserve every native name before publishing any payload. This is
// atomic per file only. Never remove a changed file during rollback.
fn create_files(storage: &dyn ClientStorage, entries: &[(&str, &[u8])]) -> Result<()> {
    let files = entries
        .iter()
        .map(|&(name, bytes)| Ok((name, VfsPath::new(Mount::Save, name)?, bytes)))
        .collect::<Result<Vec<_>>>()?;
    let mut reserved = 0;
    let result = (|| -> Result<()> {
        for (name, path, _) in &files {
            ensure!(
                storage.create_file_new(path)?,
                "LUCA {name} appeared during play"
            );
            reserved += 1;
        }
        for (name, path, bytes) in &files {
            ensure!(
                read(storage, name, 1)?.is_empty(),
                "LUCA {name} reservation changed"
            );
            storage.write_atomic(path, bytes)?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut incomplete = false;
        for (name, path, bytes) in files[..reserved].iter().rev() {
            match read(storage, name, bytes.len() as u64) {
                Ok(found) if found.is_empty() || found == *bytes => {
                    incomplete |= storage.remove(path).is_err()
                }
                _ => incomplete = true,
            }
        }
        if incomplete {
            return Err(err.context("LUCA save rollback incomplete"));
        }
        return Err(err);
    }
    Ok(())
}

impl Backing {
    pub(crate) fn script_only(storage: Arc<dyn ClientStorage>) -> Self {
        Self {
            storage,
            profile: Profile::ScriptOnly,
            original: 0,
        }
    }
    pub(crate) fn open(
        storage: Arc<dyn ClientStorage>,
        game: &Harmonia,
        cx: &DecodeContext,
        vm: &mut vm::Scenario,
    ) -> Result<Self> {
        // Never search the game install, user profile or Steam directories.
        let (profile, system) = if storage.metadata(Mount::Save, DATA)?.is_none()
            && storage.metadata(Mount::Save, INFO)?.is_none()
        {
            (Profile::Fresh, SystemData::fresh(game, cx)?)
        } else {
            let info = read(storage.as_ref(), INFO, 4096)?;
            check_info(&info)?;
            let bytes = read(storage.as_ref(), DATA, LIMIT as u64)?;
            (Profile::Existing(info), SystemData::parse(game, cx, bytes)?)
        };
        let original = xxh64(&system.bytes, 0);
        vm.import_system(system)?;
        Ok(Self {
            storage,
            profile,
            original,
        })
    }

    pub(crate) fn needs_time(&self) -> bool {
        matches!(self.profile, Profile::AwaitClock)
    }

    pub(crate) fn create(
        &mut self,
        vm: &vm::Scenario,
        cx: &DecodeContext,
        time: crysirror_core::service::CivilTime,
    ) -> Result<()> {
        ensure!(
            self.needs_time() && time.client == cx.client,
            "unexpected LUCA system clock"
        );
        let data = &vm
            .system
            .as_ref()
            .context("missing LUCA system profile")?
            .bytes;
        let info = SlotInfo::system(time)?.encode()?;
        cx.check_cancelled()?;
        create_files(self.storage.as_ref(), &[(DATA, data), (INFO, &info)])?;
        self.original = xxh64(data, 0);
        self.profile = Profile::Existing(info);
        Ok(())
    }

    pub(crate) fn flush(&mut self, vm: &mut vm::Scenario, cx: &DecodeContext) -> Result<()> {
        if matches!(self.profile, Profile::ScriptOnly) {
            return cx.check_cancelled();
        }
        let s = vm.system.as_mut().context("missing LUCA system profile")?;
        cx.check_cancelled()?;
        seal_system(&mut s.bytes);
        let current = xxh64(&s.bytes, 0);
        if current == self.original {
            return Ok(());
        }
        let Profile::Existing(info) = &self.profile else {
            ensure!(!self.needs_time(), "LUCA system creation already pending");
            self.profile = Profile::AwaitClock;
            return Ok(());
        };
        ensure!(
            read(self.storage.as_ref(), INFO, 4096)? == *info
                && xxh64(&read(self.storage.as_ref(), DATA, LIMIT as u64)?, 0) == self.original,
            "LUCA native system files changed during play"
        );
        cx.check_cancelled()?;
        self.storage
            .write_atomic(&VfsPath::new(Mount::Save, DATA)?, &s.bytes)?;
        self.original = current;
        Ok(())
    }
}

impl SystemData {
    // 0x187780 case 31. Positive IDs describe the _arflag layout
    // already registered at startup. Other IDs fill the aligned banks.
    pub(crate) fn arflag(&mut self, mut args: &[u8]) -> Result<()> {
        let mut next = || -> Result<i16> {
            if args.is_empty() {
                Ok(0)
            } else {
                Ok(crate::script::word(&mut args)? as i16)
            }
        };
        let id = next()?;
        if id > 0 {
            let row = self
                .chapters
                .get(id as usize - 1)
                .context("LUCA ARFLAGSET chapter")?;
            for bank in row {
                ensure!(
                    next()? as usize == bank.bits,
                    "LUCA ARFLAGSET layout mismatch"
                );
            }
            ensure!(args.is_empty(), "trailing LUCA ARFLAGSET layout");
        } else {
            let fill = if next()? == 0 { 0 } else { 255 };
            ensure!(args.is_empty(), "trailing LUCA ARFLAGSET value");
            for bank in self.chapters.iter().flatten() {
                self.bytes[bank.offset..bank.offset + bank.bits.div_ceil(8)].fill(fill);
            }
        }
        Ok(())
    }
    pub(crate) fn completed(
        &mut self,
        chapter: u32,
        point: Option<u16>,
        music: Option<u32>,
    ) -> Result<()> {
        let flag = point.map(|p| self.point(chapter, p)).transpose()?;
        let bgm = music
            .map(|id| {
                self.music
                    .locate(id.checked_sub(100001).context("LUCA music ID")? as usize)
            })
            .transpose()?;
        for (byte, mask) in [flag, bgm].into_iter().flatten() {
            self.bytes[byte] |= mask;
        }
        Ok(())
    }
    pub(crate) fn assign(&mut self, id: u16, value: i16) -> Result<()> {
        let (byte, mask) = self.variables.locate(usize::from(id - 12001))?;
        self.bytes[byte] = (self.bytes[byte] & !mask) | if value != 0 { mask } else { 0 };
        Ok(())
    }
}

/// Resolve only the names actually found in this client's save mount.
/// An incomplete set must remain distinguishable from an empty slot.
#[derive(Default, Clone)]
pub(crate) struct StoryFiles {
    files: [Option<String>; 3],
    ambiguous: bool,
}

impl StoryFiles {
    pub(crate) fn list(
        storage: &dyn ClientStorage,
        cx: &DecodeContext,
    ) -> Result<std::collections::BTreeMap<u8, Self>> {
        let mut slots = std::collections::BTreeMap::<u8, Self>::new();
        cx.check_cancelled()?;
        for name in storage.list(Mount::Save, "")? {
            cx.check_cancelled()?;
            let lower = name.to_ascii_lowercase();
            let Some((number, ext)) = lower.strip_prefix("data").and_then(|s| s.split_once('.'))
            else {
                continue;
            };
            if number.len() != 3 || !number.bytes().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let Ok(n @ 1..=254) = number.parse::<u8>() else {
                continue;
            };
            let index = match ext {
                "info" => 0,
                "dat" => 1,
                "thm" => 2,
                _ => continue,
            };
            let entry = slots.entry(n).or_default();
            if entry.files[index].replace(name).is_some() {
                entry.ambiguous = true;
            }
        }
        Ok(slots)
    }
    pub(crate) fn read(
        &self,
        storage: &dyn ClientStorage,
        cx: &DecodeContext,
    ) -> Result<SlotBytes> {
        ensure!(!self.ambiguous, "ambiguous LUCA slot");
        let [Some(info), Some(data), Some(thumb)] = &self.files else {
            anyhow::bail!("incomplete LUCA slot")
        };
        let read_part = |name: &str, max: u64| -> Result<Vec<u8>> {
            cx.check_cancelled()?;
            let reader = storage.open_read(&VfsPath::new(Mount::Save, name)?)?;
            crysirror_resource::io::read_all_checked(
                reader.as_ref(),
                max.min(cx.limits.max_entry_size),
                &|| cx.check_cancelled(),
            )
        };
        let info = read_part(info, 4096)?;
        let thumb = read_part(thumb, THUMBNAIL_LIMIT as u64)?;
        let data = read_part(data, LIMIT as u64)?;
        Ok(SlotBytes { info, data, thumb })
    }
}

pub(crate) struct SlotBytes {
    info: Vec<u8>,
    pub(crate) data: Vec<u8>,
    thumb: Vec<u8>,
}

impl SlotBytes {
    pub(crate) fn preview(&self, game: &Harmonia, cx: &DecodeContext) -> Result<StoryPreview> {
        StoryPreview::parse(game, cx, &self.info, &self.data, &self.thumb)
    }

    // Detect edits to any of the three files between preview and selection.
    pub(crate) fn revision(&self) -> [u64; 3] {
        [&self.info, &self.data, &self.thumb].map(|part| xxhash_rust::xxh64::xxh64(part, 0))
    }
}
