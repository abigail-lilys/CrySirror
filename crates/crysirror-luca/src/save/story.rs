// SPDX-License-Identifier: MPL-2.0
//! Harmonia Win64 scenario writer 0x17D9A0 and reader 0x1823A0.
//! Resolve offsets against the installed chapters on the worker. Nothing
//! here owns a running VM, output device, resource publication or receipt.
use super::{DecodeContext, Harmonia, Location, Reader, StoryData, read_all};
use crate::{CHAPTERS, script::Record};
use anyhow::{Context, Result, ensure};

/// Archive-local IDs needed to reconstruct a saved presentation.
/// Never treat the same numeric ID from two different banks as one asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoryAsset {
    Image(u16),
    Music(u32),
    Effect(u32),
    Voice(u16),
}

/// The two independent script identity fields from 0x19A600.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChapterIdentity {
    pub build: u32,
    pub tag: u64,
}
impl ChapterIdentity {
    pub fn read(game: &Harmonia, cx: &DecodeContext, chapter: u32) -> Result<Self> {
        ensure!(CHAPTERS.contains(&chapter), "LUCA chapter ID {chapter}");
        // 0x1EFBA0 indexes _build_time after the language count. The
        // last row belongs to the extra initialization script.
        ensure!(
            game.scripts.resolve("_build_time") == Some(11),
            "LUCA build table"
        );
        let table = read_all(&*game.scripts.open(11, cx)?, 42)?;
        let mut r = Reader(&table);
        ensure!(
            table.len() == 42 && r.word()? == 3,
            "LUCA build table layout"
        );
        r.take((chapter as usize - 1) * 4)?;
        let build = u32::from_le_bytes(r.take(4)?.try_into()?);
        let tag = game.scripts.entry_metadata(chapter)["luca_tag"]
            .as_u64()
            .context("missing LUCA script tag")?;
        Ok(Self { build, tag })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoryCaption {
    /// Absolute byte offset of the first language's string data.
    pub offset: usize,
    pub point: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StoryEffect {
    pub id: u32,
    pub mode: u8,
    pub gain: f32,
    pub secondary_mode: u8,
    pub secondary_gain: f32,
}

#[derive(Debug, PartialEq)]
pub struct StoryAudio {
    pub music: Option<u32>,
    pub mode: u8,
    pub gain: f32,
    /// Index is the native SE channel. An empty channel can precede a live one.
    pub effects: Vec<StoryEffect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct StorySummary {
    pub rollback: usize,
    pub backlog: usize,
    pub planes: usize,
    pub images: usize,
    pub captions: usize,
    pub music: Option<u32>,
    pub effects: usize,
}

impl StoryData {
    pub fn summary(&self) -> StorySummary {
        let f = &self.current;
        StorySummary {
            rollback: self.rollback.len(),
            backlog: self.backlog.len(),
            planes: f.planes.len(),
            images: f.images.len(),
            captions: f.captions.len(),
            music: f.audio.music,
            effects: f.audio.effects.iter().filter(|e| e.id != 0).count(),
        }
    }
}

/// A live entry from the eight-slot native return stack, oldest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoryReturn {
    pub location: Location,
    pub label: i16,
    pub identity: ChapterIdentity,
}

// 0x1823A0 restores the signed distance at +9448 and the marker at +9478.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct HistoryCursor {
    pub(super) distance: u16,
    pub(super) pending: u8,
}

/// One native state record. Numeric banks retain the stored bit patterns.
/// System progress (12001+) and host queries (24001+) do not live here.
pub struct StoryFrame {
    pub location: Location,
    pub identity: ChapterIdentity,
    pub point: u16,
    pub stack: Vec<StoryReturn>,
    pub captions: Vec<StoryCaption>,
    pub audio: StoryAudio,
    small: [u16; 2],
    flag: u8,
    packed: [u8; 6],
    byte: u8,
    words: [u16; 32],
    strings: [[u16; 3]; 3],
    planes: Vec<(u8, [u8; 96])>,
    images: Vec<([u8; 2], [u8; 140])>,
    pub(crate) palette: [u8; 9],
    tasks: Vec<u8>,
    message_flags: u8,
    disk_size: usize,
    pub(super) cursor: HistoryCursor,
}

impl StoryFrame {
    pub(super) fn permits_jump(&self) -> bool {
        // Older CrySirror exports left the five MESSAGE bits blank.
        (self.message_flags == 0 || self.message_flags & 1 != 0) && self.variable(26008) == Some(0)
    }

    /// Bit banks are LSB first (0x101830 and 0x102E30).
    pub fn variable(&self, id: u16) -> Option<u16> {
        Some(match id {
            1 => u16::from(self.flag & 1),
            8001..=8002 => self.small[usize::from(id - 8001)],
            26001..=26041 => {
                let n = usize::from(id - 26001);
                u16::from((self.packed[n / 8] >> (n % 8)) & 1)
            }
            28001 => u16::from(self.byte),
            30001..=30032 => self.words[usize::from(id - 30001)],
            _ => return None,
        })
    }
    pub fn string_ids(&self, id: u16) -> Option<[u16; 3]> {
        self.strings.get(usize::from(id.checked_sub(1)?)).copied()
    }
    pub fn planes(&self) -> &[(u8, [u8; 96])] {
        &self.planes
    }
    pub fn images(&self) -> &[([u8; 2], [u8; 140])] {
        &self.images
    }
    /// Native per-task flags and private payloads, preserved in stream order.
    pub fn task_bytes(&self) -> &[u8] {
        &self.tasks
    }
}

fn gain(r: &mut Reader<'_>) -> Result<f32> {
    let n = half::f16::from_bits(r.word()?).to_f32();
    ensure!(n.is_finite(), "non-finite LUCA audio gain");
    Ok(n)
}

fn audio(r: &mut Reader<'_>) -> Result<StoryAudio> {
    let id = r.word()? as i16;
    ensure!(id >= 0, "invalid LUCA music index");
    let music = (id != 0).then_some(100000 + u32::from(id as u16));
    let mode = r.byte()?;
    let volume = gain(r)?;
    let count = usize::from(r.byte()?);
    ensure!(count <= 16, "LUCA saved SE channel count");
    let mut effects = Vec::with_capacity(count);
    for _ in 0..count {
        effects.push(StoryEffect {
            id: r.u24()?,
            mode: r.byte()?,
            gain: gain(r)?,
            secondary_mode: r.byte()?,
            secondary_gain: gain(r)?,
        });
    }
    Ok(StoryAudio {
        music,
        mode,
        gain: volume,
        effects,
    })
}

fn bank<'a>(r: &mut Reader<'a>, len: u16) -> Result<&'a [u8]> {
    ensure!(r.word()? == len, "LUCA scenario variable size");
    r.take(usize::from(len))
}
fn words<const N: usize>(r: &mut Reader<'_>) -> Result<[u16; N]> {
    let mut out = [0; N];
    for word in &mut out {
        *word = r.word()?;
    }
    Ok(out)
}

fn identity(r: &mut Reader<'_>) -> Result<ChapterIdentity> {
    Ok(ChapterIdentity {
        build: u32::from_le_bytes(r.take(4)?.try_into()?),
        tag: u64::from_le_bytes(r.take(8)?.try_into()?),
    })
}

fn frame(src: &mut Reader<'_>) -> Result<StoryFrame> {
    // Size includes its own word. A short record may never borrow from
    // the next entry in the history ring.
    let size = src.word()?;
    ensure!((2..=0x7fff).contains(&size), "LUCA scenario size");
    let mut r = Reader(src.take(usize::from(size - 2))?);
    ensure!(r.byte()? == 3, "LUCA scenario version");
    bank(&mut r, 0)?;
    let small = words(&mut Reader(bank(&mut r, 4)?))?;
    for _ in 0..3 {
        bank(&mut r, 0)?;
    }
    let flag = bank(&mut r, 1)?[0];
    bank(&mut r, 0)?;
    let packed = bank(&mut r, 6)?.try_into()?;
    let byte = bank(&mut r, 1)?[0];
    let words = words(&mut Reader(bank(&mut r, 64)?))?;
    ensure!(r.word()? == 4, "LUCA scenario string count");
    let mut strings = [[0; 3]; 3];
    for row in &mut strings {
        for id in row {
            *id = r.word()?;
        }
    }
    ensure!(r.word()? == 0, "LUCA scenario dynamic strings");
    let chapter = u32::from(r.word()?);
    ensure!(CHAPTERS.contains(&chapter), "LUCA saved chapter {chapter}");
    let location = Location {
        chapter,
        pc: r.u24()? as usize,
    };
    let point = r.word()?;
    let cursor = HistoryCursor {
        distance: r.word()?,
        pending: r.byte()?,
    };
    ensure!(r.byte()? == 8, "LUCA scenario stack size");
    // Cases 17 and 22 at 0x187780 push the fallthrough PC and both
    // script identifiers. Inactive rows may contain stale return PCs.
    let mut entries = Reader(r.take(8 * 19)?);
    let depth = usize::from(r.word()?);
    ensure!(depth <= 8, "LUCA scenario stack depth");
    let mut stack = Vec::with_capacity(depth);
    for _ in 0..depth {
        let chapter = u32::from(entries.word()?);
        ensure!(CHAPTERS.contains(&chapter), "LUCA saved return chapter");
        let label = entries.word()? as i16;
        let pc = entries.u24()? as usize;
        stack.push(StoryReturn {
            location: Location { chapter, pc },
            label,
            identity: identity(&mut entries)?,
        });
    }

    // Only the disk prefixes of the 116-byte and 176-byte runtime rows
    // are serialized. The writer caps the first bank at eight active rows.
    let n = usize::from(r.byte()?);
    ensure!(n <= 8 && r.byte()? == 96, "LUCA saved plane layout");
    let mut planes = Vec::with_capacity(n);
    let mut seen = 0u32;
    for _ in 0..n {
        let index = r.byte()?;
        ensure!(
            index < 32 && seen & (1 << index) == 0,
            "LUCA saved plane index"
        );
        seen |= 1 << index;
        planes.push((index, r.take(96)?.try_into()?));
    }
    let n = usize::from(r.byte()?);
    ensure!(n <= 90 && r.byte()? == 140, "LUCA saved image layout");
    let mut images = Vec::with_capacity(n);
    let mut seen = 0u128;
    for _ in 0..n {
        let key = [r.byte()?, r.byte()?];
        ensure!(key[0] < 9 && key[1] < 10, "LUCA saved image slot");
        let bit = 1u128 << (10 * key[0] + key[1]);
        ensure!(seen & bit == 0, "duplicate LUCA saved image");
        seen |= bit;
        images.push((key, r.take(140)?.try_into()?));
    }
    let audio = audio(&mut r)?;
    // Window index, five packed booleans, message mode.
    let message_flags = r.take(3)?[1];
    let n = usize::from(r.byte()?);
    ensure!(n <= 16, "LUCA caption count");
    let mut captions = Vec::with_capacity(n);
    for _ in 0..n {
        captions.push(StoryCaption {
            offset: r.u24()? as usize,
            point: r.word()?,
        });
    }
    // Two message cursors, u16, u8, i16, build word and attribute 10.
    r.take(7)?;
    let identity = identity(&mut r)?;
    r.take(3)?;
    let selections = usize::from(r.byte()?);
    ensure!(selections <= 100, "LUCA selection count");
    r.take(selections)?;
    r.take(1 + 4)?;
    // 0x1823A0 restores the three RGB triples at VM +9592, +9596 and +9600.
    let palette = r.take(9)?.try_into()?;
    let tasks = r.0.to_vec();
    Ok(StoryFrame {
        disk_size: usize::from(size),
        cursor,
        message_flags,
        location,
        point,
        identity,
        stack,
        captions,
        audio,
        small,
        flag,
        packed,
        byte,
        words,
        strings,
        planes,
        images,
        palette,
        tasks,
    })
}

fn ring(r: &mut Reader<'_>, limit: usize, cx: &DecodeContext) -> Result<Vec<StoryFrame>> {
    let count = usize::from(r.word()?);
    ensure!(count <= limit, "LUCA history count {count} exceeds {limit}");
    // 0x1FD320 emits a dword for an empty 30-entry ring. 0x1FD5A0
    // consumes the second word only in that case.
    if limit == 30 && count == 0 {
        ensure!(r.word()? == 0, "LUCA empty rollback padding");
    }
    let mut frames = Vec::with_capacity(count);
    for i in 0..count {
        cx.check_cancelled()?;
        frames.push(frame(r).with_context(|| format!("LUCA history entry {i}"))?);
    }
    Ok(frames)
}

// Harmonia FHD has four short sequences between a voiced continuation
// and its input wait. Match actual instruction boundaries and the suffix,
// never a backwards search for similar text or a matching voice number.
fn split_wait(
    code: &[u8],
    start: &Record<'_>,
    line: &crate::script::Dialogue,
    finish: usize,
) -> Result<bool> {
    if start.opcode != 0x24
        || line.control != 5
        || line.voice == 0
        || line.text.iter().any(String::is_empty)
    {
        return Ok(false);
    }
    let mut next = start.next;
    let mut ops = [(0, 0); 3];
    let mut n = 0;
    while next < finish && n < ops.len() {
        let op = Record::at(code, next)?;
        ops[n] = (op.opcode, op.operands.len());
        n += 1;
        next = op.next;
    }
    if next != finish
        || !matches!(
            &ops[..n],
            [(0x48, 2), (0x38, 4), (0x4a, 2)]
                | [(0x3e, 3), (0x3e, 10), (0x88, 14)]
                | [(0x88, 14), (0x3e, 3), (0x3e, 10)]
                | [(0x6a, 10), (0x4a, 0)]
        )
    {
        return Ok(false);
    }
    let end = Record::at(code, finish)?;
    Ok(end.opcode == 0x24
        && end
            .dialogue()?
            .is_some_and(|row| row.empty_finish() && row.value == line.value))
}

pub(super) fn decode(game: &Harmonia, cx: &DecodeContext, bytes: Vec<u8>) -> Result<StoryData> {
    let mut r = Reader(&bytes);
    let current = frame(&mut r)?;
    let mut flags = Reader(&current.tasks);
    let tasks = usize::from(flags.word()?);
    flags.take((1 + 4 * tasks).div_ceil(8))?;
    let rollback = ring(&mut r, 30, cx)?;
    let backlog = ring(&mut r, super::BACKLOG_LIMIT, cx)?;
    let extensions = bytes.len() - r.0.len();
    let mut split = false;
    let mut captions = Vec::with_capacity(current.captions.len());
    let mut caption_pcs = Vec::with_capacity(current.captions.len());
    let mut assets = std::collections::BTreeSet::new();
    // Group by chapter, keeping only one chapter and boundary table
    // resident even for a full backlog.
    let records = || std::iter::once(&current).chain(&rollback).chain(&backlog);
    for chapter in CHAPTERS {
        if !records().any(|f| {
            f.location.chapter == chapter
                || f.stack.iter().any(|ret| ret.location.chapter == chapter)
        }) {
            continue;
        }
        cx.check_cancelled()?;
        let id = ChapterIdentity::read(game, cx, chapter)?;
        let code = game.chapter(chapter, cx)?;
        let boundaries = crate::vm::index(&code)?;
        let check = |identity: ChapterIdentity, pc: usize| -> Result<()> {
            ensure!(
                identity == id,
                "LUCA chapter {chapter} build or tag mismatch"
            );
            ensure!(
                pc % 2 == 0 && boundaries.get(pc / 2) == Some(&true),
                "LUCA saved PC outside instruction boundaries"
            );
            Ok(())
        };
        for (i, f) in records().enumerate() {
            cx.check_cancelled()?;
            for ret in &f.stack {
                if ret.location.chapter == chapter {
                    check(ret.identity, ret.location.pc).context("LUCA saved return")?;
                }
            }
            if f.location.chapter != chapter {
                continue;
            }
            check(f.identity, f.location.pc)?;
            // IMAGELOAD (0x192790) and IMAGEUPDATE (0x193630)
            // store the image word at +76. COLORBG_SET colors don't
            // occupy archive entries.
            for (_, row) in &f.images {
                let image = u16::from_le_bytes([row[76], row[77]]);
                if (1..65000).contains(&image) {
                    assets.insert(StoryAsset::Image(image));
                }
            }
            if let Some(music) = f.audio.music {
                assets.insert(StoryAsset::Music(music));
            }
            for effect in &f.audio.effects {
                if effect.id != 0 {
                    assets.insert(StoryAsset::Effect(effect.id));
                }
            }
            for caption in &f.captions {
                let op = caption.record(&code, &boundaries)?;
                let line = op.dialogue()?.context("LUCA saved caption")?;
                if line.voice != 0 {
                    assets.insert(StoryAsset::Voice(line.voice));
                }
                if i == 0 {
                    split = f.captions.len() == 1 && split_wait(&code, &op, &line, f.location.pc)?;
                    captions.push(line);
                    caption_pcs.push(op.pc);
                }
            }
        }
    }
    Ok(StoryData {
        game: game.clone(),
        assets,
        captions,
        caption_pcs,
        split_wait: split,
        bytes,
        current,
        rollback,
        backlog,
        extensions,
    })
}

impl StoryCaption {
    // First language follows the voice ID and length word, plus a
    // one-byte LOG mode when present. An empty string points at its own
    // zero length (0x1AAB70). Never follow an arbitrary script offset.
    pub(crate) fn record<'a>(&self, code: &'a [u8], boundaries: &[bool]) -> Result<Record<'a>> {
        for delta in 6..=13 {
            let Some(pc) = self.offset.checked_sub(delta) else {
                continue;
            };
            if pc % 2 != 0 || boundaries.get(pc / 2) != Some(&true) {
                continue;
            }
            let op = Record::at(code, pc)?;
            if !matches!(op.opcode, 0x24 | 0x2b) {
                continue;
            }
            let prefix = 2 + usize::from(op.opcode == 0x2b);
            let start = pc
                + 4
                + 2 * usize::from(op.line.is_some())
                + 2 * usize::from(op.point.is_some())
                + prefix;
            let at = if code.get(start..start + 2) == Some(&[0, 0]) {
                start
            } else {
                start + 2
            };
            if at == self.offset {
                return Ok(op);
            }
        }
        anyhow::bail!("LUCA caption outside dialogue at {}", self.offset)
    }
}

pub(crate) struct HistoryPage {
    pub(crate) destination: Option<usize>,
    pub(crate) text: String,
    pub(crate) voices: Box<[u16]>,
}

impl StoryData {
    pub(crate) fn split_caption(&self) -> Option<&crate::script::Dialogue> {
        self.split_wait.then(|| &self.captions[0])
    }

    pub(crate) fn previous_lines(&self) -> Result<&[crate::script::Dialogue]> {
        if self.split_wait {
            return Ok(&[]);
        }
        ensure!(
            !self.captions.iter().any(|row| row.control == 5),
            "unmatched saved LUCA continuation"
        );
        let pc = self.location().pc;
        // Identical text may occur at two different script addresses.
        let prior = self.captions.len() - usize::from(self.caption_pcs.last() == Some(&pc));
        ensure!(
            self.caption_pcs[..prior].iter().all(|&p| p < pc)
                && self.caption_pcs.windows(2).all(|pair| pair[0] < pair[1]),
            "LUCA saved captions out of order"
        );
        Ok(&self.captions[..prior])
    }

    // Preserve individual native records verbatim. A jump can pop
    // several rows in either ring without re-encoding older frames.
    pub(super) fn original_history(&self) -> impl Iterator<Item = (&StoryFrame, &[u8])> {
        let mut offset = self.current.disk_size + if self.rollback.is_empty() { 4 } else { 2 };
        self.rollback
            .iter()
            .chain(&self.backlog)
            .enumerate()
            .map(move |(i, row)| {
                if i == self.rollback.len() {
                    offset += 2;
                }
                let start = offset;
                offset += row.disk_size;
                (row, &self.bytes[start..offset])
            })
    }

    pub(super) fn jump_target(&self) -> bool {
        self.current.permits_jump()
            && (self.split_wait
                || (self.caption_pcs.last() == Some(&self.location().pc)
                    && self.captions.last().is_some_and(|row| row.control == 11)))
    }

    pub(crate) fn current_in_backlog(&self) -> bool {
        self.backlog.first().is_some_and(|frame| {
            frame.location == self.location()
                && frame.captions == self.current.captions
                && frame.cursor == self.current.cursor
        })
    }

    // Review is a projection of the second ring. Filtering a page here
    // must never remove its state from a later save.
    pub(crate) fn history(
        &self,
        language: crate::Language,
        cx: &DecodeContext,
        current_recorded: bool,
    ) -> Result<Vec<HistoryPage>> {
        let rows = &self.backlog;
        let mut pages: Vec<_> = (0..rows.len()).map(|_| None).collect();
        for chapter in CHAPTERS {
            if !rows
                .iter()
                .any(|f| f.location.chapter == chapter && !f.captions.is_empty())
            {
                continue;
            }
            let code = self.game.chapter(chapter, cx)?;
            let boundaries = crate::vm::index(&code)?;
            'page: for (i, frame) in rows.iter().enumerate() {
                cx.check_cancelled()?;
                if frame.location.chapter != chapter
                    || frame.captions.is_empty()
                    || (i == 0 && current_recorded)
                {
                    continue;
                }
                let mut text = String::new();
                let mut voices = Vec::new();
                let mut destination = None;
                for (n, caption) in frame.captions.iter().enumerate() {
                    let op = caption.record(&code, &boundaries)?;
                    let line = op.dialogue()?.context("LUCA backlog dialogue")?;
                    let finish = n + 1 == frame.captions.len();
                    let split = frame.captions.len() == 1
                        && split_wait(&code, &op, &line, frame.location.pc)?;
                    if !split && (op.opcode != 0x24 || line.control != if finish { 11 } else { 3 })
                    {
                        continue 'page;
                    }
                    if finish && (split || op.pc == frame.location.pc) {
                        destination = Some(i);
                    }
                    let localized = line.localized(language);
                    let body = if finish {
                        localized
                    } else if let Some(body) = localized.strip_suffix('\n') {
                        body
                    } else {
                        continue 'page;
                    };
                    if body.is_empty()
                        || body.chars().any(char::is_control)
                        || text.len() + localized.len() > super::PAGE_BYTES
                    {
                        continue 'page;
                    }
                    text.push_str(localized);
                    if line.voice != 0 {
                        voices.push(line.voice);
                    }
                }
                pages[i] = Some(HistoryPage {
                    destination,
                    text,
                    voices: voices.into_boxed_slice(),
                });
            }
        }
        Ok(pages.into_iter().rev().flatten().collect())
    }
}
