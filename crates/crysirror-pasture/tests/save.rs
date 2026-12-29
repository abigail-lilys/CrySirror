// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! `system.dat` fidelity, snapshot round trips and the original-`save.dat`
//! import. Game data never enters the repository: every fixture here is
//! synthetic, and the one real file is gated on `PASTURE_TITLE_DIR`.

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, FileSystem, HostServices},
    state::{ClientId, Command},
};
use crysirror_pasture::{
    data::{self, SystemTable},
    rules::{
        GameState, PatientUpdateHook, RECORD_COUNT, Record, RecordBlock, Rolls, offset, patient,
    },
    save::{
        self, CommissionEntry, ItemBoxCell, LiveFeedEntry, OriginalSaveDat, SaveBlob, Slot,
        SlotRecordData, WardRoomEntry,
    },
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const CLIENT: ClientId = ClientId(7);

/// Synthetic `system.dat` shaped like the installed sample: slots 0–4 zero,
/// slots 5–260 one (probe §6), all in little endian.
fn synthetic_system_dat() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data::BLOB_BYTES);
    for slot in 0..data::SLOT_COUNT {
        bytes.extend_from_slice(&u32::from(slot >= 5).to_le_bytes());
    }
    bytes
}

/// Synthetic original `save.dat`: 21 records of `0xC18` bytes. Only the spans
/// the profile fixes carry values (day, onset, cooldown, trust); everything
/// else is a pattern distinct enough to prove it survives verbatim. No game
/// data is involved.
fn synthetic_save_dat() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(save::SAVE_DAT_BYTES);
    for record in 0..save::SAVE_DAT_SLOTS {
        let mut block = [0u8; save::SLOT_BLOCK_BYTES];
        let slot = record as u32;
        // Unproven head word.
        block[..4].copy_from_slice(&(0x1000_0000 + slot).to_le_bytes());
        // The established day word at +8.
        let day = 7 + slot;
        block[save::SLOT_DAY_OFFSET..save::SLOT_DAY_OFFSET + 4].copy_from_slice(&day.to_le_bytes());
        // The established words of record 0 of this record block.
        let at = save::SLOT_RECORDS_OFFSET;
        block[at..at + 4].copy_from_slice(&slot.to_le_bytes());
        block[at + 0x24..at + 0x28].copy_from_slice(&(slot + 3).to_le_bytes());
        block[at + 0x78..at + 0x7C].copy_from_slice(&(100 + slot).to_le_bytes());
        bytes.extend_from_slice(&block);
    }
    bytes
}

#[derive(Default)]
struct Files {
    /// Every write the port performed: mount, relative path, bytes.
    writes: Vec<(Mount, String, Vec<u8>)>,
    bytes: BTreeMap<String, Vec<u8>>,
}

/// Recording storage: the only writable surface the port is allowed to use.
struct Storage(Arc<Mutex<Files>>);

impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .bytes
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        files
            .writes
            .push((path.mount(), path.relative().to_owned(), data.to_vec()));
        files
            .bytes
            .insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Host double: direct owner file I/O is refused so any write that bypasses
/// `HostServices::storage` would fail the test instead of passing silently.
struct Host {
    files: Arc<Mutex<Files>>,
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("save test owner read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("save test owner write"))
    }
}

impl HostServices for Host {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("save test scene"))
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(Arc::new(Storage(self.files.clone())))
    }
}

fn sample_blob() -> SaveBlob {
    SaveBlob::new(
        SystemTable::parse(&synthetic_system_dat()).unwrap(),
        vec![0x10, 0x20, 0x30, 0xFF],
    )
}

#[test]
fn test_system_table_roundtrips_261_slots() {
    let blob = synthetic_system_dat();
    assert_eq!(blob.len(), data::BLOB_BYTES);
    let table = SystemTable::parse(&blob).unwrap();
    assert_eq!(table.bytes(), blob);
    assert_eq!(data::SLOT_COUNT, 261);
    assert!(!table.get(4).unwrap());
    assert!(table.get(5).unwrap());
    assert!(table.get(260).unwrap());
    assert!(table.get(data::SLOT_COUNT).is_err());
}

#[test]
fn test_snapshot_restore_resumes_same_state() {
    let blob = sample_blob();
    let first = blob.snapshot();
    let restored = SaveBlob::restore(&first).unwrap();
    assert_eq!(restored, blob);
    let second = restored.snapshot();
    assert_eq!(second, first);
    // Two blobs built from the same state encode to the same bytes.
    assert_eq!(sample_blob().snapshot(), first);
    assert_eq!(save::snapshot_schema(), 1);
}

#[test]
fn test_snapshot_rejects_corrupt_blob_and_keeps_previous_state() {
    let good = sample_blob();
    let encoded = good.snapshot();
    // A restored blob stands in for live state: no malformed form may replace
    // it, so every rejection leaves the previous value exactly as it was.
    let live = SaveBlob::restore(&encoded).unwrap();
    assert_eq!(live, good);
    let corrupted = |at: usize, value: u8| {
        let mut bytes = encoded.clone();
        bytes[at] = value;
        bytes
    };
    let mut extra = encoded.clone();
    extra.push(0);
    let cases = [
        ("length", encoded[..encoded.len() - 1].to_vec()),
        ("magic", corrupted(0, b'X')),
        ("schema", corrupted(8, 2)),
        ("length", extra),
    ];
    for (expected, bytes) in cases {
        let error = SaveBlob::restore(&bytes).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains(expected), "{text}");
        assert_eq!(live, good);
    }
}

#[test]
fn test_system_table_rejects_truncated_blob() {
    let full = synthetic_system_dat();
    let error = SystemTable::parse(&full[..data::BLOB_BYTES - 4]).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("1040"), "{text}");
    assert!(text.contains("1044"), "{text}");
    // An over-long blob is not a `system.dat` either.
    let mut long = full;
    long.push(0);
    let error = SystemTable::parse(&long).unwrap_err();
    assert!(format!("{error:#}").contains("1045"));
}

#[test]
fn pasture_save_dat_import_roundtrips() {
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    let fixture = synthetic_save_dat();
    assert_eq!(fixture.len(), 65_016);
    assert_eq!(fixture.len(), save::SAVE_DAT_SLOTS * save::SLOT_BLOCK_BYTES);
    let imported = save::import_original(&mut host, CLIENT, &fixture).unwrap();
    assert_eq!(imported.bytes(), &fixture[..]);
    assert_eq!(imported.slot(0).unwrap().len(), save::SLOT_BLOCK_BYTES);
    assert_eq!(
        imported.slot(save::SAVE_DAT_SLOTS - 1).unwrap(),
        &fixture[(save::SAVE_DAT_SLOTS - 1) * save::SLOT_BLOCK_BYTES..]
    );
    assert_eq!(imported.slot_day(4).unwrap(), 11);
    let error = imported.slot(save::SAVE_DAT_SLOTS).unwrap_err();
    assert!(format!("{error:#}").contains("0..21"), "{error:#}");
    // Exactly one write, on the client Save mount, byte-for-byte the image.
    {
        let files = files.lock().unwrap();
        assert_eq!(files.writes.len(), 1);
        assert_eq!(files.writes[0].0, Mount::Save);
        assert_eq!(files.writes[0].1, save::ORIGINAL_SAVE_FILE);
        assert_eq!(files.writes[0].2, fixture);
    }
    // A fresh handle exports the same bytes; a re-import reproduces them.
    let mut host = Host {
        files: files.clone(),
    };
    let exported = save::read_original(&mut host, CLIENT).unwrap().unwrap();
    assert_eq!(exported, imported);
    save::import_original(&mut host, CLIENT, exported.bytes()).unwrap();
    let files = files.lock().unwrap();
    assert_eq!(files.writes.len(), 2);
    assert_eq!(files.writes[1].1, save::ORIGINAL_SAVE_FILE);
    assert_eq!(files.writes[1].2, fixture);
}

#[test]
fn pasture_save_dat_rejects_foreign_length() {
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    // Prior state that a failed import must leave untouched: one port slot and
    // one accepted original image.
    save::write_slot(&mut host, CLIENT, Slot::Numbered(2), &sample_blob()).unwrap();
    save::import_original(&mut host, CLIENT, &synthetic_save_dat()).unwrap();
    let before = files.lock().unwrap().bytes.clone();
    assert_eq!(before.len(), 2);
    for length in [
        0,
        1,
        save::SAVE_DAT_BYTES - 1,
        save::SAVE_DAT_BYTES + 1,
        2 * save::SAVE_DAT_BYTES,
    ] {
        let bytes = vec![0xA5; length];
        let error = save::import_original(&mut host, CLIENT, &bytes).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("save.dat"), "{text}");
        assert!(text.contains("version"), "{text}");
        assert!(text.contains("65016"), "{text}");
        assert!(text.contains("0x40f56"), "{text}");
    }
    // The bytes-only entry cannot commit a save.dat-shaped buffer either; it
    // names the host-aware entry instead of pretending to import it.
    let fixture = synthetic_save_dat();
    let error = save::import_original_save(&fixture).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("save.dat"), "{text}");
    assert!(text.contains("import_original"), "{text}");
    // Nothing failed wrote: the prior slot and image are exactly as they were.
    let after = files.lock().unwrap();
    assert_eq!(after.bytes, before);
    assert_eq!(after.writes.len(), 2);
}

#[test]
fn pasture_save_dat_spans_tile_and_preserve_reserved_bytes() {
    // Both tables tile their block contiguously with no Open placeholders.
    let mut at = 0;
    for span in save::SLOT_SPANS {
        assert_eq!(span.start, at, "{}", span.name);
        assert!(span.end > span.start, "{}", span.name);
        assert!(span.established, "unestablished span: {}", span.name);
        assert!(!span.name.starts_with("Open:"), "{}", span.name);
        assert!(
            !span.name.contains("save import"),
            "{}",
            span.name
        );
        at = span.end;
    }
    assert_eq!(at, save::SLOT_BLOCK_BYTES);
    let mut at = 0;
    for span in save::RECORD_SPANS {
        assert_eq!(span.start, at, "{}", span.name);
        assert!(span.end > span.start, "{}", span.name);
        assert!(span.established, "unestablished span: {}", span.name);
        assert!(!span.name.starts_with("Open:"), "{}", span.name);
        assert!(
            !span.name.contains("save import"),
            "{}",
            span.name
        );
        at = span.end;
    }
    assert_eq!(at, save::RECORD_BYTES);
    // The live block and the 21-record array are disjoint in BSS, which is what
    // lets the save path copy one into the other without overlapping.
    let live_end = save::STATE_BLOCK_VA as usize + save::SLOT_BLOCK_BYTES;
    assert!(live_end <= save::SAVE_DAT_BASE_VA as usize);
    // Reserved compiler padding spans survive import and re-encode verbatim.
    let mut fixture = synthetic_save_dat();
    fixture[save::SLOT_RESERVED_014_OFFSET..save::SLOT_RESERVED_014_OFFSET + 4].fill(0xDE);
    fixture[save::SLOT_RESERVED_078_OFFSET
        ..save::SLOT_RESERVED_078_OFFSET + save::SLOT_RESERVED_078_BYTES]
        .fill(0xAD);
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    save::import_original(&mut host, CLIENT, &fixture).unwrap();
    let mut back = save::read_original(&mut host, CLIENT).unwrap().unwrap();
    assert_eq!(back.bytes(), &fixture[..]);
    let mut decoded = back.decode_slot(0).unwrap();
    decoded.funds = 123_456;
    back.encode_slot(0, &decoded).unwrap();
    let slot0 = back.slot(0).unwrap();
    assert_eq!(
        &slot0[save::SLOT_RESERVED_014_OFFSET..save::SLOT_RESERVED_014_OFFSET + 4],
        &[0xDE; 4]
    );
    assert_eq!(
        &slot0[save::SLOT_RESERVED_078_OFFSET
            ..save::SLOT_RESERVED_078_OFFSET + save::SLOT_RESERVED_078_BYTES],
        &[0xAD; save::SLOT_RESERVED_078_BYTES]
    );
    // `system.dat` remains the one original blob the bytes-only entry admits.
    let system = synthetic_system_dat();
    let table = save::import_original_save(&system).unwrap();
    assert_eq!(save::export_original_save(&table), system);
}

#[test]
fn test_unnamed_system_slot_passes_through_verbatim() {
    let mut blob = synthetic_system_dat();
    // Unnamed slots carry words outside the observed {0,1} domain. The
    // 160-byte record field name is reserved for `tests/rules.rs` (08.8.3);
    // this test covers the `system.dat` slot array only.
    for (slot, word) in [
        (7usize, 0xDEAD_BEEFu32),
        (44, 2),
        (105, 0x8000_0000),
        (260, 7),
    ] {
        let at = slot * 4;
        blob[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut table = SystemTable::parse(&blob).unwrap();
    assert_eq!(table.bytes(), blob);
    // Writing a named flag leaves every unnamed word exactly as parsed.
    table.set(6, true).unwrap();
    table.set(8, false).unwrap();
    let rewritten = table.bytes();
    for slot in [7usize, 44, 105] {
        let at = slot * 4;
        assert_eq!(&rewritten[at..at + 4], &blob[at..at + 4], "slot {slot}");
    }
    assert!(table.get(7).unwrap());
    assert!(table.get(6).unwrap());
    assert!(!table.get(8).unwrap());
}

#[test]
fn test_snapshot_reopen_is_consistent() {
    let files = Arc::new(Mutex::new(Files::default()));
    let blob = sample_blob();
    let mut host = Host {
        files: files.clone(),
    };
    save::write_slot(&mut host, CLIENT, Slot::Numbered(3), &blob).unwrap();
    save::write_slot(&mut host, CLIENT, Slot::Autosave, &blob).unwrap();
    {
        let files = files.lock().unwrap();
        assert_eq!(files.writes.len(), 2);
        assert_eq!(files.writes[0].0, Mount::Save);
        assert_eq!(files.writes[0].1, "pasture_003.sav");
        assert_eq!(files.writes[0].2, blob.snapshot());
        assert_eq!(files.writes[1].1, "pasture_autosave.sav");
        assert_eq!(files.writes[1].2, blob.snapshot());
    }
    // A fresh host handle resumes exactly the state that was written.
    let mut host = Host {
        files: files.clone(),
    };
    let reopened = save::read_slot(&mut host, CLIENT, Slot::Numbered(3))
        .unwrap()
        .unwrap();
    assert_eq!(reopened, blob);
    // A slot that was never written is absent, not an error and not empty.
    assert_eq!(
        save::read_slot(&mut host, CLIENT, Slot::Numbered(9)).unwrap(),
        None
    );
}

#[test]
fn test_system_table_real_file_parses_261_slots() {
    let Some(dir) = std::env::var_os("PASTURE_TITLE_DIR") else {
        eprintln!("test_system_table_real_file_parses_261_slots: no PASTURE_TITLE_DIR; not run");
        return;
    };
    let path = std::path::Path::new(&dir).join("system").join("system.dat");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert_eq!(bytes.len(), data::BLOB_BYTES);
    let table = SystemTable::parse(&bytes).unwrap();
    assert_eq!(table.bytes(), bytes);
    for slot in 0..data::SLOT_COUNT {
        let at = slot * 4;
        let word = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert!(
            word <= 1,
            "slot {slot} = {word:#x} outside the observed {{0,1}} domain"
        );
    }
}

fn populated_slot_data() -> SlotRecordData {
    let mut data = SlotRecordData::zeroed();
    data.funds = 42_500;
    data.stage = 3;
    data.day = 19;
    data.week = 4;
    data.security = 77;
    data.outbreak = 31;
    data.outing_story = 1;
    data.prologue_active = 0;
    data.exam_toggle = 1;
    data.day_phase = 2;
    data.saved_day_phase = 1;
    data.story_unlock = 1;
    data.research_points = 14;
    for (idx, flag) in data.skills.iter_mut().enumerate() {
        *flag = i32::from(idx % 2 == 0);
    }
    data.command_alerts = [1, 0, 1, 1, 0, 0];
    data.network_alerts = [0, 1, 1, 0, 1];
    data.network_unlocks = [1, 1, 0, 1, 1];
    data.exam_items = [1, 1, 3, 4];
    data.outing_destinations = [1, 0, 1, 0];
    data.outing_enabled = 1;
    data.event_flags = [1, 0, 1, 1];
    for (idx, entry) in data.live_feed.iter_mut().enumerate() {
        *entry = LiveFeedEntry {
            kind: idx as i32 + 1,
            unread: i32::from(idx % 3 == 0),
            watched: i32::from(idx < 4),
        };
    }
    for (idx, room) in data.rooms.iter_mut().enumerate() {
        *room = WardRoomEntry {
            occupied: i32::from((1..=6).contains(&idx)),
            patient_index: if idx == 2 { 1 } else { -1 },
            state: [idx as i32; save::WARD_ROOM_STATE_WORDS],
            button_state: (idx as i32) * 2,
            status: if (1..=6).contains(&idx) { 1 } else { -1 },
        };
    }
    for idx in 0..RECORD_COUNT {
        let mut rec = Record::zeroed();
        rec.set_word(patient::ONSET, idx as i32 + 1).unwrap();
        rec.set_word(patient::MODE, i32::from(idx % 2 == 0)).unwrap();
        rec.set_word(-0x48, idx as i32 + 10).unwrap();
        rec.set_word(-0x44, idx as i32 + 20).unwrap();
        rec.set_word(-0x40, 22 + idx as i32).unwrap();
        rec.set_word(patient::MODE_14, (idx % 6 + 1) as i32).unwrap();
        rec.set_word(patient::KIND, (idx % 3) as i32).unwrap();
        rec.set_word(patient::SLOT, (idx % 5) as i32).unwrap();
        rec.set_word(patient::ALERT, i32::from(idx % 2 == 1)).unwrap();
        rec.set_word(patient::COOLDOWN, idx as i32 + 3).unwrap();
        rec.set_word(offset::PENDING_A, 1).unwrap();
        rec.set_word(-0x24, 1).unwrap();
        rec.set_word(offset::PENDING_B, i32::from(idx == 0)).unwrap();
        rec.set_word(patient::MARK_A, 0).unwrap();
        rec.set_word(-0x18, 7).unwrap();
        rec.set_word(-0x14, idx as i32).unwrap();
        rec.set_word(offset::TRIGGER, 1).unwrap();
        rec.set_word(offset::TIMER, 5).unwrap();
        rec.set_word(patient::BRANCH, 0).unwrap();
        rec.set_word(offset::COUNTER, idx as i32 + 2).unwrap();
        rec.set_word(patient::HEAD, 85 - idx as i32).unwrap();
        rec.set_word(patient::HEAD_NEXT, 90 - idx as i32).unwrap();
        rec.set_word(0x08, 70).unwrap();
        rec.set_word(patient::PROGRESS, 100).unwrap();
        for s in 0..6 {
            rec.set_word(0x10 + s * 4, i32::from(s == (idx as i32 % 6)))
                .unwrap();
        }
        rec.set_word(patient::TRUST, 60 + idx as i32).unwrap();
        rec.set_word(patient::MARKER, (idx % 5) as i32).unwrap();
        rec.set_word(patient::STEP, idx as i32 + 1).unwrap();
        rec.set_word(0x34, 1).unwrap();
        rec.set_word(0x38, 3).unwrap();
        rec.set_word(0x3C, 0).unwrap();
        for tail in [0x40, 0x44, 0x48, 0x4C] {
            rec.set_word(tail, 2).unwrap();
        }
        *data.records.get_mut(idx).unwrap() = rec;
    }
    for (idx, flag) in data.persons_listed.iter_mut().enumerate() {
        *flag = i32::from(idx < 4);
    }
    for (idx, cell) in data.item_box.iter_mut().enumerate() {
        *cell = ItemBoxCell {
            id: idx as i32 + 1,
            count: (idx as i32) * 2,
            occupied: i32::from(idx < 3),
        };
    }
    for (idx, row) in data.commissions.iter_mut().enumerate() {
        *row = CommissionEntry {
            id: idx as i32 + 10,
            deadline: idx as i32 + 7,
            fee: (idx as i32 + 1) * 500,
            segment: idx as i32,
        };
    }
    data
}

#[test]
fn prison_save_dat_bidirectional_slot_record_roundtrip() {
    let expected = populated_slot_data();
    let mut raw = vec![0u8; save::SAVE_DAT_BYTES];
    // Mark neighbor slots and compiler-reserved bytes inside slot 5 so we prove
    // they survive full SlotRecordData encode/decode cycles verbatim.
    let slot4 = 4 * save::SLOT_BLOCK_BYTES;
    let slot5 = 5 * save::SLOT_BLOCK_BYTES;
    let slot6 = 6 * save::SLOT_BLOCK_BYTES;
    raw[slot4..slot4 + save::SLOT_BLOCK_BYTES].fill(0x3C);
    raw[slot6..slot6 + save::SLOT_BLOCK_BYTES].fill(0x7A);
    raw[slot5 + save::SLOT_RESERVED_014_OFFSET..slot5 + save::SLOT_RESERVED_014_OFFSET + 4]
        .copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    raw[slot5 + save::SLOT_SKILL_SENTINEL_OFFSET..slot5 + save::SLOT_SKILL_SENTINEL_OFFSET + 4]
        .copy_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
    raw[slot5 + save::SLOT_RESERVED_078_OFFSET
        ..slot5 + save::SLOT_RESERVED_078_OFFSET + save::SLOT_RESERVED_078_BYTES]
        .fill(0x55);

    let mut image = OriginalSaveDat::parse(&raw).unwrap();
    image.encode_slot(5, &expected).unwrap();
    let reparsed = OriginalSaveDat::parse(image.bytes()).unwrap();
    let decoded = reparsed.decode_slot(5).unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(reparsed.slot_day(5).unwrap(), 19);
    assert_eq!(reparsed.slot_week(5).unwrap(), 4);

    // Reserved gaps inside slot 5 and neighboring slots stay untouched.
    let s5 = reparsed.slot(5).unwrap();
    assert_eq!(
        &s5[save::SLOT_RESERVED_014_OFFSET..save::SLOT_RESERVED_014_OFFSET + 4],
        &[0xDE, 0xAD, 0xBE, 0xEF]
    );
    assert_eq!(
        &s5[save::SLOT_SKILL_SENTINEL_OFFSET..save::SLOT_SKILL_SENTINEL_OFFSET + 4],
        &[0xCA, 0xFE, 0xBA, 0xBE]
    );
    assert_eq!(
        &s5[save::SLOT_RESERVED_078_OFFSET
            ..save::SLOT_RESERVED_078_OFFSET + save::SLOT_RESERVED_078_BYTES],
        &[0x55; save::SLOT_RESERVED_078_BYTES]
    );
    assert_eq!(
        reparsed.slot(4).unwrap(),
        &[0x3Cu8; save::SLOT_BLOCK_BYTES][..]
    );
    assert_eq!(
        reparsed.slot(6).unwrap(),
        &[0x7Au8; save::SLOT_BLOCK_BYTES][..]
    );

    // Encode onto a fresh zeroed buffer roundtrips identically.
    let zero_encoded = expected.encode_zeroed();
    assert_eq!(SlotRecordData::decode(&zero_encoded).unwrap(), expected);
}

#[test]
fn prison_save_dat_bidirectional_game_state_roundtrip_and_resume() {
    let slot_idx = 3usize;
    let slot_template = populated_slot_data();
    let mut image = OriginalSaveDat::zeroed();
    image.encode_slot(slot_idx, &slot_template).unwrap();
    let mut untouched_other = [0u8; save::SLOT_BLOCK_BYTES];
    untouched_other.fill(0xA7);
    let mut raw = image.bytes().to_vec();
    raw[2 * save::SLOT_BLOCK_BYTES..3 * save::SLOT_BLOCK_BYTES].copy_from_slice(&untouched_other);
    let mut image = OriginalSaveDat::parse(&raw).unwrap();

    let system = SystemTable::parse(&synthetic_system_dat()).unwrap();
    let hook = PatientUpdateHook::with_rolls(Rolls::with_seed(0x00C0_FFEE));
    let mut game = GameState::new(system.clone(), hook);
    let mut blocks = RecordBlock::zeroed();
    {
        let rec0 = blocks.get_mut(0).unwrap();
        rec0.set_word(patient::ONSET, 2).unwrap();
        rec0.set_word(patient::MODE_14, 1).unwrap();
        rec0.set_word(patient::KIND, 0).unwrap();
        rec0.set_word(patient::SLOT, 0).unwrap();
        rec0.set_word(patient::COOLDOWN, 4).unwrap();
        rec0.set_word(patient::MARK_A, 0).unwrap();
        rec0.set_word(patient::BRANCH, 0).unwrap();
        rec0.set_word(patient::HEAD, 80).unwrap();
        rec0.set_word(patient::HEAD_NEXT, 75).unwrap();
        rec0.set_word(patient::PROGRESS, 100).unwrap();
        rec0.set_word(patient::TRUST, 55).unwrap();
        rec0.set_word(patient::MARKER, 3).unwrap();
        rec0.set_word(patient::STEP, 2).unwrap();
    }
    let mut port = Vec::with_capacity(crysirror_pasture::rules::PORT_BYTES);
    port.extend_from_slice(&14u32.to_le_bytes());
    port.extend_from_slice(&3u32.to_le_bytes());
    port.extend_from_slice(&0u64.to_le_bytes());
    port.extend_from_slice(&blocks.bytes());
    game.restore_port(&port).unwrap();

    let before_slot3 = image.slot(slot_idx).unwrap().to_vec();
    save::export_original_slot(&mut image, slot_idx, &game).unwrap();
    let after_slot3 = image.slot(slot_idx).unwrap();
    assert_eq!(image.slot(2).unwrap(), &untouched_other[..]);
    assert_eq!(after_slot3[..save::SLOT_DAY_OFFSET], before_slot3[..save::SLOT_DAY_OFFSET]);
    assert_eq!(
        after_slot3[save::SLOT_SECURITY_OFFSET..save::SLOT_RECORDS_OFFSET],
        before_slot3[save::SLOT_SECURITY_OFFSET..save::SLOT_RECORDS_OFFSET]
    );
    assert_eq!(
        after_slot3[save::SLOT_PERSONS_OFFSET..],
        before_slot3[save::SLOT_PERSONS_OFFSET..]
    );

    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    save::import_original(&mut host, CLIENT, image.bytes()).unwrap();
    let mut reopened = save::read_original(&mut host, CLIENT).unwrap().unwrap();
    let mut restored = save::restore_game_state(
        &reopened,
        slot_idx,
        system,
        PatientUpdateHook::with_rolls(Rolls::with_seed(0x00C0_FFEE)),
    )
    .unwrap();
    assert_eq!(restored.day().day(), 14);
    assert_eq!(restored.week(), 3);
    assert_eq!(restored.passes(), 0);
    assert_eq!(restored.records(), game.records());

    // Advance active session state from the imported save.dat slot.
    let report = restored.pass().unwrap();
    assert_eq!(report.advanced, 1);
    assert_eq!(report.cooldowns, 1);
    let rec0_after_pass = restored.records().get(0).unwrap();
    assert_eq!(rec0_after_pass.word(patient::STEP).unwrap(), 3);
    assert_eq!(rec0_after_pass.word(patient::COOLDOWN).unwrap(), 3);

    let (change, autosave_slot) = restored.advance_day(&mut host, CLIENT).unwrap();
    assert_eq!(change.day, 15);
    assert_eq!(autosave_slot, Some(Slot::Autosave));
    assert_eq!(restored.week(), 0);

    // Export advanced state back into save.dat and confirm full slot coherence.
    reopened.export_game_state(slot_idx, &restored).unwrap();
    let updated_slot = reopened.decode_slot(slot_idx).unwrap();
    assert_eq!(updated_slot.day, 15);
    assert_eq!(updated_slot.week, 0);
    assert_eq!(updated_slot.funds, slot_template.funds);
    assert_eq!(updated_slot.commissions, slot_template.commissions);
    assert_eq!(
        updated_slot.records.get(0).unwrap().word(patient::STEP).unwrap(),
        3
    );
    assert_eq!(
        updated_slot
            .records
            .get(0)
            .unwrap()
            .word(patient::COOLDOWN)
            .unwrap(),
        3
    );
}

#[test]
fn prison_save_dat_game_state_negative_paths_fail_visibly_and_atomically() {
    let mut image = OriginalSaveDat::zeroed();
    let template = populated_slot_data();
    image.encode_slot(0, &template).unwrap();
    let snapshot_bytes = image.bytes().to_vec();

    let system = SystemTable::parse(&synthetic_system_dat()).unwrap();
    let mut game = GameState::new(
        system.clone(),
        PatientUpdateHook::with_rolls(Rolls::with_seed(1)),
    );
    game.start_campaign();
    let original_port = game.port_bytes();

    for bad_slot in [save::SAVE_DAT_SLOTS, save::SAVE_DAT_SLOTS + 5] {
        let err = image.slot_week(bad_slot).unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
        let err = image.decode_slot(bad_slot).unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
        let err = image.encode_slot(bad_slot, &template).unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
        let err = save::restore_game_state(
            &image,
            bad_slot,
            system.clone(),
            PatientUpdateHook::with_rolls(Rolls::with_seed(1)),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
        let err = save::load_original_slot(&image, bad_slot, &mut game).unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
        let err = save::export_original_slot(&mut image, bad_slot, &game).unwrap_err();
        assert!(format!("{err:#}").contains("0..21"), "{err:#}");
    }
    assert_eq!(game.port_bytes(), original_port);
    assert_eq!(image.bytes(), &snapshot_bytes[..]);

    let truncated_slot = vec![0u8; save::SLOT_BLOCK_BYTES - 1];
    assert!(
        format!("{:#}", SlotRecordData::decode(&truncated_slot).unwrap_err())
            .contains(&format!("{}", save::SLOT_BLOCK_BYTES))
    );
    let mut oversized_slot = vec![0u8; save::SLOT_BLOCK_BYTES + 1];
    assert!(
        format!(
            "{:#}",
            template.encode_into(&mut oversized_slot).unwrap_err()
        )
        .contains(&format!("{}", save::SLOT_BLOCK_BYTES))
    );
}

