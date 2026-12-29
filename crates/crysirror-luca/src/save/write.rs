// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD 0x17D9A0. Only the suspended owner observes live state.
//! Resolve script identities, labels and the thumbnail on the save worker.
use super::story::HistoryCursor;
use super::*;
use crysirror_core::{image_processing::ImageResource, service::CivilTime};
use std::{collections::VecDeque, sync::Weak};

#[derive(Default)]
pub(crate) struct SceneRows {
    pub(crate) task: SceneTask,
    pub(crate) planes: Vec<(u8, [u8; 96])>,
    pub(crate) images: Vec<([u8; 2], [u8; 140])>,
    pub(crate) palette: [u8; 9],
}

enum Page {
    Original {
        bytes: Box<[u8]>,
        cursor: HistoryCursor,
        locked: bool,
    },
    Live(Snapshot),
}
impl Page {
    fn locked(&self) -> bool {
        match self {
            Self::Original { locked, .. } => *locked,
            Self::Live(snapshot) => snapshot.locked,
        }
    }
    fn cursor(&self) -> HistoryCursor {
        match self {
            Self::Original { cursor, .. } => *cursor,
            Self::Live(snapshot) => snapshot.cursor,
        }
    }
    fn append(&self, out: &mut Vec<u8>, ids: &mut Identities<'_>) -> Result<()> {
        ids.cx.check_cancelled()?;
        match self {
            Self::Original { bytes, .. } => out.extend_from_slice(bytes),
            Self::Live(snapshot) => out.extend(snapshot.frame(ids)?),
        }
        ensure!(out.len() <= LIMIT, "oversized LUCA save");
        Ok(())
    }
}

// A review row can outlive a filtered or evicted native frame. Never
// identify a page by caption, PC or its position in the visible list.
#[derive(Clone, Default)]
pub(crate) struct Bookmark(Weak<Page>);
impl Bookmark {
    pub(crate) fn available(&self) -> bool {
        self.0.strong_count() != 0
    }
}

#[derive(Clone, Default)]
pub(crate) struct Backlog {
    rollback: VecDeque<Arc<Page>>,
    pages: VecDeque<Option<Arc<Page>>>,
    current_recorded: bool,
    cursor: HistoryCursor,
}
impl Backlog {
    pub(crate) fn from_story(story: &StoryData, current_recorded: bool) -> Self {
        let mut rows = story.original_history().map(|(frame, bytes)| {
            Arc::new(Page::Original {
                bytes: bytes.into(),
                cursor: frame.cursor,
                locked: !frame.permits_jump(),
            })
        });
        Self {
            rollback: rows.by_ref().take(story.rollback().len()).collect(),
            pages: rows.map(Some).collect(),
            current_recorded,
            cursor: story.current().cursor,
        }
    }

    // 0x187780 case 24 holds a copy of the first JUMPPOINT until
    // the next completed page. 0x1FD320 includes a pending point on
    // disk even if the player saves before acknowledging that page.
    pub(crate) fn checkpoint(&mut self, frame: Snapshot) {
        if self.cursor.pending == 0 {
            self.rollback.push_front(Arc::new(Page::Live(frame)));
            self.rollback.truncate(30);
            self.cursor = HistoryCursor {
                distance: 0,
                pending: 1,
            };
        }
    }

    pub(crate) fn bookmark(&self, index: usize) -> Bookmark {
        match self.pages.get(index).and_then(Option::as_ref) {
            Some(page) if !page.locked() => Bookmark(Arc::downgrade(page)),
            _ => Bookmark::default(),
        }
    }

    pub(crate) fn finished(&mut self, frame: Option<Snapshot>) -> Bookmark {
        // An imported head may already represent the held page. Retain
        // its original bytes even if the player saves before advancing.
        if !std::mem::take(&mut self.current_recorded) {
            self.pages
                .push_front(frame.map(|s| Arc::new(Page::Live(s))));
            self.pages.truncate(BACKLOG_LIMIT);
        }
        self.cursor.pending = 0;
        self.cursor.distance = self.cursor.distance.saturating_add(1);
        self.bookmark(0)
    }

    fn append(&self, bytes: &mut Vec<u8>, ids: &mut Identities<'_>) -> Result<()> {
        bytes.extend(u16::try_from(self.rollback.len())?.to_le_bytes());
        if self.rollback.is_empty() {
            bytes.extend([0; 2]);
        }
        for page in &self.rollback {
            page.append(bytes, ids)?;
        }
        bytes.extend(u16::try_from(self.pages.iter().flatten().count())?.to_le_bytes());
        for page in self.pages.iter().flatten() {
            page.append(bytes, ids)?;
        }
        Ok(())
    }

    // The worker owns a private copy of the two rings. 0x1FDAD0 and
    // 0x1FDE60 remove the target together with all more recent pages.
    // The new held MESSAGE will re-enter history only when advanced.
    pub(crate) fn rewind(
        mut self,
        game: &Harmonia,
        cx: &DecodeContext,
        target: Bookmark,
    ) -> Result<Arc<[u8]>> {
        let target = target.0.upgrade().context("expired LUCA history page")?;
        if self.current_recorded {
            self.pages.pop_front();
        }
        while let Some(row) = self.pages.pop_front() {
            cx.check_cancelled()?;
            // FHD uses a single pending marker. Do not guess how to
            // collapse a chain from an unrecognized script profile.
            ensure!(
                self.cursor.pending <= 1 && self.cursor.distance <= i16::MAX as u16,
                "unsupported LUCA history cursor"
            );
            if self.cursor.distance == 0
                && let Some(marker) = self.rollback.pop_front()
            {
                self.cursor = marker.cursor();
            }
            self.cursor.distance = self.cursor.distance.saturating_sub(1);
            self.cursor.pending = 0;
            if row.as_ref().is_some_and(|row| Arc::ptr_eq(row, &target)) {
                let mut ids = Identities {
                    game,
                    cx,
                    chapters: Default::default(),
                };
                let mut bytes = Vec::new();
                target.append(&mut bytes, &mut ids)?;
                self.append(&mut bytes, &mut ids)?;
                let story = story::decode(game, cx, bytes)?;
                ensure!(story.jump_target(), "LUCA history jump disabled");
                return Ok(story.encode(cx)?.into());
            }
        }
        anyhow::bail!("missing LUCA history page")
    }
}
pub(crate) struct Snapshot {
    cursor: HistoryCursor,
    control: u8,
    locked: bool,
    banks: Vec<u8>,
    at: Location,
    stack: Vec<(Location, i16)>,
    point: u16,
    captions: Vec<StoryCaption>,
    scene: SceneRows,
    audio: StoryAudio,
}

fn u24(out: &mut Vec<u8>, v: usize) -> Result<()> {
    ensure!(v <= 0xffffff, "LUCA 24-bit field overflow");
    out.extend_from_slice(&v.to_le_bytes()[..3]);
    Ok(())
}
// A full ring can refer to the same script thousands of times. Resolve
// each chapter once per save job, never across different game mounts.
struct Identities<'a> {
    game: &'a Harmonia,
    cx: &'a DecodeContext,
    chapters: std::collections::BTreeMap<u32, ChapterIdentity>,
}
impl Identities<'_> {
    fn append(&mut self, out: &mut Vec<u8>, chapter: u32) -> Result<()> {
        let id = match self.chapters.entry(chapter) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(ChapterIdentity::read(self.game, self.cx, chapter)?)
            }
        };
        out.extend(id.build.to_le_bytes());
        out.extend(id.tag.to_le_bytes());
        Ok(())
    }
}
impl Snapshot {
    pub(crate) fn capture(
        vm: &vm::Scenario,
        event: &vm::Event,
        captions: &[StoryCaption],
        scene: SceneRows,
        audio: StoryAudio,
        backlog: &Backlog,
    ) -> Result<Self> {
        let control = match &event.operation {
            vm::Operation::Text(line) if (1..=16).contains(&captions.len()) => line.control,
            vm::Operation::Native {
                opcode: 0x18,
                operands,
            } if operands.is_empty() && captions.is_empty() => 0,
            _ => anyhow::bail!("invalid LUCA saved message"),
        };
        ensure!(
            vm.return_stack().len() <= 8 && vm.owns(event),
            "invalid LUCA save boundary"
        );
        let mut banks = Vec::new();
        let value = |id| vm.assigned(id).unwrap_or(0);
        // Script-local banks only. System flags stay in data000.
        for (i, len) in [0u16, 4, 0, 0, 0, 1, 0, 6, 1, 64].into_iter().enumerate() {
            banks.extend(len.to_le_bytes());
            match i {
                1 => {
                    for id in 8001..=8002 {
                        banks.extend(value(id).to_le_bytes())
                    }
                }
                5 => banks.push((value(1) & 1) as u8),
                7 => {
                    let mut bits = [0u8; 6];
                    for n in 0..41 {
                        bits[n / 8] |= ((value(26001 + n as u16) & 1) as u8) << (n % 8);
                    }
                    banks.extend(bits);
                }
                8 => banks.push(u8::try_from(value(28001))?),
                9 => {
                    for id in 30001..=30032 {
                        banks.extend(value(id).to_le_bytes())
                    }
                }
                _ => {}
            }
        }
        ensure!(
            vm.strings_saveable(),
            "LUCA dynamic strings do not fit the FHD save profile"
        );
        banks.extend(4u16.to_le_bytes());
        for id in 1..=3 {
            for word in vm.string_ids(id).unwrap_or_default() {
                banks.extend(word.to_le_bytes());
            }
        }
        banks.extend(0u16.to_le_bytes());
        Ok(Self {
            control,
            cursor: backlog.cursor,
            locked: value(26008) != 0,
            banks,
            at: event.location,
            stack: vm.return_stack().to_vec(),
            point: event.point.unwrap_or(u16::MAX),
            captions: captions.to_vec(),
            scene,
            audio,
        })
    }
    fn frame(&self, ids: &mut Identities<'_>) -> Result<Vec<u8>> {
        let mut out = vec![0, 0, 3];
        out.extend_from_slice(&self.banks);
        out.extend(u16::try_from(self.at.chapter)?.to_le_bytes());
        u24(&mut out, self.at.pc)?;
        out.extend(self.point.to_le_bytes());
        out.extend(self.cursor.distance.to_le_bytes());
        out.extend([self.cursor.pending, 8]);
        for (at, label) in &self.stack {
            out.extend(u16::try_from(at.chapter)?.to_le_bytes());
            out.extend(label.to_le_bytes());
            u24(&mut out, at.pc)?;
            ids.append(&mut out, at.chapter)?;
        }
        out.resize(out.len() + 19 * (8 - self.stack.len()), 0);
        out.extend((self.stack.len() as u16).to_le_bytes());
        ensure!(self.scene.planes.len() <= 8, "LUCA screen table full");
        out.extend([u8::try_from(self.scene.planes.len())?, 96]);
        for (index, row) in &self.scene.planes {
            out.push(*index);
            out.extend(row);
        }
        out.extend([u8::try_from(self.scene.images.len())?, 140]);
        for (key, row) in &self.scene.images {
            out.extend(key);
            out.extend(row);
        }
        let music = match self.audio.music {
            None => 0,
            Some(id @ 100001..=132767) => (id - 100000) as u16,
            _ => anyhow::bail!("LUCA music index outside disk bank"),
        };
        let gain = |v| half::f16::from_f32(v).to_le_bytes();
        out.extend(music.to_le_bytes());
        out.push(self.audio.mode);
        out.extend(gain(self.audio.gain));
        out.push(u8::try_from(self.audio.effects.len())?);
        for effect in &self.audio.effects {
            u24(&mut out, effect.id as usize)?;
            out.push(effect.mode);
            out.extend(gain(effect.gain));
            out.push(effect.secondary_mode);
            out.extend(gain(effect.secondary_gain));
        }
        let count = self.captions.len() as u8;
        // 0x17D9A0 packs the five MESSAGE flags at VM +2884, low bit first.
        out.extend([0, self.control & 31, u8::from(count != 0), count]);
        for row in &self.captions {
            u24(&mut out, row.offset)?;
            out.extend(row.point.to_le_bytes());
        }
        out.extend([count.saturating_sub(1), 0, 0, 0, 255, 0, 0]);
        ids.append(&mut out, self.at.chapter)?;
        // Initial state (0x17AA80), no selections.
        out.extend([255, 255, 0, 0]);
        out.extend([0; 5]);
        out.extend(self.scene.palette);
        self.scene.task.append(&mut out);
        let size = i16::try_from(out.len())?;
        out[..2].copy_from_slice(&size.to_le_bytes());
        Ok(out)
    }

    pub(crate) fn encode(
        self,
        game: &Harmonia,
        cx: &DecodeContext,
        backlog: &Backlog,
        time: CivilTime,
        image: &dyn ImageResource,
    ) -> Result<(SlotBytes, StoryData)> {
        cx.check_cancelled()?;
        tasks::profile(game, cx)?;
        let mut ids = Identities {
            game,
            cx,
            chapters: Default::default(),
        };
        let mut bytes = self.frame(&mut ids)?;
        backlog.append(&mut bytes, &mut ids)?;
        let story = story::decode(game, cx, bytes)?;
        let data = story.encode(cx)?;
        let story = StoryData::parse(game, cx, &data)?;
        story.prepare_scenario(cx)?.restored_message()?;
        story.previous_lines()?;
        let mut info = SlotInfo::system(time)?;
        let titles =
            vm::Scenario::titles(game, cx, story.current().string_ids(1).unwrap_or_default())?;
        for (i, title) in titles.into_iter().enumerate() {
            let mut text = story
                .captions
                .iter()
                .map(|row| row.text[i].as_str())
                .collect::<String>();
            text.truncate(text.floor_char_boundary(1023));
            info.labels[i] = (title, text);
        }
        let [width, height] = image.size();
        ensure!(
            image.client() == cx.client && [width, height] == [1920, 1080],
            "invalid LUCA thumbnail source"
        );
        let source = crysirror_image::ImageSurface {
            width,
            height,
            rgba: image.rgba().to_vec(),
        };
        let [width, height] = THUMBNAIL_SIZE;
        let small = source.apply_effect_cancellable(
            &crysirror_image::effects::ImageEffect::Resize { width, height },
            &|| cx.check_cancelled(),
        )?;
        let slot = SlotBytes {
            info: info.encode()?,
            data,
            thumb: encode_thumbnail(&small)?,
        };
        slot.preview(game, cx)?;
        Ok((slot, story))
    }
}

// Serialize writers sharing the same cache. Storage without leases still
// checks every part against its preview or exclusively reserves new names.
fn slot_writer(
    storage: &dyn ClientStorage,
    number: u8,
) -> Result<Option<Box<dyn crysirror_core::service::StorageLease>>> {
    ensure!(
        (1..=QUICK_SLOT).contains(&number),
        "LUCA invalid save number {number}"
    );
    match storage.acquire_lease(&format!("luca-slot-{number:03}")) {
        Ok(lease) => Ok(Some(lease)),
        Err(crysirror_core::Error::Unsupported(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl SlotBytes {
    // Called only after explicit confirmation of a validated preview.
    pub(crate) fn replace(
        &self,
        storage: &dyn ClientStorage,
        cx: &DecodeContext,
        number: u8,
        revision: [u64; 3],
    ) -> Result<()> {
        let _writer = slot_writer(storage, number)?;
        let files = StoryFiles::list(storage, cx)?;
        let entry = files
            .get(&number)
            .with_context(|| format!("LUCA slot {number} disappeared"))?;
        let old = entry.read(storage, cx)?;
        ensure!(
            old.revision() == revision,
            "LUCA slot {number} changed since preview"
        );
        let [Some(info), Some(data), Some(thumb)] = &entry.files else {
            anyhow::bail!("incomplete LUCA slot {number}")
        };
        // Keep original filename casing and publish metadata last. Storage
        // is atomic per file only. Roll back only parts we still own.
        let parts = [
            (thumb, &old.thumb, &self.thumb),
            (data, &old.data, &self.data),
            (info, &old.info, &self.info),
        ];
        let write = |name: &str, before: &[u8], after: &[u8]| -> Result<()> {
            ensure!(
                read(storage, name, before.len() as u64)? == before,
                "LUCA {name} changed during write"
            );
            storage.write_atomic(&VfsPath::new(Mount::Save, name)?, after)?;
            Ok(())
        };
        cx.check_cancelled()?;
        for (i, &(name, before, after)) in parts.iter().enumerate() {
            if let Err(err) = write(name, before, after) {
                let mut incomplete = false;
                for &(path, original, written) in parts[..i].iter().rev() {
                    incomplete |= write(path, written, original).is_err();
                }
                if incomplete {
                    return Err(err.context(format!("LUCA slot {number} rollback incomplete")));
                }
                return Err(err);
            }
        }
        Ok(())
    }

    pub(crate) fn create(
        &self,
        storage: &dyn ClientStorage,
        cx: &DecodeContext,
        number: u8,
    ) -> Result<()> {
        let _writer = slot_writer(storage, number)?;
        ensure!(
            !StoryFiles::list(storage, cx)?.contains_key(&number),
            "LUCA slot {number} occupied"
        );
        let prefix = format!("data{number:03}");
        // Cancellation is observed up to admission, never between files.
        cx.check_cancelled()?;
        create_files(
            storage,
            &[
                (&format!("{prefix}.thm"), &self.thumb),
                (&format!("{prefix}.dat"), &self.data),
                (&format!("{prefix}.info"), &self.info),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        Error, Result as IoResult,
        service::{AssetReader, MemoryAssetReader},
        state::ClientId,
    };
    use std::{collections::BTreeMap, sync::Mutex};

    // Inject a late conflict or media failure between the three publications.
    #[derive(Default)]
    struct Storage {
        files: Mutex<BTreeMap<String, Vec<u8>>>,
        fail_on: &'static str,
        replace_thumbnail: bool,
    }
    impl ClientStorage for Storage {
        fn list(&self, _: Mount, _: &str) -> IoResult<Vec<String>> {
            Ok(self.files.lock().unwrap().keys().cloned().collect())
        }
        fn read(&self, path: &VfsPath) -> IoResult<Vec<u8>> {
            self.files
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(Error::NotFound)
        }
        fn open_read(&self, path: &VfsPath) -> IoResult<Arc<dyn AssetReader>> {
            Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
        }
        fn create_file_new(&self, path: &VfsPath) -> IoResult<bool> {
            let mut files = self.files.lock().unwrap();
            if self.fail_on == "reserve" && path.relative() == "data001.info" {
                files.insert(path.relative().into(), b"external".to_vec());
                return Ok(false);
            }
            assert!(files.insert(path.relative().into(), vec![]).is_none());
            Ok(true)
        }
        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> IoResult<()> {
            let mut files = self.files.lock().unwrap();
            assert_eq!(files.len(), 3);
            if path.relative() == self.fail_on {
                if self.replace_thumbnail {
                    files.insert("data001.thm".into(), b"external".to_vec());
                }
                return Err(Error::Io("write interrupted".into()));
            }
            files.insert(path.relative().into(), data.to_vec());
            Ok(())
        }
        fn remove(&self, path: &VfsPath) -> IoResult<()> {
            self.files
                .lock()
                .unwrap()
                .remove(path.relative())
                .ok_or(Error::NotFound)?;
            Ok(())
        }
    }

    #[test]
    fn quick_save_requires_unchanged_parts_and_rolls_back_on_error() -> Result<()> {
        let cx = DecodeContext::new(ClientId(1));
        let old = SlotBytes {
            data: vec![1],
            info: vec![2],
            thumb: vec![3],
        };
        let new = SlotBytes {
            data: vec![4],
            info: vec![5],
            thumb: vec![6],
        };
        let files = BTreeMap::from([
            ("data121.dat".to_owned(), old.data.clone()),
            ("DATA121.INFO".to_owned(), old.info.clone()),
            ("Data121.Thm".to_owned(), old.thumb.clone()),
        ]);
        for fail_on in ["Data121.Thm", "data121.dat", "DATA121.INFO", ""] {
            let storage = Storage {
                files: Mutex::new(files.clone()),
                fail_on,
                ..Default::default()
            };
            assert!(new.create(&storage, &cx, 122).is_err());
            assert!(
                new.replace(&storage, &cx, QUICK_SLOT, new.revision())
                    .is_err()
            );
            assert_eq!(*storage.files.lock().unwrap(), files);
            let result = new.replace(&storage, &cx, QUICK_SLOT, old.revision());
            if fail_on.is_empty() {
                result?;
                let reread = StoryFiles::list(&storage, &cx)?[&QUICK_SLOT].read(&storage, &cx)?;
                assert_eq!(reread.revision(), new.revision());
            } else {
                assert!(result.is_err());
                assert_eq!(*storage.files.lock().unwrap(), files);
            }
        }
        Ok(())
    }

    #[test]
    fn ordinary_slot_rollback_keeps_external_changes_and_rejects_reserved_numbers() -> Result<()> {
        let cx = DecodeContext::new(ClientId(1));
        let old = SlotBytes {
            data: vec![1],
            info: vec![2],
            thumb: vec![3],
        };
        let new = SlotBytes {
            data: vec![4],
            info: vec![5],
            thumb: vec![6],
        };
        for number in [0, 122, 254, 255] {
            let storage = Storage::default();
            assert!(
                new.replace(&storage, &cx, number, old.revision())
                    .unwrap_err()
                    .to_string()
                    .contains("invalid save number")
            );
            assert!(new.create(&storage, &cx, number).is_err());
        }
        for external in [false, true] {
            let mut files = BTreeMap::from([
                ("data001.dat".to_owned(), old.data.clone()),
                ("data001.info".to_owned(), old.info.clone()),
                ("data001.thm".to_owned(), old.thumb.clone()),
            ]);
            let storage = Storage {
                files: Mutex::new(files.clone()),
                fail_on: "data001.info",
                replace_thumbnail: external,
            };
            let error = new.replace(&storage, &cx, 1, old.revision()).unwrap_err();
            assert_eq!(error.to_string().contains("rollback incomplete"), external);
            if external {
                files.insert("data001.thm".into(), b"external".to_vec());
            }
            assert_eq!(*storage.files.lock().unwrap(), files);
        }
        Ok(())
    }

    #[test]
    fn failed_story_publication_only_removes_owned_files() {
        let cx = DecodeContext::new(ClientId(1));
        let slot = SlotBytes {
            data: vec![1],
            info: vec![2],
            thumb: vec![3],
        };
        for (fail_on, replace_thumbnail, survivor) in [
            ("reserve", false, Some("data001.info")),
            ("data001.thm", false, None),
            ("data001.dat", false, None),
            ("data001.info", false, None),
            ("data001.info", true, Some("data001.thm")),
        ] {
            let storage = Storage {
                fail_on,
                replace_thumbnail,
                ..Default::default()
            };
            let err = slot.create(&storage, &cx, 1).unwrap_err();
            assert_eq!(
                err.to_string().contains("rollback incomplete"),
                replace_thumbnail
            );
            let expected = survivor
                .into_iter()
                .map(|name| (name.to_owned(), b"external".to_vec()))
                .collect::<BTreeMap<_, _>>();
            assert_eq!(*storage.files.lock().unwrap(), expected);
        }
    }
}
