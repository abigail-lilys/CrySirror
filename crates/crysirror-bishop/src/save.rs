// SPDX-License-Identifier: MIT
//! Bishop save data: the native container envelope and the Save mount policy.
//!
//! 02.1 measured the two shapes. `save/common.dat` is 40,123 B — a 32-byte
//! ASCII hex title constant (`10cff27e…`) plus a 40,091-byte body of entropy
//! 0.0423 with 118 non-zero bytes — and `save/no000`..`no026` (55,290–57,611 B)
//! open with the same prefix, which makes it a title constant rather than a
//! body hash. A slot then carries a `u32` at `+0x20` and UTF-16LE `2026/03/27`,
//! `13:15:36`, `map_base1b`, `place1_event_bar1` and `place4_event_bar2V`.
//!
//! Only that envelope is established. The body's field layout is not, so the
//! body is carried as opaque bytes (a slot written by the original engine
//! survives a read/write round trip unchanged) and a field-level read fails by
//! name ([`field_layout`]) instead of inventing offsets; the gap is registered
//! as `save body`.
//!
//! Writes go to the client's Save mount only — [`Mount::Save`], one atomic
//! blob per slot. The game directory stays read-only and no other mount is a
//! destination.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
    state::ClientId,
};

/// Bytes of the ASCII hex title constant that opens every native save file.
pub const PREFIX_LEN: usize = 32;
/// The shared-data file beside the slot files.
pub const COMMON_FILE: &str = "common.dat";
/// First slot number; slots are `no000`..`no026`.
pub const SLOT_FIRST: u32 = 0;
/// Last slot number observed in the sample.
pub const SLOT_LAST: u32 = 26;
/// Directory inside the Save mount, as the native layout spells it.
pub const SAVE_DIR: &str = "save";

/// One native save file: the established envelope plus the opaque body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveImage {
    pub prefix: [u8; PREFIX_LEN],
    pub body: Vec<u8>,
}

impl SaveImage {
    /// Parse one native file. A file that does not exceed the prefix, or whose
    /// prefix is not ASCII hex, fails by name.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() > PREFIX_LEN,
            "Bishop save is {PREFIX_LEN} bytes or shorter ({} bytes)",
            bytes.len()
        );
        ensure!(
            bytes[..PREFIX_LEN]
                .iter()
                .all(|byte| byte.is_ascii_hexdigit()),
            "Bishop save prefix is not ASCII hex"
        );
        let mut prefix = [0u8; PREFIX_LEN];
        prefix.copy_from_slice(&bytes[..PREFIX_LEN]);
        Ok(Self {
            prefix,
            body: bytes[PREFIX_LEN..].to_vec(),
        })
    }

    /// The bytes to write back: prefix then body, unchanged.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(PREFIX_LEN + self.body.len());
        bytes.extend_from_slice(&self.prefix);
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

/// `save/no###` as a Save-mount path. A slot outside `no000`..`no026` fails by
/// name rather than inventing a slot number.
pub fn slot_path(slot: u32) -> Result<VfsPath> {
    ensure!(
        (SLOT_FIRST..=SLOT_LAST).contains(&slot),
        "Bishop save slot {slot} is outside no{SLOT_FIRST:03}..=no{SLOT_LAST:03}"
    );
    Ok(VfsPath::new(Mount::Save, &format!("{SAVE_DIR}/no{slot:03}"))?)
}

/// `save/common.dat` as a Save-mount path.
pub fn common_path() -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, &format!("{SAVE_DIR}/{COMMON_FILE}"))?)
}

/// Read one slot from the client Save mount. A missing file is `None`; a short
/// or non-hex file fails by name without touching any live state.
pub fn read_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
) -> Result<Option<SaveImage>> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(
            SaveImage::parse(&bytes).with_context(|| format!("Bishop save slot {slot}"))?,
        )),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Write one slot, one atomic blob, to the client Save mount only.
pub fn write_slot(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
    image: &SaveImage,
) -> Result<()> {
    let path = slot_path(slot)?;
    let storage = host.storage(client)?;
    storage.write_atomic(&path, &image.to_bytes())?;
    Ok(())
}

/// The field table of a native save body.
///
/// 02.1 recovered the envelope, the body length and two sample strings, not
/// the field offsets, so this fails by name instead of reading invented ones.
/// Registration: `save body`.
pub fn field_layout(_body: &[u8]) -> Result<()> {
    bail!(
        "Bishop save body layout is not established: \
         02.1 measured the {PREFIX_LEN}-byte prefix and the body length, not the field offsets"
    )
}

// ---- rewritten save (design §02.10.10, owner ruling 2026-12-09) -------------
//
// **rewritten save — not a restoration.** The native container above is the
// original engine's shape and its body layout is unread.
// The save face below is the adapter's own, defined by design §02.10.10: a
// versioned session snapshot on the client Save mount. It preserves the
// session's script-variable table, program counter, current label, display
// line and title selection; it is not the original file format and cannot be
// loaded by the original engine.
//
// The container is `magic | schema | payload_len | checksum | payload` with an
// FNV-1a 32 checksum over the JSON payload. Every read validates the whole
// envelope before touching live state: a truncated file, a wrong magic, a
// schema this build does not implement, a length or checksum mismatch and a
// payload with unknown fields all fail by name. Writes go through
// `ClientStorage::write_atomic` (temporary file, fsync, rename), so a failed
// write leaves the previous slot untouched. Native `save/no###` files are
// never read or written by this path.

use crate::vm::{MessageLine, ScriptValue};
use serde::{Deserialize, Serialize};

/// Schema of the rewritten session snapshot (design §02.10.10).
pub const SNAPSHOT_SCHEMA: u32 = 1;
/// Adapter directory inside the client Save mount.
pub const REWRITE_DIR: &str = "bishop/rewrite";
/// Magic that opens every rewritten save.
pub const REWRITE_MAGIC: [u8; 8] = *b"BSXSAVE1";
/// Magic (8) + schema (4) + payload length (4) + checksum (4).
pub const REWRITE_HEADER_LEN: usize = 20;
/// Reads above this size are refused instead of admitted whole.
pub const MAX_SESSION_BYTES: usize = 4 << 20;

/// The scene a rewritten save was taken in.
///
/// Schema v1 is only produced in the Game scene (design §02.10.10.1); the
/// `Title` tag stays reserved so a future schema cannot silently reuse the
/// value. A snapshot carrying it is refused by name on load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedScene {
    Title,
    Game,
}

/// One displayed `0x1d` line carried by a save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedMessage {
    pub index: u32,
    pub variant: u8,
    pub character: Option<u32>,
    pub character_name: Option<String>,
    pub text: String,
    pub pc: u32,
}

impl SavedMessage {
    pub(crate) fn from_line(line: &MessageLine) -> Self {
        Self {
            index: line.index,
            variant: line.variant,
            character: line.character,
            character_name: line.character_name.clone(),
            text: line.text.clone(),
            pc: line.pc,
        }
    }

    pub(crate) fn to_line(&self) -> MessageLine {
        MessageLine {
            index: self.index,
            variant: self.variant,
            character: self.character,
            character_name: self.character_name.clone(),
            text: self.text.clone(),
            pc: self.pc,
        }
    }
}

/// The machine half of a session snapshot.
///
/// The field order follows `Machine`'s own live state. Restoring is
/// fail-closed against the freshly booted program: the variable count must
/// match the program's descriptor 6/7 table, `pc` and every return address
/// must be instruction boundaries, and a label id must name the same label as
/// the stored label name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineSession {
    pub pc: u64,
    pub label: Option<u32>,
    pub label_name: Option<String>,
    pub variables: Vec<Option<ScriptValue>>,
    pub registers: Vec<Option<ScriptValue>>,
    pub engine: Option<ScriptValue>,
    /// The `0x09` call frames' return addresses. Schema 1 carries the pcs and
    /// not the caller label word the native frame also holds, so a restored
    /// frame's label is unknown until the caller body's next `0x38` marker.
    pub return_stack: Vec<u64>,
    pub condition: Option<bool>,
    pub game_execution: bool,
    pub text_started: bool,
    pub message: Option<SavedMessage>,
    pub message_wait: bool,
}

/// One rewritten save slot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSnapshot {
    pub schema: u32,
    /// The host clock at the save, carried as evidence for the menu line.
    pub saved_at_ms: u64,
    pub scene: SavedScene,
    /// The title menu cursor at the save (the "title selection" of §02.10.10.1).
    pub title_cursor: usize,
    pub machine: MachineSession,
}

impl SessionSnapshot {
    pub fn from_machine(
        machine: &crate::vm::Machine,
        scene: SavedScene,
        title_cursor: usize,
        saved_at_ms: u64,
    ) -> Result<Self> {
        Ok(Self {
            schema: SNAPSHOT_SCHEMA,
            saved_at_ms,
            scene,
            title_cursor,
            machine: machine.session_state()?,
        })
    }
}

/// The adapter's slot path: `bishop/rewrite/no###` on the client Save mount.
pub fn rewrite_slot_path(slot: u32) -> Result<VfsPath> {
    ensure!(
        (SLOT_FIRST..=SLOT_LAST).contains(&slot),
        "Bishop rewritten save slot {slot} is outside no{SLOT_FIRST:03}..=no{SLOT_LAST:03}"
    );
    Ok(VfsPath::new(
        Mount::Save,
        &format!("{REWRITE_DIR}/no{slot:03}"),
    )?)
}

/// FNV-1a 32 over the payload.
fn checksum(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Encodes one snapshot with its envelope. The schema must be the one this
/// build writes; a snapshot from another schema is not written silently.
pub fn encode_session(snapshot: &SessionSnapshot) -> Result<Vec<u8>> {
    ensure!(
        snapshot.schema == SNAPSHOT_SCHEMA,
        "Bishop rewritten save schema {} != {SNAPSHOT_SCHEMA}; refusing to write it",
        snapshot.schema
    );
    let payload = serde_json::to_vec(snapshot).context("Bishop rewritten save payload")?;
    let payload_len = u32::try_from(payload.len()).context("Bishop rewritten save payload size")?;
    let mut bytes = Vec::with_capacity(REWRITE_HEADER_LEN + payload.len());
    bytes.extend_from_slice(&REWRITE_MAGIC);
    bytes.extend_from_slice(&SNAPSHOT_SCHEMA.to_le_bytes());
    bytes.extend_from_slice(&payload_len.to_le_bytes());
    bytes.extend_from_slice(&checksum(&payload).to_le_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

/// Decodes one snapshot, validating every envelope field before the payload is
/// trusted. Any deviation fails by name; nothing here reads live state.
pub fn decode_session(bytes: &[u8]) -> Result<SessionSnapshot> {
    ensure!(
        bytes.len() <= MAX_SESSION_BYTES,
        "Bishop rewritten save is {} B, above the {MAX_SESSION_BYTES}-B limit",
        bytes.len()
    );
    ensure!(
        bytes.len() >= REWRITE_HEADER_LEN,
        "Bishop rewritten save is {} B, shorter than the {REWRITE_HEADER_LEN}-B envelope",
        bytes.len()
    );
    ensure!(
        bytes[..8] == REWRITE_MAGIC,
        "Bishop rewritten save magic is not `{}`",
        String::from_utf8_lossy(&REWRITE_MAGIC)
    );
    let schema = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes"));
    ensure!(
        schema == SNAPSHOT_SCHEMA,
        "Bishop rewritten save schema {schema} != {SNAPSHOT_SCHEMA}; this build writes and reads \
         only schema {SNAPSHOT_SCHEMA}"
    );
    let payload_len = u32::from_le_bytes(bytes[12..16].try_into().expect("four bytes")) as usize;
    ensure!(
        payload_len == bytes.len() - REWRITE_HEADER_LEN,
        "Bishop rewritten save payload length {payload_len} != {}",
        bytes.len() - REWRITE_HEADER_LEN
    );
    let stored = u32::from_le_bytes(bytes[16..20].try_into().expect("four bytes"));
    let payload = &bytes[REWRITE_HEADER_LEN..];
    ensure!(
        stored == checksum(payload),
        "Bishop rewritten save checksum 0x{stored:08x} != 0x{:08x} over the payload",
        checksum(payload)
    );
    let snapshot: SessionSnapshot = serde_json::from_slice(payload)
        .context("Bishop rewritten save payload is not a schema-1 session snapshot")?;
    ensure!(
        snapshot.schema == SNAPSHOT_SCHEMA,
        "Bishop rewritten save payload carries schema {} != {SNAPSHOT_SCHEMA}",
        snapshot.schema
    );
    Ok(snapshot)
}

/// Reads one rewritten slot: `None` when the file does not exist, a named
/// error for an unreadable or invalid file.
pub fn read_session(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
) -> Result<Option<SessionSnapshot>> {
    let path = rewrite_slot_path(slot)?;
    let storage = host.storage(client)?;
    match storage.read(&path) {
        Ok(bytes) => Ok(Some(decode_session(&bytes).with_context(|| {
            format!("Bishop rewritten save slot no{slot:03}")
        })?)),
        Err(crysirror_core::Error::NotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Writes one rewritten slot through the shared atomic commit. The native
/// `save/no###` files are different paths and are never touched here.
pub fn write_session(
    host: &mut dyn HostServices,
    client: ClientId,
    slot: u32,
    snapshot: &SessionSnapshot,
) -> Result<()> {
    let path = rewrite_slot_path(slot)?;
    let bytes = encode_session(snapshot)?;
    let storage = host.storage(client)?;
    storage.write_atomic(&path, &bytes).with_context(|| {
        format!("Bishop rewritten save slot no{slot:03} write")
    })?;
    Ok(())
}

/// The lowest existing rewritten slot, for the title 读取 item.
///
/// Existence is the file being readable; a corrupt file still counts as a slot
/// so selecting it surfaces the named decode failure instead of silently
/// skipping it.
pub fn first_session_slot(host: &mut dyn HostServices, client: ClientId) -> Result<Option<u32>> {
    let storage = host.storage(client)?;
    for slot in SLOT_FIRST..=SLOT_LAST {
        let path = rewrite_slot_path(slot)?;
        match storage.read(&path) {
            Ok(_) => return Ok(Some(slot)),
            Err(crysirror_core::Error::NotFound) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::ScriptValue;
    use crysirror_core::service::ClientStorage;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// A Save mount whose writes can be made to fail, so the commit path's
    /// failure behaviour is observable: the previous slot must survive.
    #[derive(Default)]
    struct FaultStore {
        files: Mutex<BTreeMap<String, Vec<u8>>>,
        fail_writes: AtomicBool,
    }

    impl ClientStorage for FaultStore {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            assert_eq!(path.mount(), Mount::Save);
            self.files
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(crysirror_core::Error::NotFound)
        }

        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
            assert_eq!(path.mount(), Mount::Save);
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(crysirror_core::Error::Io(
                    "atomic write failed (synthetic)".to_owned(),
                ));
            }
            self.files
                .lock()
                .unwrap()
                .insert(path.relative().to_owned(), data.to_vec());
            Ok(())
        }

        fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
            self.files
                .lock()
                .unwrap()
                .remove(path.relative())
                .map(|_| ())
                .ok_or(crysirror_core::Error::NotFound)
        }

        fn list(&self, mount: Mount, _dir: &str) -> crysirror_core::Result<Vec<String>> {
            assert_eq!(mount, Mount::Save);
            Ok(self.files.lock().unwrap().keys().cloned().collect())
        }
    }

    struct FaultHost {
        store: Arc<FaultStore>,
    }

    impl crysirror_core::service::FileSystem for FaultHost {
        fn read(
            &mut self,
            _: ClientId,
            _: &VfsPath,
        ) -> crysirror_core::Result<Vec<u8>> {
            Err(crysirror_core::Error::NotFound)
        }

        fn write_atomic(
            &mut self,
            _: ClientId,
            _: &VfsPath,
            _: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
    }

    impl crysirror_core::service::HostServices for FaultHost {
        fn submit(
            &mut self,
            _: ClientId,
            _: &[crysirror_core::state::Command],
        ) -> crysirror_core::Result<()> {
            Ok(())
        }

        fn now_ms(&self) -> u64 {
            0
        }

        fn storage(
            &mut self,
            _: ClientId,
        ) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
            Ok(self.store.clone())
        }
    }

    const CLIENT: ClientId = ClientId(1);

    fn sample_snapshot() -> SessionSnapshot {
        SessionSnapshot {
            schema: SNAPSHOT_SCHEMA,
            saved_at_ms: 7,
            scene: SavedScene::Game,
            title_cursor: 0,
            machine: MachineSession {
                pc: 0x10,
                label: Some(1),
                label_name: Some("main".to_owned()),
                variables: vec![
                    Some(ScriptValue::Integer(3)),
                    Some(ScriptValue::Integer(-4)),
                ],
                registers: vec![None, Some(ScriptValue::Integer(9))],
                engine: None,
                return_stack: vec![0x20],
                condition: Some(true),
                game_execution: true,
                text_started: false,
                message: None,
                message_wait: false,
            },
        }
    }

    #[test]
    fn session_round_trip_carries_the_whole_state() {
        let snapshot = sample_snapshot();
        let bytes = encode_session(&snapshot).expect("the schema matches");
        assert_eq!(decode_session(&bytes).expect("the envelope decodes"), snapshot);
        let other = SessionSnapshot {
            schema: SNAPSHOT_SCHEMA + 1,
            ..snapshot
        };
        let error = format!("{:#}", encode_session(&other).unwrap_err());
        assert!(error.contains("save"), "{error}");
    }

    #[test]
    fn truncated_corrupt_and_wrong_magic_saves_fail_by_name() {
        let bytes = encode_session(&sample_snapshot()).expect("the schema matches");
        let mut corrupt = bytes.clone();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xff;
        let error = format!("{:#}", decode_session(&corrupt).unwrap_err());
        assert!(error.contains("checksum"), "{error}");
        assert!(error.contains("save"), "{error}");

        let error = format!(
            "{:#}",
            decode_session(&bytes[..bytes.len() - 1]).unwrap_err()
        );
        assert!(error.contains("payload length"), "{error}");

        let mut magic = bytes.clone();
        magic[0] = b'X';
        let error = format!("{:#}", decode_session(&magic).unwrap_err());
        assert!(error.contains("magic"), "{error}");
    }

    #[test]
    fn failed_atomic_write_preserves_the_previous_slot() {
        let store = Arc::new(FaultStore::default());
        let mut host = FaultHost {
            store: Arc::clone(&store),
        };
        let first = sample_snapshot();
        write_session(&mut host, CLIENT, 0, &first).expect("the first slot commits");
        assert_eq!(
            read_session(&mut host, CLIENT, 0).expect("read").as_ref(),
            Some(&first)
        );

        store.fail_writes.store(true, Ordering::SeqCst);
        let mut second = first.clone();
        second.saved_at_ms = 99;
        let error = format!(
            "{:#}",
            write_session(&mut host, CLIENT, 0, &second).unwrap_err()
        );
        assert!(error.contains("atomic write failed"), "{error}");
        assert!(error.contains("save"), "{error}");
        assert_eq!(
            read_session(&mut host, CLIENT, 0).expect("read").as_ref(),
            Some(&first),
            "a failed commit leaves the previous slot untouched"
        );
    }

    #[test]
    fn native_save_image_round_trips_unchanged() {
        let mut bytes = vec![b'a'; PREFIX_LEN];
        bytes.extend_from_slice(&[0, 1, 2, 3]);
        let image = SaveImage::parse(&bytes).expect("the prefix is ASCII hex");
        assert_eq!(image.to_bytes(), bytes);
        let error = format!("{:#}", field_layout(&image.body).unwrap_err());
        assert!(error.contains("save body"), "{error}");
    }
}
