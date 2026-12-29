// SPDX-License-Identifier: MPL-2.0
//! The save stream: the native `0x28`-byte header, the native body prefix and
//! the port's structured record behind it.
//!
//! `LoadSaveManager` (`root.getLoadSaveManager`, handler `0x4267C0`) serializes
//! the session with one writer pair: `0x416EC0` writes the header and the
//! session words, `0x417690` writes the map/list block, and `0x4171C0` reads a
//! stream back (`0x417F60` restores the prefix). `0x416DF0` is the file writer:
//! it builds a `0x300000`-byte memory stream, calls the script global
//! `ScriptCall_Save(path)` through the script engine before serializing, writes
//! the stream with `0x496DC0`, and records the opened file in `[0x4FD450]` /
//! `[0x502FB4]+0x571CC`. `setTemporaryInterruptionData` (`0x446A30`) is the
//! same serializer into a `0x3700000`-byte buffer it keeps at
//! `[0x502FB4]+0x2C8` (length) and `+0x2CC` (data), which the script-error path
//! hands back to the reader.
//!
//! # The header (`0x416EE4..0x416F62`, one `0x28`-byte block)
//!
//! | offset | bytes |
//! | --- | --- |
//! | `0x00` | `SAVS`: `0x416EEA..0x416F11` take one byte out of every UTF-16 unit of the literal at `0x4E2574` |
//! | `0x04` | the project record's first sixteen bytes, `[[0x503270]..+0xF]` (`0x416F1D`) |
//! | `0x14` | the session's sixteen-byte save stamp, `[0x502FB4]+0x571EC` (`0x416F39`); `0x496A80` fills it with a `SYSTEMTIME` from `GetLocalTime` (`0x4C50FC`) |
//! | `0x24` | `u32 0x524`, the writing build's version (`0x416F31`) |
//!
//! The reader takes the same `0x28` bytes in one block (`0x4171E2`), compares
//! the magic against the same literal (`0x417F7F` → `0x4918D0`, mode 0, table
//! index 1), and, only when `header+0x24 >= 0x455`, compares `header+0x04..+0x14`
//! with the project's first sixteen bytes (`0x417204`, `0x417215`); a stream
//! below that version skips the compare instead of failing it. `0x417268`
//! copies the stamp back into `[0x502FB4]+0x571EC`.
//!
//! # The body prefix (`0x417690`, read back by `0x417FD4..0x41802B`)
//!
//! | body offset | field |
//! | --- | --- |
//! | `0x00` | `u32` map id (`0x4176AE`; the reader stores it at `[0x502FB4]+0`) |
//! | `0x04` | `u32` step (`0x4176BD`) |
//! | `0x08` | `u32` `[0x503178]`, the elapsed play time in milliseconds (`0x4176A8`) |
//! | `0x0C` | `u32` `[0x502FB4]+0x4`, the difficulty id (`0x417FF4`) |
//! | `0x10` | `u32` `[0x502FB4]+0x8`, zero when `step == 6` (`0x417FFA`) |
//! | `0x14` | `u32` `[0x502FB4]+0xC`, zero when `step == 6` (`0x418007`) |
//! | `0x18` | `u32` `[0x502FB4]+0x10` (`0x418014`) |
//! | `0x1C` | `u32` `[0x502FB4]+0x14` (`0x418021`) |
//! | `0x20` | the custom object's text: `u32` byte count, then that many UTF-16LE bytes including the terminator; `0` for a null object (`0x41773A..0x417793`) |
//! | `0x24` | `0x190` bytes copied verbatim from `[0x502FB4]+0x18` (`0x4177B5`, `0x418125`) |
//! | ... | `u32 [0x503118]` (the session random state), then the `+0x1FC`/`+0x200` lists, the six `+0x224..+0x238` lists, `[0x502FEC]` and two writers on `+0x240`, all through `0x4966D0` |
//!
//! and after that, back in `0x416EC0`: two flags (`0x416FB9`, `0x41702A`; the
//! second lands in `[0x502FB4]+0x4F1DC`), `[0x502FB4]+0x4F1E0`,
//! `+0x56FA4`, the five map words `+0x250..+0x260`, the nine map-state words
//! `+0x268..+0x288`, the installed record's `+0x8` id and eight
//! `+0x294..+0x2B0` lists.
//!
//! `0x4966D0` is the list writer those groups share: it writes the list's node
//! count, then each node's `+8` word, then calls the node's own `+4` writer.
//! The grammar of those records is per-list (the session's units, parties and
//! item tables are native heap objects, not this port's state), so a byte-level
//! native body is not reproduced here.
//!
//! # The port record
//!
//! A port save keeps the native header and the native body prefix, then writes
//! its own record where the native difficulty word would be:
//!
//! | body offset | field |
//! | --- | --- |
//! | `0x00..0x0C` | the native prefix: map id, step, elapsed play time |
//! | `0x0C` | `PSV1`, the port record magic |
//! | `0x10` | `u32` schema (`1`) |
//! | `0x14` | `u32` JSON payload byte count |
//! | `0x18` | `u32` FNV-1a 32 over the payload |
//! | `0x1C` | the JSON payload |
//!
//! The payload carries the state the port holds as one typed object
//! ([`SaveState`]): the map facts, scene, elapsed play time, difficulty, gold,
//! bonus, turn count, the custom object the save screen passes, the variable,
//! global-switch and environment tables, and the unit/party lists. Every field
//! is read back by name; a stream with the wrong magic, schema, length,
//! checksum or an unknown field fails by name before any live state is touched.
//! A native record (the `0x4966D0` list grammar) is refused at the magic rather
//! than skipped or guessed, and a port record is not readable by the original
//! engine.
//!
//! Two header fields have no source in this port yet, and both are named rather
//! than guessed:
//!
//! * the fingerprint is sixteen zero bytes because the project record itself is
//!   not decoded; the reader compares against
//!   the same sixteen bytes, so a native stream is refused rather than misread;
//! * the save stamp is the host's monotonic millisecond clock in its first
//!   eight bytes (`HostServices::now_ms`), because the shared host services
//!   expose no wall-clock date; `0x496A80` writes a `SYSTEMTIME` instead. The
//!   stamp is evidence only: the entry screens do not read it, and the reader
//!   restores whatever bytes a stream carries.

use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices},
    state::ClientId,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// The four ASCII bytes the header starts with (`0x416EEA..0x416F11`).
pub const MAGIC: [u8; 4] = *b"SAVS";

/// The header's length; the reader consumes it in one block (`0x4171E2`).
pub const HEADER_LEN: usize = 0x28;

/// The version word `0x416F31` writes at header `+0x24` (`0x524` = 1.316).
pub const VERSION: u32 = 0x524;

/// The reader's fingerprint gate (`0x417204`): below this the sixteen bytes are
/// skipped instead of compared.
pub const MIN_VERSION: u32 = 0x455;

/// The native body prefix's length: map id, step and elapsed play time.
pub const PREFIX_LEN: usize = 0x0C;

/// The record magic the port writes at body `+0x0C`, where the native body
/// carries the difficulty id. A native body is refused at this word.
pub const RECORD_MAGIC: [u8; 4] = *b"PSV1";

/// The record schema this build writes and reads.
pub const RECORD_SCHEMA: u32 = 1;

/// The record envelope's length: the native prefix, the magic, the schema, the
/// payload length and the checksum.
pub const RECORD_HEADER_LEN: usize = PREFIX_LEN + 4 + 4 + 4 + 4;

/// Reads above this size are refused instead of admitted whole. A save carries
/// tables and a custom object, not assets.
pub const MAX_RECORD_BYTES: usize = 8 << 20;

/// The first numbered slot; the scan loops `0..0x63` (`0x41A1F4`).
pub const SLOT_FIRST: u32 = 0;
/// Slot count: `0x41A1F4` stops at `0x63`, and `DefineControl`'s stock maximum
/// is 50 with an engine ceiling of 99.
pub const SLOT_COUNT: u32 = 99;

/// The interruption file's name (`0x41A670` builds it).
pub const INTERRUPTION_FILE: &str = "interruption.sav";

/// The first scene type `setTemporaryInterruptionData` accepts (`0x446A4F`:
/// `scene - 0x14 <= 0xC33C`).
pub const RANGE_FIRST_SCENE: i32 = 0x14;

/// The last scene type that arm accepts (`0x14 + 0xC33C`).
pub const RANGE_LAST_SCENE: i32 = 0xC350;

/// The three named scene types the setter also accepts (`0x446A40..0x446A4D`):
/// `BATTLESETUP` (3), the event scene (4) and `REST` (6).
pub const NAMED_SCENES: [i32; 3] = [3, 4, 6];

/// `SceneType.REST` (`constants\constants-enumeratedtype.js`): a complete save
/// has no map, and `isCompleteFile()` is this scene.
pub const REST_SCENE: u32 = 6;

thread_local! {
    /// `[0x503178]`: the elapsed play time in milliseconds. `0x44E02C` adds the
    /// frame's delta every frame and `0x4164E9` clears it when a new meta
    /// session starts.
    static ELAPSED_MS: Cell<u32> = const { Cell::new(0) };
    /// `[0x502FB4]+0x571EC`: the sixteen-byte save stamp.
    static STAMP: Cell<[u8; 16]> = const { Cell::new([0; 16]) };
    /// `[0x502FB4]+0x571C4`: the slot the last save or load used, answered by
    /// `ExternalData.getActiveSaveFileIndex`.
    static ACTIVE_INDEX: Cell<u32> = const { Cell::new(0) };
    /// `[0x502FB4]+0x2CC` (the pointer) and `+0x2C8` (its length): the stream
    /// `setTemporaryInterruptionData` keeps for the script-error restart.
    static INTERRUPTION: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    /// A loaded record the adapter still has to install (map and scene). It is
    /// set from the script call and taken at the next frame boundary, because
    /// the restore runs `ScriptCall_Retry`/`changeScene` outside the member
    /// call that loaded the record.
    static PENDING_RESTORE: RefCell<Option<SaveState>> = const { RefCell::new(None) };
    /// The folder scan `0x41A100` caches at `[[0x502FB4]+0x56F94]`. Invalidated
    /// by every slot write, copy, delete and by the two sync members.
    static SCAN_CACHE: RefCell<Option<(ClientId, ScanCache)>> = const { RefCell::new(None) };
}

/// Clear the session cells a new host starts from: no elapsed time, a zero
/// stamp, no stored stream, no pending restore and no folder cache.
pub fn reset() {
    ELAPSED_MS.with(|cell| cell.set(0));
    STAMP.with(|cell| cell.set([0; 16]));
    ACTIVE_INDEX.with(|cell| cell.set(0));
    INTERRUPTION.with(|slot| *slot.borrow_mut() = None);
    PENDING_RESTORE.with(|slot| *slot.borrow_mut() = None);
    SCAN_CACHE.with(|slot| *slot.borrow_mut() = None);
}

/// Add one frame's elapsed milliseconds to `[0x503178]` (`0x44E02C`).
pub fn add_elapsed(delta_ms: u32) {
    ELAPSED_MS.with(|cell| cell.set(cell.get().saturating_add(delta_ms)));
}

/// `[0x503178]` as the writer reads it (`0x4176A8`).
pub fn elapsed_ms() -> u32 {
    ELAPSED_MS.with(Cell::get)
}

/// Restore `[0x503178]` from a stream (`0x417FD4` stores the word).
pub fn set_elapsed(ms: u32) {
    ELAPSED_MS.with(|cell| cell.set(ms));
}

/// `0x4164E9`: a new meta session starts at zero elapsed time.
pub fn clear_elapsed() {
    ELAPSED_MS.with(|cell| cell.set(0));
}

/// `[0x502FB4]+0x571C4`, the last save/load slot.
pub fn active_index() -> u32 {
    ACTIVE_INDEX.with(Cell::get)
}

/// Store the slot `saveFile`/`loadFile` opened (`0x4467CA`/`0x44683D`).
pub fn set_active_index(slot: u32) {
    ACTIVE_INDEX.with(|cell| cell.set(slot));
}

/// The stored stream's byte count, `[0x502FB4]+0x2C8`, or `None` when no stream
/// is stored (`0x446A30` leaves the cell null when the gate is closed).
pub fn interruption_len() -> Option<u32> {
    INTERRUPTION.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|bytes| u32::try_from(bytes.len()).unwrap_or(u32::MAX))
    })
}

/// The stored stream, `[0x502FB4]+0x2CC`.
pub fn interruption() -> Option<Vec<u8>> {
    INTERRUPTION.with(|slot| slot.borrow().clone())
}

/// Store a serialized stream the way `0x446AF6..0x446B0A` stores it: the
/// previous buffer is freed and the new one's length and bytes replace it.
pub fn store_interruption(bytes: Vec<u8>) {
    INTERRUPTION.with(|slot| *slot.borrow_mut() = Some(bytes));
}

/// The in-memory checkpoint as a save record, when one is stored and decodes.
pub fn interruption_state() -> Result<Option<SaveState>> {
    match interruption() {
        Some(bytes) => Ok(Some(decode_record(&bytes).map(|record| record.state)?)),
        None => Ok(None),
    }
}

/// A pending load the adapter has to install at the next frame boundary.
pub fn take_pending_restore() -> Option<SaveState> {
    PENDING_RESTORE.with(|slot| slot.borrow_mut().take())
}

/// Queue one decoded record for the adapter's map/scene install.
pub fn request_restore(state: SaveState) {
    PENDING_RESTORE.with(|slot| *slot.borrow_mut() = Some(state));
}

/// The scene types `setTemporaryInterruptionData` accepts (`0x446A3A..0x446A5D`).
pub fn savable_scene(scene_type: i32) -> bool {
    NAMED_SCENES.contains(&scene_type)
        || (RANGE_FIRST_SCENE..=RANGE_LAST_SCENE).contains(&scene_type)
}

/// The scene types `saveFile` accepts: the same set plus `2` and `5`
/// (`0x4467A3..0x4467C4`).
pub fn savable_file_scene(scene_type: i32) -> bool {
    matches!(scene_type, 2 | 5) || savable_scene(scene_type)
}

/// The header a `setTemporaryInterruptionData` call writes on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveHeader {
    /// Header `+0x04`: the project record's first sixteen bytes.
    pub fingerprint: [u8; 16],
    /// Header `+0x14`: the session's save stamp (`[0x502FB4]+0x571EC`).
    pub stamp: [u8; 16],
    /// Header `+0x24`: the writing build's version.
    pub version: u32,
}

impl SaveHeader {
    /// The project fingerprint this port knows: sixteen zero bytes, because the
    /// project record's `+0x00..+0x0F` is not decoded.
    /// Never a hash of anything else: a
    /// native stream is refused by the compare rather than accepted as this
    /// project's.
    pub const FINGERPRINT: [u8; 16] = [0; 16];

    /// The header `0x416EC0` writes: the magic, this project's fingerprint, the
    /// session stamp and the build version.
    pub fn current() -> Self {
        Self {
            fingerprint: Self::FINGERPRINT,
            stamp: STAMP.with(Cell::get),
            version: VERSION,
        }
    }

    /// Encode the `0x28` bytes in the writer's order (`0x416F46..0x416F5D`).
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..0x14].copy_from_slice(&self.fingerprint);
        out[0x14..0x24].copy_from_slice(&self.stamp);
        out[0x24..0x28].copy_from_slice(&self.version.to_le_bytes());
        out
    }

    /// Decode the `0x28` bytes with the reader's own gates: the magic always
    /// (`0x417F7F`), the fingerprint only from [`MIN_VERSION`] up (`0x417204`).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= HEADER_LEN,
            "srpgstudio: a save stream needs at least the {HEADER_LEN:#x}-byte header the reader \
             takes in one block at 0x4171E2; this one carries {} byte(s)",
            bytes.len()
        );
        ensure!(
            bytes[0..4] == MAGIC,
            "srpgstudio: this stream does not start with `SAVS` ({:02x?}); 0x417F7F compares those \
             four bytes through 0x4918D0 and a mismatch is the pre-versioned format's arm, which \
             the port does not implement",
            &bytes[0..4]
        );
        let mut fingerprint = [0u8; 16];
        fingerprint.copy_from_slice(&bytes[4..0x14]);
        let mut stamp = [0u8; 16];
        stamp.copy_from_slice(&bytes[0x14..0x24]);
        let version = u32::from_le_bytes([
            bytes[0x24],
            bytes[0x25],
            bytes[0x26],
            bytes[0x27],
        ]);
        if version >= MIN_VERSION {
            ensure!(
                fingerprint == Self::FINGERPRINT,
                "srpgstudio: the stream's project fingerprint ({fingerprint:02x?}) is not this \
                 project's ({:02x?}); the port's fingerprint is sixteen zero bytes because the \
                 project record's +0x00..+0x0F is not decoded, so a native stream is refused here rather than \
                 misread",
                Self::FINGERPRINT
            );
        }
        Ok(Self {
            fingerprint,
            stamp,
            version,
        })
    }
}

/// The three native body fields this port reads and writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    /// Body `+0x00`: the map id the script passes (`mapInfo.getId()`).
    pub map_id: u32,
    /// Body `+0x04`: the step the script passes (`root.getBaseScene()`).
    pub step: u32,
    /// Body `+0x08`: `[0x503178]`, the elapsed play time.
    pub elapsed_ms: u32,
}

impl Checkpoint {
    /// The native `0x0C`-byte body prefix.
    pub fn prefix(&self) -> [u8; PREFIX_LEN] {
        let mut out = [0u8; PREFIX_LEN];
        out[0..4].copy_from_slice(&self.map_id.to_le_bytes());
        out[4..8].copy_from_slice(&self.step.to_le_bytes());
        out[8..0x0C].copy_from_slice(&self.elapsed_ms.to_le_bytes());
        out
    }

    /// Read the three words from a body prefix.
    pub fn from_prefix(body: &[u8]) -> Result<Self> {
        ensure!(
            body.len() >= PREFIX_LEN,
            "srpgstudio: the save stream ends {} byte(s) into the body; the writer always emits \
             the {PREFIX_LEN:#x}-byte prefix",
            body.len()
        );
        Ok(Self {
            map_id: u32::from_le_bytes([body[0], body[1], body[2], body[3]]),
            step: u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
            elapsed_ms: u32::from_le_bytes([body[8], body[9], body[10], body[11]]),
        })
    }
}

/// The map facts a save record carries so the save screen can name and size the
/// map after a restart without the project map list being decoded first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveMap {
    /// The loader's `+8` index, which `mapInfo.getId()` answers.
    pub id: u32,
    /// `mapInfo.getName()`.
    pub name: String,
    /// `mapInfo.getMapWidth()`.
    pub width: u32,
    /// `mapInfo.getMapHeight()`.
    pub height: u32,
    /// `mapInfo.getChapterNumber()`.
    pub chapter: u32,
    /// `mapInfo.getMapType()`.
    pub map_type: u32,
}

/// The state one save record carries.
///
/// The envelope (header and prefix) repeats the four fields the native reader
/// consumes before it restores lists; the payload carries the rest of the
/// state by name so a reader never invents an offset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveState {
    /// This payload's schema; must equal [`RECORD_SCHEMA`].
    pub schema: u32,
    /// The map the save belongs to; `None` for a complete (`REST`) save.
    pub map: Option<SaveMap>,
    /// `SceneType` at the save (`root.getBaseScene()`), restored by `changeScene`.
    pub scene: u32,
    /// `[0x503178]` in milliseconds; the save screen shows seconds.
    pub elapsed_ms: u32,
    /// `MetaSession.getDifficulty()`, carried verbatim.
    pub difficulty: Value,
    /// `MetaSession.getGold()`.
    pub gold: i64,
    /// `MetaSession.getBonus()`.
    pub bonus: i64,
    /// The map turn count; the port has no turn counter yet, so a save writes
    /// the value its session holds (`0`).
    pub turn_count: u32,
    /// The save screen's custom object (`saveFile`'s fourth argument), carried
    /// verbatim so the detail window's leader/position marks survive a restart.
    pub custom: Value,
    /// `MetaSession.getVariableTable()`.
    pub variables: Value,
    /// `MetaSession.getGlobalSwitchTable()`.
    pub switches: Value,
    /// `MetaSession`'s default-environment table.
    pub environment: Value,
    /// The party/player units. No unit runtime is decoded yet, so the list is
    /// empty; the field exists so a future save does not change the schema.
    pub units: Vec<Value>,
    /// The allied units, empty for the same reason as [`Self::units`].
    pub party: Vec<Value>,
}

impl SaveState {
    /// A record with the port's new-session defaults: no map, scene 0, zero
    /// counters and empty tables. Callers overwrite the fields they hold.
    pub fn new() -> Self {
        Self {
            schema: RECORD_SCHEMA,
            map: None,
            scene: 0,
            elapsed_ms: 0,
            difficulty: Value::Object(Default::default()),
            gold: 0,
            bonus: 0,
            turn_count: 0,
            custom: Value::Object(Default::default()),
            variables: Value::Object(Default::default()),
            switches: Value::Object(Default::default()),
            environment: Value::Object(Default::default()),
            units: Vec::new(),
            party: Vec::new(),
        }
    }

    /// The record body prefix (`0x417690`).
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            map_id: self.map.as_ref().map_or(0, |map| map.id),
            step: self.scene,
            elapsed_ms: self.elapsed_ms,
        }
    }

    /// Encode header + prefix + the port record.
    pub fn encode(&self) -> Result<Vec<u8>> {
        ensure!(
            self.schema == RECORD_SCHEMA,
            "srpgstudio: save schema {} is not this build's {RECORD_SCHEMA}; refusing to write it",
            self.schema
        );
        let payload = serde_json::to_vec(self).context("srpgstudio: save payload")?;
        ensure!(
            payload.len() <= u32::MAX as usize,
            "srpgstudio: save payload is {} byte(s), above the u32 length field",
            payload.len()
        );
        ensure!(
            payload.len() + RECORD_HEADER_LEN <= MAX_RECORD_BYTES,
            "srpgstudio: save record is {} byte(s), above the {MAX_RECORD_BYTES}-byte limit",
            payload.len() + RECORD_HEADER_LEN
        );
        let mut out = Vec::with_capacity(HEADER_LEN + RECORD_HEADER_LEN + payload.len());
        out.extend_from_slice(&SaveHeader::current().encode());
        out.extend_from_slice(&self.checkpoint().prefix());
        out.extend_from_slice(&RECORD_MAGIC);
        out.extend_from_slice(&self.schema.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&checksum(&payload).to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

impl Default for SaveState {
    fn default() -> Self {
        Self::new()
    }
}

/// One decoded stream: the header the reader restores and the state behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedRecord {
    pub header: SaveHeader,
    pub state: SaveState,
}

/// FNV-1a 32 over the payload, the same function the port's other rewritten
/// save containers use.
pub fn checksum(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Encode one save record.
pub fn encode_record(state: &SaveState) -> Result<Vec<u8>> {
    state.encode()
}

/// Decode one record, validating the native header and every port field before
/// the payload is trusted. Nothing here changes live session state.
pub fn decode_record(bytes: &[u8]) -> Result<DecodedRecord> {
    ensure!(
        bytes.len() <= MAX_RECORD_BYTES,
        "srpgstudio: save stream is {} byte(s), above the {MAX_RECORD_BYTES}-byte limit",
        bytes.len()
    );
    let header = SaveHeader::decode(bytes)?;
    let body = &bytes[HEADER_LEN..];
    ensure!(
        body.len() >= RECORD_HEADER_LEN,
        "srpgstudio: the save stream ends {} byte(s) into the body; a port record needs the \
         {PREFIX_LEN:#x}-byte native prefix plus the record envelope ({RECORD_HEADER_LEN:#x})",
        body.len()
    );
    let checkpoint = Checkpoint::from_prefix(body)?;
    ensure!(
        body[PREFIX_LEN..PREFIX_LEN + 4] == RECORD_MAGIC,
        "srpgstudio: this stream's body starts with the native difficulty word, not the port \
         record magic `PSV1`; the native list grammar behind 0x4966D0 is not reproduced by this \
         port, so a native save is refused rather than misread"
    );
    let schema = u32::from_le_bytes([
        body[0x10], body[0x11], body[0x12], body[0x13],
    ]);
    ensure!(
        schema == RECORD_SCHEMA,
        "srpgstudio: save schema {schema} != {RECORD_SCHEMA}; this build writes and reads only \
         schema {RECORD_SCHEMA}"
    );
    let payload_len = u32::from_le_bytes([
        body[0x14], body[0x15], body[0x16], body[0x17],
    ]) as usize;
    let stored = u32::from_le_bytes([
        body[0x18], body[0x19], body[0x1A], body[0x1B],
    ]);
    let payload = &body[RECORD_HEADER_LEN..];
    ensure!(
        payload_len == payload.len(),
        "srpgstudio: save payload length {payload_len} != {} byte(s) present; the stream is \
         truncated or carries trailing bytes",
        payload.len()
    );
    ensure!(
        stored == checksum(payload),
        "srpgstudio: save checksum 0x{stored:08x} != 0x{:08x} over the payload; the record is \
         corrupt",
        checksum(payload)
    );
    let state: SaveState = serde_json::from_slice(payload)
        .context("srpgstudio: save payload is not a schema-1 state object")?;
    ensure!(
        state.schema == RECORD_SCHEMA,
        "srpgstudio: save payload carries schema {} != {RECORD_SCHEMA}",
        state.schema
    );
    ensure!(
        state.scene == checkpoint.step,
        "srpgstudio: save scene {} != prefix step {}; the envelope and payload disagree",
        state.scene,
        checkpoint.step
    );
    ensure!(
        state.elapsed_ms == checkpoint.elapsed_ms,
        "srpgstudio: save elapsed {} ms != prefix elapsed {} ms; the envelope and payload disagree",
        state.elapsed_ms,
        checkpoint.elapsed_ms
    );
    let payload_map_id = state.map.as_ref().map_or(0, |map| map.id);
    ensure!(
        payload_map_id == checkpoint.map_id,
        "srpgstudio: save map id {payload_map_id} != prefix map id {}; the envelope and payload \
         disagree",
        checkpoint.map_id
    );
    Ok(DecodedRecord { header, state })
}

/// `save%02d.sav` in the client's Save mount. The native path builder
/// `0x41A5A0` places the name under the game's `Save` folder; the Save mount is
/// that folder in the port.
pub fn slot_file_name(slot: u32) -> String {
    format!("save{slot:02}.sav")
}

/// `interruption.sav` in the client's Save mount (`0x41A670`).
pub fn interruption_file_name() -> &'static str {
    INTERRUPTION_FILE
}

/// The Save-mount path of a numbered slot.
pub fn slot_path(slot: u32) -> Result<VfsPath> {
    ensure!(
        (SLOT_FIRST..SLOT_COUNT).contains(&slot),
        "srpgstudio: save slot {slot} is outside {SLOT_FIRST}..{}",
        SLOT_COUNT - 1
    );
    Ok(VfsPath::new(Mount::Save, &slot_file_name(slot))?)
}

/// The Save-mount path of the interruption file.
pub fn interruption_path() -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, INTERRUPTION_FILE)?)
}

/// The stamp a save written at `now_ms` carries: the host's monotonic
/// millisecond clock in the first eight bytes. The native writer stores a
/// `SYSTEMTIME`; the shared host services expose no wall-clock date here, so the
/// port names its own convention instead of inventing calendar fields.
pub fn stamp_from_ms(now_ms: u64) -> [u8; 16] {
    let mut stamp = [0u8; 16];
    stamp[0..8].copy_from_slice(&now_ms.to_le_bytes());
    stamp
}

/// Set `[0x502FB4]+0x571EC` before a write.
pub fn set_stamp(stamp: [u8; 16]) {
    STAMP.with(|cell| cell.set(stamp));
}

/// The current stamp.
pub fn stamp() -> [u8; 16] {
    STAMP.with(Cell::get)
}

/// The metadata `getSaveFileInfo` answers for one slot. It is the native cached
/// record's script surface: the save screen reads `isCompleteFile`, the map,
/// scene, turn count, play time, difficulty and `custom`.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveFileInfo {
    pub slot: u32,
    /// The slot file exists and decoded.
    pub present: bool,
    /// `isCompleteFile()`: a `REST` save has no map.
    pub complete: bool,
    /// `getSceneType()`.
    pub scene: u32,
    /// `getMapInfo()`, `None` for a complete save or an empty slot.
    pub map: Option<SaveMap>,
    /// `getTurnCount()`.
    pub turn_count: u32,
    /// `getPlayTime()`, in seconds (`ContentRenderer.drawPlayTime` divides).
    pub play_time_seconds: u32,
    /// `getDifficulty()`'s carried object.
    pub difficulty: Value,
    /// The save screen's custom object.
    pub custom: Value,
}

impl SaveFileInfo {
    /// The empty record every slot below `DefineControl.getMaxSaveFileCount()`
    /// answers before a file is written (`0x41A196` zeroes the record).
    pub fn empty(slot: u32) -> Self {
        Self {
            slot,
            present: false,
            complete: false,
            scene: 0,
            map: None,
            turn_count: 0,
            play_time_seconds: 0,
            difficulty: Value::Object(Default::default()),
            custom: Value::Object(Default::default()),
        }
    }

    /// The record from one decoded state.
    pub fn from_state(slot: u32, state: &SaveState) -> Self {
        let complete = state.scene == REST_SCENE;
        Self {
            slot,
            present: true,
            complete,
            scene: state.scene,
            map: if complete { None } else { state.map.clone() },
            turn_count: state.turn_count,
            play_time_seconds: state.elapsed_ms / 1000,
            difficulty: state.difficulty.clone(),
            custom: state.custom.clone(),
        }
    }
}

/// The scan `0x41A100` caches: every slot that decoded, and the interruption
/// file's record.
#[derive(Debug, Clone, Default)]
struct ScanCache {
    slots: BTreeMap<u32, SaveFileInfo>,
    interruption_present: bool,
    interruption: Option<SaveFileInfo>,
}

fn invalidate(client: ClientId) {
    SCAN_CACHE.with(|slot| {
        let matches = slot
            .borrow()
            .as_ref()
            .is_some_and(|(cached, _)| *cached == client);
        if matches {
            *slot.borrow_mut() = None;
        }
    });
}

fn cached(client: ClientId) -> bool {
    SCAN_CACHE.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|(cached, _)| *cached == client)
    })
}

fn ensure_scan(host: &mut dyn HostServices, client: ClientId) -> Result<()> {
    if cached(client) {
        return Ok(());
    }
    let scan = scan(host, client)?;
    SCAN_CACHE.with(|slot| *slot.borrow_mut() = Some((client, scan)));
    Ok(())
}

/// One folder scan: slot files `save00.sav`.. and `interruption.sav`. A corrupt
/// file is not counted and answers as an empty slot, the way `0x41A380` leaves
/// a zeroed record for a failed parse; loading it still fails by name.
fn scan(host: &mut dyn HostServices, client: ClientId) -> Result<ScanCache> {
    let storage = host.storage(client)?;
    let names = storage
        .list(Mount::Save, "")
        .context("srpgstudio: the Save mount cannot be listed")?;
    let mut cache = ScanCache::default();
    for name in names {
        let base = name.rsplit('/').next().unwrap_or(name.as_str());
        let Some(slot) = slot_from_name(base) else {
            continue;
        };
        let path = slot_path(slot)?;
        match storage.read(&path) {
            Ok(bytes) => match decode_record(&bytes) {
                Ok(record) => {
                    cache
                        .slots
                        .insert(slot, SaveFileInfo::from_state(slot, &record.state));
                }
                Err(error) => {
                    log::warn!(
                        "srpgstudio: save slot {slot} ({}) is corrupt: {error:#}",
                        path.relative()
                    );
                }
            },
            Err(crysirror_core::Error::NotFound) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let path = interruption_path()?;
    match storage.read(&path) {
        Ok(bytes) => {
            cache.interruption_present = true;
            match decode_record(&bytes) {
                Ok(record) => {
                    cache.interruption =
                        Some(SaveFileInfo::from_state(SLOT_COUNT, &record.state));
                }
                Err(error) => {
                    log::warn!(
                        "srpgstudio: the interruption file ({}) is corrupt: {error:#}",
                        path.relative()
                    );
                }
            }
        }
        Err(crysirror_core::Error::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(cache)
}

fn slot_from_name(name: &str) -> Option<u32> {
    let digits = name.strip_prefix("save")?.strip_suffix(".sav")?;
    if digits.len() != 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let slot: u32 = digits.parse().ok()?;
    (slot < SLOT_COUNT).then_some(slot)
}

/// The number of slots that decoded, `getSaveFileCount` (`0x446890`).
pub fn slot_count(host: &mut dyn HostServices, client: ClientId) -> Result<usize> {
    ensure_scan(host, client)?;
    Ok(SCAN_CACHE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(0, |(_, scan)| scan.slots.len())
    }))
}

/// `getSaveFileInfo(index)` (`0x4468B0`). Every index below [`SLOT_COUNT`]
/// answers an object; an empty or corrupt slot answers [`SaveFileInfo::empty`].
pub fn slot_info(host: &mut dyn HostServices, client: ClientId, slot: u32) -> Result<SaveFileInfo> {
    ensure!(
        (SLOT_FIRST..SLOT_COUNT).contains(&slot),
        "srpgstudio: save slot {slot} is outside {SLOT_FIRST}..{}",
        SLOT_COUNT - 1
    );
    ensure_scan(host, client)?;
    let found = SCAN_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|(_, scan)| scan.slots.get(&slot).cloned())
    });
    Ok(found.unwrap_or_else(|| SaveFileInfo::empty(slot)))
}

/// `isInterruptionFileLoadable` (`0x446BD0`): the file exists.
pub fn interruption_exists(host: &mut dyn HostServices, client: ClientId) -> Result<bool> {
    ensure_scan(host, client)?;
    Ok(SCAN_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .is_some_and(|(_, scan)| scan.interruption_present)
    }))
}

/// `getInterruptionFileInfo` (`0x446C20`): the file's record, `None` when the
/// file is absent or did not decode.
pub fn interruption_file_info(
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Option<SaveFileInfo>> {
    ensure_scan(host, client)?;
    Ok(SCAN_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .and_then(|(_, scan)| scan.interruption.clone())
    }))
}

/// `syncSaveFile` (`0x41A100`): drop the cached scan and read the folder again.
pub fn sync_slots(host: &mut dyn HostServices, client: ClientId) -> Result<()> {
    invalidate(client);
    ensure_scan(host, client)?;
    Ok(())
}

/// `syncInterruptionFile` (`0x41A220`): drop the cached interruption record and
/// read it again.
pub fn sync_interruption(host: &mut dyn HostServices, client: ClientId) -> Result<()> {
    invalidate(client);
    ensure_scan(host, client)?;
    Ok(())
}

/// Read one slot's raw bytes; `None` when the file is absent.
pub fn read_slot_bytes(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
) -> Result<Option<Vec<u8>>> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("srpgstudio: {}", path.relative())),
    }
}

/// Read and decode one slot.
pub fn read_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
) -> Result<Option<DecodedRecord>> {
    match read_slot_bytes(host, client, slot)? {
        Some(bytes) => Ok(Some(decode_record(&bytes).with_context(|| {
            format!("srpgstudio: save slot {slot} ({})", slot_file_name(slot))
        })?)),
        None => Ok(None),
    }
}

/// Write one slot through the shared atomic commit. The encoding is decoded
/// back before the file is touched, so a wrong record never replaces a good
/// slot; the host's write contract leaves the previous bytes visible on a
/// failed write.
pub fn write_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
    state: &SaveState,
) -> Result<()> {
    let path = slot_path(slot)?;
    let bytes = encode_record(state)?;
    decode_record(&bytes).context("srpgstudio: the encoded save slot does not decode back")?;
    let storage = host.storage(client)?;
    commit(&*storage, &path, &bytes)?;
    invalidate(client);
    Ok(())
}

/// Copy one slot's bytes after validating both the source and the destination
/// index (`0x4468E0` copies with `CopyFileW`, which preserves the bytes).
pub fn copy_slot(host: &mut dyn HostServices, client: ClientId, source: u32, target: u32) -> Result<bool> {
    let source_path = slot_path(source)?;
    let target_path = slot_path(target)?;
    let storage = host.storage(client)?;
    let bytes = match storage.read(&source_path) {
        Ok(bytes) => bytes,
        Err(crysirror_core::Error::NotFound) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    decode_record(&bytes).with_context(|| {
        format!("srpgstudio: save slot {source} ({})", source_path.relative())
    })?;
    commit(&*storage, &target_path, &bytes)?;
    invalidate(client);
    Ok(true)
}

/// Delete one slot (`0x446950`). A missing file is not an error.
pub fn remove_slot(host: &mut dyn HostServices, client: ClientId, slot: u32) -> Result<()> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    match storage.remove(&path) {
        Ok(()) | Err(crysirror_core::Error::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    invalidate(client);
    Ok(())
}

/// Read the interruption file and decode it.
pub fn read_interruption(
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Option<DecodedRecord>> {
    let path = interruption_path()?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(decode_record(&bytes).with_context(|| {
            format!("srpgstudio: {}", path.relative())
        })?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write `interruption.sav` (`0x4469B0`).
pub fn write_interruption(
    host: &mut dyn HostServices,
    client: ClientId,
    state: &SaveState,
) -> Result<()> {
    let path = interruption_path()?;
    let bytes = encode_record(state)?;
    decode_record(&bytes).context("srpgstudio: the encoded interruption file does not decode back")?;
    let storage = host.storage(client)?;
    commit(&*storage, &path, &bytes)?;
    invalidate(client);
    Ok(())
}

/// Delete `interruption.sav` (`0x446B90`). A missing file is not an error.
pub fn remove_interruption(host: &mut dyn HostServices, client: ClientId) -> Result<()> {
    let path = interruption_path()?;
    let storage = host.storage(client)?;
    match storage.remove(&path) {
        Ok(()) | Err(crysirror_core::Error::NotFound) => {}
        Err(error) => return Err(error.into()),
    }
    invalidate(client);
    Ok(())
}

/// One atomic commit inside the Save mount: write a temporary file, then move
/// it into place. The shared storage's no-replace rename refuses an existing
/// target; that case falls back to the same capability's atomic replace (the
/// only replace primitive a provider must support), so a reader sees either the
/// old bytes or the new bytes, never a partial file.
fn commit(storage: &dyn ClientStorage, path: &VfsPath, bytes: &[u8]) -> Result<()> {
    let temp = VfsPath::new(Mount::Save, &format!("{}.tmp", path.relative()))?;
    storage
        .write_atomic(&temp, bytes)
        .with_context(|| format!("srpgstudio: {} write", temp.relative()))?;
    match storage.rename_no_replace(&temp, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            log::debug!(
                "srpgstudio: no-replace rename to {} is unavailable ({error}); using the atomic \
                 replace write",
                path.relative()
            );
            storage
                .write_atomic(path, bytes)
                .with_context(|| format!("srpgstudio: {} write", path.relative()))?;
            let _ = storage.remove(&temp);
            Ok(())
        }
    }
}

#[cfg(test)]
pub(crate) mod harness {
    //! A synthetic client store for the save tests: an in-memory Save mount with
    //! the same atomic write, no-replace rename and removal contract.

    use super::*;
    use crysirror_core::{
        service::{AssetReader, MemoryAssetReader},
        Result as CoreResult,
    };
    use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};

    /// One in-memory Save mount shared by the host and its storage handle.
    #[derive(Default)]
    pub struct MemoryStorage {
        pub files: Mutex<BTreeMap<String, Vec<u8>>>,
        pub fail_writes: AtomicBool,
    }

    impl MemoryStorage {
        pub fn insert(&self, relative: &str, bytes: &[u8]) {
            self.files
                .lock()
                .expect("the test store")
                .insert(relative.to_string(), bytes.to_vec());
        }
        pub fn get(&self, relative: &str) -> Option<Vec<u8>> {
            self.files
                .lock()
                .expect("the test store")
                .get(relative)
                .cloned()
        }
        pub fn names(&self) -> Vec<String> {
            self.files
                .lock()
                .expect("the test store")
                .keys()
                .cloned()
                .collect()
        }
    }

    impl ClientStorage for MemoryStorage {
        fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
            self.get(path.relative())
                .ok_or(crysirror_core::Error::NotFound)
        }
        fn open_read(&self, path: &VfsPath) -> CoreResult<Arc<dyn AssetReader>> {
            Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
        }
        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> CoreResult<()> {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(crysirror_core::Error::Io("the test store refuses writes".into()));
            }
            self.insert(path.relative(), data);
            Ok(())
        }
        fn rename_no_replace(&self, source: &VfsPath, target: &VfsPath) -> CoreResult<()> {
            let mut files = self.files.lock().expect("the test store");
            if files.contains_key(target.relative()) {
                return Err(crysirror_core::Error::Io("the target exists".into()));
            }
            let bytes = files
                .remove(source.relative())
                .ok_or(crysirror_core::Error::NotFound)?;
            files.insert(target.relative().to_string(), bytes);
            Ok(())
        }
        fn remove(&self, path: &VfsPath) -> CoreResult<()> {
            self.files
                .lock()
                .expect("the test store")
                .remove(path.relative());
            Ok(())
        }
        fn list(&self, _mount: Mount, dir: &str) -> CoreResult<Vec<String>> {
            let prefix = if dir.is_empty() {
                String::new()
            } else {
                format!("{dir}/")
            };
            let names = self
                .names()
                .into_iter()
                .filter(|name| name.starts_with(&prefix))
                .collect();
            Ok(names)
        }
    }

    /// A host whose Save mount is the in-memory store above.
    pub struct Host {
        pub storage: Arc<MemoryStorage>,
        pub clock: u64,
    }

    impl Host {
        pub fn new() -> Self {
            Self {
                storage: Arc::new(MemoryStorage::default()),
                clock: 1_000,
            }
        }
        pub fn storage_handle(&self) -> Arc<dyn ClientStorage> {
            self.storage.clone()
        }
    }

    impl Default for Host {
        fn default() -> Self {
            Self::new()
        }
    }

    impl crysirror_core::service::FileSystem for Host {
        fn read(&mut self, _client: ClientId, path: &VfsPath) -> CoreResult<Vec<u8>> {
            self.storage_handle().read(path)
        }
        fn write_atomic(
            &mut self,
            _client: ClientId,
            path: &VfsPath,
            data: &[u8],
        ) -> CoreResult<()> {
            self.storage_handle().write_atomic(path, data)
        }
        fn remove(&mut self, _client: ClientId, path: &VfsPath) -> CoreResult<()> {
            self.storage_handle().remove(path)
        }
    }

    impl HostServices for Host {
        fn storage(&mut self, _client: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
            Ok(self.storage_handle())
        }
        fn submit(
            &mut self,
            _client: ClientId,
            _commands: &[crysirror_core::state::Command],
        ) -> CoreResult<()> {
            Ok(())
        }
        fn now_ms(&self) -> u64 {
            self.clock
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::harness::Host;

    fn state() -> SaveState {
        SaveState {
            schema: RECORD_SCHEMA,
            map: Some(SaveMap {
                id: 7,
                name: "Synthetic Map".to_string(),
                width: 20,
                height: 15,
                chapter: 3,
                map_type: 0,
            }),
            scene: 4,
            elapsed_ms: 123_456,
            difficulty: serde_json::json!({"id": 2, "name": "Normal"}),
            gold: 900,
            bonus: 12,
            turn_count: 4,
            custom: serde_json::json!({"leaderName": "A", "playerArrayX": [1]}),
            variables: serde_json::json!({"1": 5}),
            switches: serde_json::json!({"2": true}),
            environment: serde_json::json!({"0": 0}),
            units: Vec::new(),
            party: Vec::new(),
        }
    }

    /// The header's field offsets, byte for byte: `SAVS`, sixteen fingerprint
    /// bytes, sixteen stamp bytes, the version word (`0x416F46..0x416F5D`).
    #[test]
    fn srpg_save_header_lays_out_the_writers_fields() {
        let header = SaveHeader {
            fingerprint: [7; 16],
            stamp: [9; 16],
            version: VERSION,
        };
        let bytes = header.encode();
        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(&bytes[0..4], b"SAVS");
        assert_eq!(&bytes[4..0x14], &[7; 16]);
        assert_eq!(&bytes[0x14..0x24], &[9; 16]);
        assert_eq!(
            u32::from_le_bytes([bytes[0x24], bytes[0x25], bytes[0x26], bytes[0x27]]),
            VERSION
        );
        let error = SaveHeader::decode(&bytes).expect_err("a foreign fingerprint must not decode");
        assert!(format!("{error:#}").contains("fingerprint"), "{error:#}");
        let own = SaveHeader {
            fingerprint: SaveHeader::FINGERPRINT,
            stamp: [9; 16],
            version: VERSION,
        };
        let read = SaveHeader::decode(&own.encode()).expect("the writer's own header reads back");
        assert_eq!(read, own);
    }

    /// A stream whose magic is not `SAVS` fails by name instead of being read.
    #[test]
    fn srpg_save_stream_without_the_magic_fails_by_name() {
        let mut bytes = SaveHeader::current().encode().to_vec();
        bytes[0] = b'X';
        let error = SaveHeader::decode(&bytes).expect_err("a foreign magic must not decode");
        let text = format!("{error:#}");
        assert!(text.contains("SAVS"), "{text}");
    }

    /// The fingerprint gate applies from `0x455` up and is skipped below it
    /// (`0x417204`).
    #[test]
    fn srpg_save_fingerprint_gate_follows_the_version() {
        let mut header = SaveHeader {
            fingerprint: [1; 16],
            stamp: [0; 16],
            version: MIN_VERSION,
        };
        let error = SaveHeader::decode(&header.encode()).expect_err("a foreign fingerprint fails");
        assert!(format!("{error:#}").contains("fingerprint"), "{error:#}");
        header.version = MIN_VERSION - 1;
        assert!(
            SaveHeader::decode(&header.encode()).is_ok(),
            "below the gate the reader skips the compare instead of failing it"
        );
    }

    /// The three native prefix fields come back with their own values.
    #[test]
    fn srpg_save_checkpoint_round_trips_the_prefix() {
        let checkpoint = Checkpoint {
            map_id: 17,
            step: 3,
            elapsed_ms: 1_234,
        };
        let prefix = checkpoint.prefix();
        assert_eq!(&prefix[0..4], &17u32.to_le_bytes());
        assert_eq!(&prefix[4..8], &3u32.to_le_bytes());
        assert_eq!(&prefix[8..], &1_234u32.to_le_bytes());
        assert_eq!(Checkpoint::from_prefix(&prefix).expect("the prefix"), checkpoint);
    }

    /// A full state round-trips: map, scene, counters, tables and custom object.
    #[test]
    fn srpg_save_record_round_trips_the_state() {
        reset();
        set_stamp(stamp_from_ms(4_242));
        let state = state();
        let bytes = encode_record(&state).expect("the state encodes");
        assert_eq!(&bytes[0..4], b"SAVS");
        assert_eq!(&bytes[HEADER_LEN..HEADER_LEN + 4], &7u32.to_le_bytes());
        assert_eq!(&bytes[HEADER_LEN + 4..HEADER_LEN + 8], &4u32.to_le_bytes());
        assert_eq!(
            &bytes[HEADER_LEN + 8..HEADER_LEN + 12],
            &123_456u32.to_le_bytes()
        );
        assert_eq!(
            &bytes[HEADER_LEN + PREFIX_LEN..HEADER_LEN + PREFIX_LEN + 4],
            &RECORD_MAGIC
        );
        let decoded = decode_record(&bytes).expect("the record decodes");
        assert_eq!(decoded.state, state);
        assert_eq!(decoded.header.stamp, stamp_from_ms(4_242));
        let info = SaveFileInfo::from_state(0, &decoded.state);
        assert!(info.present && !info.complete);
        assert_eq!(info.play_time_seconds, 123);
        assert_eq!(info.map.as_ref().map(|map| map.id), Some(7));
    }

    /// A native body (no port magic) is refused by name rather than skipped.
    #[test]
    fn srpg_save_native_body_is_refused_by_name() {
        let state = state();
        let mut bytes = state.encode().expect("the state encodes");
        // Put the native difficulty word where the port magic sits.
        bytes[HEADER_LEN + PREFIX_LEN..HEADER_LEN + PREFIX_LEN + 4]
            .copy_from_slice(&2u32.to_le_bytes());
        let error = decode_record(&bytes).expect_err("a native body must not decode");
        let text = format!("{error:#}");
        assert!(text.contains("PSV1"), "{text}");
        assert!(text.contains("0x4966D0"), "{text}");
    }

    /// A wrong checksum fails before the payload is parsed.
    #[test]
    fn srpg_save_record_rejects_a_wrong_checksum() {
        let mut bytes = state().encode().expect("the state encodes");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        let error = decode_record(&bytes).expect_err("a corrupt payload must not decode");
        assert!(format!("{error:#}").contains("checksum"), "{error:#}");
    }

    /// A truncated record fails by name.
    #[test]
    fn srpg_save_record_rejects_truncation() {
        let mut bytes = state().encode().expect("the state encodes");
        bytes.truncate(HEADER_LEN + RECORD_HEADER_LEN + 2);
        let error = decode_record(&bytes).expect_err("a truncated payload must not decode");
        let text = format!("{error:#}");
        assert!(text.contains("payload length"), "{text}");
        bytes.truncate(HEADER_LEN + 4);
        let error = decode_record(&bytes).expect_err("a truncated body must not decode");
        assert!(format!("{error:#}").contains("record envelope"), "{error:#}");
    }

    /// Trailing bytes are a length mismatch, not silently ignored.
    #[test]
    fn srpg_save_record_rejects_trailing_bytes() {
        let mut bytes = state().encode().expect("the state encodes");
        bytes.push(0);
        let error = decode_record(&bytes).expect_err("trailing bytes must not decode");
        assert!(format!("{error:#}").contains("trailing"), "{error:#}");
    }

    /// The record envelope and payload must agree on the scene, time and map.
    #[test]
    fn srpg_save_record_rejects_an_inconsistent_envelope() {
        let mut state = state();
        state.scene = 6;
        let mut bytes = state.encode().expect("the state encodes");
        // Rewrite the prefix step so it disagrees with the payload's scene.
        bytes[HEADER_LEN + 4..HEADER_LEN + 8].copy_from_slice(&4u32.to_le_bytes());
        let error =
            decode_record(&bytes).expect_err("a mismatched scene must not decode");
        assert!(format!("{error:#}").contains("scene"), "{error:#}");
    }

    /// Slot names and bounds follow `save%02d.sav` and the 99-slot ceiling.
    #[test]
    fn srpg_save_slot_names_and_bounds() {
        assert_eq!(slot_file_name(0), "save00.sav");
        assert_eq!(slot_file_name(98), "save98.sav");
        assert_eq!(
            slot_path(7).expect("slot 7").relative(),
            "save07.sav"
        );
        assert!(slot_path(99).is_err(), "slot 99 is outside the scan");
        assert_eq!(slot_from_name("save00.sav"), Some(0));
        assert_eq!(slot_from_name("save98.sav"), Some(98));
        assert_eq!(slot_from_name("save099.sav"), None);
        assert_eq!(slot_from_name("save00.sav.tmp"), None);
        assert_eq!(slot_from_name("interruption.sav"), None);
        assert_eq!(interruption_file_name(), "interruption.sav");
    }

    /// A slot write is atomic: a failed write leaves the previous bytes.
    #[test]
    fn srpg_save_slot_write_is_atomic() {
        reset();
        let mut host = Host::new();
        let first = state();
        write_slot(&mut host, ClientId(1), 3, &first).expect("the first slot write");
        let stored = host.storage.get("save03.sav").expect("the slot file");
        assert_eq!(decode_record(&stored).expect("the stored record").state, first);
        assert!(
            !host.storage.files.lock().expect("the store").contains_key("save03.sav.tmp"),
            "the temporary file is moved or removed"
        );
        let mut second = state();
        second.gold = 1;
        host.storage.fail_writes.store(true, std::sync::atomic::Ordering::SeqCst);
        let error = write_slot(&mut host, ClientId(1), 3, &second)
            .expect_err("a failed write must report");
        assert!(format!("{error:#}").contains("refuses writes"), "{error:#}");
        let stored = host.storage.get("save03.sav").expect("the previous slot file");
        assert_eq!(
            decode_record(&stored).expect("the previous record").state,
            first,
            "a failed write leaves the previous slot untouched"
        );
        host.storage.fail_writes.store(false, std::sync::atomic::Ordering::SeqCst);
        write_slot(&mut host, ClientId(1), 3, &second).expect("the replacement write");
        let stored = host.storage.get("save03.sav").expect("the slot file");
        assert_eq!(decode_record(&stored).expect("the record").state, second);
    }

    /// The scan counts decodable slots and answers empty records for the rest.
    #[test]
    fn srpg_save_scan_counts_valid_slots_and_skips_corrupt_ones() {
        reset();
        let mut host = Host::new();
        write_slot(&mut host, ClientId(1), 0, &state()).expect("slot 0");
        write_slot(&mut host, ClientId(1), 4, &state()).expect("slot 4");
        host.storage.insert("save05.sav", b"not a save");
        assert_eq!(slot_count(&mut host, ClientId(1)).expect("the count"), 2);
        assert!(slot_info(&mut host, ClientId(1), 0).expect("slot 0 info").present);
        assert!(!slot_info(&mut host, ClientId(1), 5).expect("slot 5 info").present);
        assert!(!slot_info(&mut host, ClientId(1), 6).expect("slot 6 info").present);
    }

    /// Copy preserves the source bytes; delete removes the target only.
    #[test]
    fn srpg_save_copy_and_delete_follow_the_slots() {
        reset();
        let mut host = Host::new();
        write_slot(&mut host, ClientId(1), 1, &state()).expect("slot 1");
        assert!(copy_slot(&mut host, ClientId(1), 1, 2).expect("the copy"));
        assert_eq!(
            decode_record(&host.storage.get("save02.sav").expect("slot 2"))
                .expect("slot 2 decodes")
                .state,
            state()
        );
        assert!(!copy_slot(&mut host, ClientId(1), 9, 3).expect("a missing source"));
        remove_slot(&mut host, ClientId(1), 2).expect("the delete");
        assert!(host.storage.get("save02.sav").is_none());
        assert!(host.storage.get("save01.sav").is_some(), "the source stays");
        remove_slot(&mut host, ClientId(1), 2).expect("a missing delete is not an error");
    }

    /// The interruption file writes, reads, reports and deletes.
    #[test]
    fn srpg_save_interruption_file_round_trips() {
        reset();
        let mut host = Host::new();
        assert!(!interruption_exists(&mut host, ClientId(1)).expect("the existence"));
        assert!(interruption_file_info(&mut host, ClientId(1)).expect("the info").is_none());
        write_interruption(&mut host, ClientId(1), &state()).expect("the interruption write");
        assert!(interruption_exists(&mut host, ClientId(1)).expect("the existence"));
        let info = interruption_file_info(&mut host, ClientId(1))
            .expect("the info")
            .expect("the record");
        assert!(info.present);
        let decoded = read_interruption(&mut host, ClientId(1))
            .expect("the interruption read")
            .expect("the record");
        assert_eq!(decoded.state, state());
        remove_interruption(&mut host, ClientId(1)).expect("the interruption delete");
        assert!(!interruption_exists(&mut host, ClientId(1)).expect("the existence"));
    }

    /// Corrupt files fail by name on load and never replace a good slot.
    #[test]
    fn srpg_save_load_rejects_a_corrupt_slot() {
        reset();
        let mut host = Host::new();
        write_slot(&mut host, ClientId(1), 0, &state()).expect("slot 0");
        let mut bad_magic = [0u8; HEADER_LEN];
        bad_magic[0..4].copy_from_slice(b"BAD!");
        host.storage.insert("save01.sav", &bad_magic);
        let error = read_slot(&mut host, ClientId(1), 1)
            .err()
            .expect("a corrupt slot must not load");
        assert!(format!("{error:#}").contains("SAVS"), "{error:#}");
        host.storage.insert("save02.sav", b"S A V S");
        let short = read_slot(&mut host, ClientId(1), 2)
            .err()
            .expect("a truncated slot must not load");
        assert!(format!("{short:#}").contains("0x28"), "{short:#}");
        assert!(read_slot(&mut host, ClientId(1), 0).expect("slot 0").is_some());
    }

    /// The in-memory interruption stream keeps its full record and resets.
    #[test]
    fn srpg_save_interruption_buffer_keeps_its_record() {
        reset();
        assert_eq!(interruption_len(), None);
        let bytes = encode_record(&state()).expect("the record");
        store_interruption(bytes.clone());
        assert_eq!(interruption_len(), Some(bytes.len() as u32));
        assert_eq!(interruption().as_deref(), Some(bytes.as_slice()));
        assert_eq!(
            interruption_state().expect("the checkpoint decodes"),
            Some(state())
        );
        reset();
        assert_eq!(interruption_len(), None);
        assert_eq!(elapsed_ms(), 0);
    }

    /// The setter's scene gate: types 3, 4, 6 and `[0x14, 0xC350]`
    /// (`0x446A40..0x446A5D`); `saveFile` also takes 2 and 5.
    /// `syncSaveFile`/`syncInterruptionFile` (`0x41A100`/`0x41A220`): each
    /// drops the cached folder scan and reads the Save mount again, so a file
    /// that appeared behind the cache is seen only after the sync.
    #[test]
    fn srpg_save_sync_members_rescan_the_mount() {
        reset();
        let mut host = Host::new();
        write_slot(&mut host, ClientId(1), 0, &state()).expect("slot 0");
        assert_eq!(
            slot_count(&mut host, ClientId(1)).expect("the cached count"),
            1
        );

        let bytes = encode_record(&state()).expect("the record");
        host.storage.insert(&slot_file_name(1), &bytes);
        assert_eq!(
            slot_count(&mut host, ClientId(1)).expect("the cached count"),
            1,
            "the scan is cached until a sync member drops it"
        );
        sync_slots(&mut host, ClientId(1)).expect("the sync");
        assert_eq!(
            slot_count(&mut host, ClientId(1)).expect("the rescanned count"),
            2
        );

        assert!(!interruption_exists(&mut host, ClientId(1)).expect("the cached existence"));
        let bytes = encode_record(&state()).expect("the record");
        host.storage.insert(INTERRUPTION_FILE, &bytes);
        assert!(
            !interruption_exists(&mut host, ClientId(1)).expect("the cached existence"),
            "the interruption record is cached until a sync member drops it"
        );
        sync_interruption(&mut host, ClientId(1)).expect("the sync");
        assert!(interruption_exists(&mut host, ClientId(1)).expect("the rescanned existence"));
    }

    #[test]
    fn srpg_save_scene_gate_matches_the_setters_arms() {
        for scene in [3, 4, 6, 0x14, 0xC350] {
            assert!(savable_scene(scene), "scene {scene:#x} is savable");
        }
        for scene in [0, 1, 2, 5, 7, 0x13, 0xC351] {
            assert!(!savable_scene(scene), "scene {scene:#x} is not savable");
        }
        for scene in [2, 5] {
            assert!(savable_file_scene(scene), "saveFile takes scene {scene}");
        }
        assert!(!savable_file_scene(7));
    }
}
