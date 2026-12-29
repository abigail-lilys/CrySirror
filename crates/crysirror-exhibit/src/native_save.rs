// SPDX-License-Identifier: MPL-2.0
//! Original RLD v3 save slots of the 2011 resident and both late residents.
//!
//! Reverse evidence: 2011 `resident.dll` UxAdvSystem::saveEngine (0x52930),
//! loadEngine (0x52ab0), autoSave (0x5dac0), FCScenario write/read
//! (0x190ea0/0x191d30) and RetouchSaveDataControl (0x4de40..0x4f9a0); late
//! Vol. 1 saveEngine (0xd6590), loadEngine (0xcecf0), autoSave (0xbd880),
//! checkSaveData (0xbf880), saveJumpHistory (0xd6950) and
//! RetouchSaveDataControl (0xb7fc0..0xb99d0).
//!
//! Files live under the INI `USER_FOLDER`. Slot `n` of kind user, auto,
//! quick (and late scene) is `u<n>`, `a<n>`, `q<n>` (`s<n>`); each of the
//! first three kinds keeps an index `udb`/`adb`/`qdb` of `N_USAVE`,
//! `N_ASAVE` or `N_QSAVE` entries `{u32 DOS date/time key, FCString memo}`
//! that saveNotify rewrites after every slot write (scene saves have none).
//! An FCString is `u32 length+1`, the bytes and a NUL.
//!
//! | Part | 2011 | Late |
//! | --- | --- | --- |
//! | Header | none | `0x8000`, `0`, protection mode, 4 protection words |
//! | FCReg | `"FCReg"`, N_REG, words | same |
//! | FCStrReg | `"FCStrReg"`, N_STRREG, strings | same |
//! | Scenario strings | two (empty; no resident writer) | same |
//! | CD-audio state | `u32` playing, `u32` flag, path (unused, zero) | same |
//! | Jump history | none | `u32 n`, `u32 52`, `n` x 64 bytes if R4 bit 23 |
//!
//! Before writing, saveEngine stamps the data version into R4 bits 8..15
//! (2011: 1; late: 2, bits 16..19 cleared, bit 23 = jump history). A load of
//! version 0 copies R29..R60 to R100..R131 (postLoadEngine). The late header
//! carries `SVDATA` protection (mode and a hash of `"GUID"` and the INI
//! GUID); only mode 0 is supported. RetouchCharacterManager::save writes
//! character strings only after RetouchAdvCharacter::enableNameSave, which
//! no resident or scenario DLL calls, so it adds nothing to FCStrReg.
//!
//! autoSave writes auto slot sreg 7 (0 when out of range), advances sreg 7
//! modulo N_ASAVE and flushes the system bank with S0 = 0. With a thumbnail
//! settings block (`tn.create` in `res\c\save.layout.rnf`) it also writes a
//! GYU screenshot `%id%` (`A00000`); CrySirror has no GYU encoder and writes
//! no thumbnail.
use crate::{
    profile::{Resident, Sources, setting_fields},
    registers::{Limits, Registers, Value},
    v1_save::{append_string, dos_key, optional, take_string, word_at, write_integer_bank},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{CivilTime, ClientStorage},
};

const LATE_HEADER: u32 = 0x8000;
const JUMP_HISTORY_BIT: i32 = 0x80_0000;
const MAX_JUMP_HISTORY: u32 = 1 << 16;

/// RetouchSaveDataControl kinds 0..3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    User,
    Auto,
    Quick,
    /// Late kind 3: no index and no range check (isValid returns true).
    Scene,
}

impl Kind {
    pub fn from_native(kind: i32, resident: Resident) -> Result<Self> {
        Ok(match kind {
            0 => Self::User,
            1 => Self::Auto,
            2 => Self::Quick,
            3 if resident.late() => Self::Scene,
            _ => bail!("invalid ExHibit {resident:?} save kind {kind}"),
        })
    }
    fn letter(self) -> char {
        match self {
            Self::User => 'u',
            Self::Auto => 'a',
            Self::Quick => 'q',
            Self::Scene => 's',
        }
    }
    fn index_name(self) -> Option<&'static str> {
        match self {
            Self::User => Some("udb"),
            Self::Auto => Some("adb"),
            Self::Quick => Some("qdb"),
            Self::Scene => None,
        }
    }
}

/// The INI `[setting]` fields RetouchSaveDataControl::create receives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Layout {
    resident: Resident,
    folder: String,
    counts: [usize; 3],
}

impl Layout {
    pub fn read(storage: &dyn ClientStorage, sources: &Sources, resident: Resident) -> Result<Self> {
        let reader = storage.open_read(&VfsPath::new(Mount::Asset, &sources.ini)?)?;
        Self::parse(&crysirror_resource::read_all(reader.as_ref(), 65536)?, resident)
    }

    pub fn parse(ini: &[u8], resident: Resident) -> Result<Self> {
        let fields = setting_fields(ini);
        let field = |key: &str| fields.get(key.as_bytes()).copied();
        let folder = field("user_folder").context("missing ExHibit USER_FOLDER")?;
        let folder = std::str::from_utf8(folder).context("non-ASCII ExHibit USER_FOLDER")?.replace('\\', "/");
        let folder = folder.trim_start_matches("./");
        ensure!(
            !folder.is_empty()
                && folder.split('/').filter(|p| !p.is_empty()).all(|p| p != ".." && p != "." && !p.contains(':'))
                && !folder.starts_with('/'),
            "invalid ExHibit USER_FOLDER"
        );
        let folder = if folder.ends_with('/') { folder.to_owned() } else { format!("{folder}/") };
        let count = |key: &str| -> Result<usize> {
            let n = crate::native_numbers::integer2011(field(key).with_context(|| format!("missing ExHibit {key}"))?);
            ensure!((0..=10000).contains(&n), "invalid ExHibit {key} {n}");
            Ok(n as usize)
        };
        if resident.late() {
            let protect = field("svdata").map(crate::native_numbers::integer2011).unwrap_or(0);
            ensure!(protect == 0, "unsupported ExHibit SVDATA save protection {protect}");
        }
        Ok(Self { resident, folder, counts: [count("n_usave")?, count("n_asave")?, count("n_qsave")?] })
    }

    /// isValid: index below the kind's count; late scene saves always pass.
    pub fn count(&self, kind: Kind) -> Option<usize> {
        match kind {
            Kind::User => Some(self.counts[0]),
            Kind::Auto => Some(self.counts[1]),
            Kind::Quick => Some(self.counts[2]),
            Kind::Scene => None,
        }
    }

    pub fn slot_path(&self, kind: Kind, index: i32) -> Result<VfsPath> {
        ensure!(kind != Kind::Scene || self.resident.late(), "ExHibit 2011 has no scene saves");
        let valid = match self.count(kind) {
            Some(n) => (0..n as i64).contains(&i64::from(index)),
            None => true,
        };
        ensure!(valid, "ExHibit {kind:?} save slot {index} out of range");
        Ok(VfsPath::new(Mount::Save, &format!("{}{}{index}", self.folder, kind.letter()))?)
    }

    pub fn index_path(&self, kind: Kind) -> Result<Option<VfsPath>> {
        kind.index_name()
            .map(|name| Ok(VfsPath::new(Mount::Save, &format!("{}{name}", self.folder))?))
            .transpose()
    }
}

/// saveEngine's register image: R4 receives the data version first.
pub(super) fn capture(registers: &mut Registers, limits: Limits, resident: Resident) -> Result<Vec<u8>> {
    let r4 = registers.read_normal(4)?;
    let r4 = if resident.late() {
        // Jump history (UxAdvSystem+0x80 bit 0) has no enabling caller in
        // the late resident, so bit 23 stays clear and no block follows.
        (r4 & 0xFF70_00FF_u32 as i32) | 0x200
    } else {
        (r4 & 0xFFFF_00FF_u32 as i32) | 0x100
    };
    registers.set_normal(4, r4)?;
    let mut out = Vec::new();
    if resident.late() {
        for word in [LATE_HEADER, 0, 0, 0, 0, 0, 0] {
            out.extend(word.to_le_bytes());
        }
    }
    out.extend(write_integer_bank(limits.regs, |i| registers.read_normal(i))?);
    append_string(&mut out, b"FCStrReg")?;
    out.extend(u32::try_from(limits.strings)?.to_le_bytes());
    for index in 0..limits.strings {
        append_string(&mut out, registers.text(index as i32)?)?;
    }
    append_string(&mut out, b"")?;
    append_string(&mut out, b"")?;
    out.extend([0; 8]);
    append_string(&mut out, b"")?;
    Ok(out)
}

/// setBlockMessage then autoSave's memo choice: an empty or `*` message
/// takes treg 206; `$s` becomes the scenario (late: its stem) and `$b` the
/// block number; an empty result falls back to treg 1.
pub(super) fn block_memo(registers: &Registers, resident: Resident, text: &[u8], block: i32) -> Result<Vec<u8>> {
    let mut memo = if text.is_empty() || text == b"*" { registers.text(206)?.to_vec() } else { text.to_vec() };
    if !memo.is_empty() {
        let path = registers.text(2)?;
        let scenario = if resident.late() {
            let name = path.rsplit(|b| *b == b'\\').next().unwrap_or_default();
            name.iter().rposition(|b| *b == b'.').map_or(name, |dot| &name[..dot])
        } else {
            path
        };
        memo = replace(&replace(&memo, b"$s", scenario), b"$b", block.to_string().as_bytes());
    }
    Ok(if memo.is_empty() { registers.text(1)?.to_vec() } else { memo })
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(from) {
            out.extend(to);
            at += from.len();
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

/// One index entry: saveNotify's DOS date/time key and the memo.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Entry {
    pub key: u32,
    pub memo: Vec<u8>,
}

// The save/load screens list these; the VM itself only writes them.
#[allow(dead_code)]
impl Entry {
    /// key2time: year, month, day, hour, minute, second.
    pub fn time(&self) -> [u16; 6] {
        let (date, time) = ((self.key >> 16) as u16, self.key as u16);
        [1980 + (date >> 9), date >> 5 & 15, date & 31, time >> 11, time >> 5 & 63, (time & 31) * 2]
    }
    pub fn used(&self) -> bool {
        self.key != 0
    }
}

/// loadDB: `count` entries; saveDB truncates anything after them.
pub(super) fn parse_index(mut bytes: &[u8], count: usize) -> Result<Vec<Entry>> {
    let mut out = Vec::with_capacity(count.min(10000));
    for _ in 0..count {
        let key = word_at(&mut bytes)?;
        out.push(Entry { key, memo: take_string(&mut bytes)?.to_vec() });
    }
    Ok(out)
}

fn write_index(entries: &[Entry]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for entry in entries {
        out.extend(entry.key.to_le_bytes());
        append_string(&mut out, &entry.memo)?;
    }
    Ok(out)
}

fn read_index_bytes(storage: &dyn ClientStorage, path: &VfsPath) -> Result<Option<Vec<u8>>> {
    match optional(storage, path)? {
        Some(data) => Ok(Some(data)),
        None => optional(storage, &VfsPath::new(Mount::Asset, path.relative())?),
    }
}

#[allow(dead_code)]
/// The save/load screens' list (createSaveList/createLoadList): an absent
/// index is createDB's empty one.
pub(super) fn read_index(storage: &dyn ClientStorage, layout: &Layout, kind: Kind) -> Result<Vec<Entry>> {
    let count = layout.count(kind).context("ExHibit scene saves have no index")?;
    let path = layout.index_path(kind)?.context("missing ExHibit save index")?;
    match read_index_bytes(storage, &path)? {
        Some(data) => parse_index(&data, count),
        None => Ok(vec![Entry::default(); count]),
    }
}

/// A slot image waiting for the host clock.
pub(super) struct Pending {
    kind: Kind,
    /// Autosave: the requested sreg 7 value; otherwise the slot.
    index: i32,
    body: Vec<u8>,
    memo: Vec<u8>,
    /// Autosave: the system bank image and its path.
    system: Option<(VfsPath, Vec<i32>)>,
}

impl Pending {
    /// saveEngine(kind, index, memo) of a user, quick or scene slot.
    pub fn slot(registers: &mut Registers, limits: Limits, resident: Resident, kind: Kind, index: i32, memo: Vec<u8>) -> Result<Self> {
        ensure!(kind != Kind::Auto, "ExHibit autosaves use the sreg 7 ring");
        Ok(Self { kind, index, body: capture(registers, limits, resident)?, memo, system: None })
    }

    /// autoSave(memo): auto slot sreg 7, then the system bank flush when the
    /// live system bank was read from `system`.
    pub fn auto(registers: &mut Registers, limits: Limits, resident: Resident, memo: Vec<u8>, system: Option<VfsPath>) -> Result<Self> {
        let index = registers.read(Value::System(7))?;
        let body = capture(registers, limits, resident)?;
        let system = system
            .map(|path| -> Result<_> {
                let words = (0..limits.sys as i32).map(|i| registers.read(Value::System(i))).collect::<Result<Vec<_>>>()?;
                Ok((path, words))
            })
            .transpose()?;
        Ok(Self { kind: Kind::Auto, index, body, memo, system })
    }

    /// Writes slot, index and (autosave) system bank, restoring every file
    /// already replaced if a later write fails. Returns the next sreg 7.
    pub fn write(self, storage: &dyn ClientStorage, layout: &Layout, time: CivilTime) -> Result<Option<i32>> {
        let _lease = storage.acquire_lease("exhibit-v3-save")?;
        let (slot, next) = if self.kind == Kind::Auto {
            let ring = layout.count(Kind::Auto).unwrap_or(0);
            ensure!(ring != 0, "no configured ExHibit autosave slots");
            let slot = if (0..ring as i64).contains(&i64::from(self.index)) { self.index as usize } else { 0 };
            (slot as i32, Some(((slot + 1) % ring) as i32))
        } else {
            (self.index, None)
        };
        let body = layout.slot_path(self.kind, slot)?;
        let mut writes = vec![(body.clone(), optional(storage, &body)?, self.body)];
        if let Some(index) = layout.index_path(self.kind)? {
            let count = layout.count(self.kind).context("missing ExHibit index size")?;
            let mut entries = match read_index_bytes(storage, &index)? {
                Some(data) => parse_index(&data, count)?,
                None => vec![Entry::default(); count],
            };
            entries[slot as usize] = Entry { key: dos_key(time)?, memo: self.memo };
            writes.push((index.clone(), optional(storage, &index)?, write_index(&entries)?));
        }
        if let (Some((path, mut words)), Some(next)) = (self.system, next) {
            words[0] = 0;
            words[7] = next;
            let bytes = write_integer_bank(words.len(), |i| Ok(words[i as usize]))?;
            writes.push((path.clone(), optional(storage, &path)?, bytes));
        }
        for (i, (path, _, replacement)) in writes.iter().enumerate() {
            if let Err(error) = storage.write_atomic(path, replacement) {
                let mut rollback_error = None;
                for (path, original, _) in writes[..i].iter().rev() {
                    let rollback = match original {
                        Some(data) => storage.write_atomic(path, data),
                        None => storage.remove(path),
                    };
                    if let Err(rollback) = rollback {
                        rollback_error.get_or_insert_with(|| format!("{path:?}: {rollback}"));
                    }
                }
                if let Some(rollback) = rollback_error {
                    bail!("ExHibit save commit failed: {error}; rollback of {rollback}");
                }
                return Err(error).context("ExHibit save commit failed");
            }
        }
        Ok(next)
    }
}

/// A validated slot, detached from the live registers.
#[derive(Debug)]
pub(super) struct Loaded {
    pub version: u8,
    pub normal: Vec<i32>,
    pub strings: Vec<Vec<u8>>,
    /// Late backlog jump-history entries present in the file.
    #[allow(dead_code)]
    pub jump_history: u32,
}

impl Loaded {
    /// treg 2: the native scenario path liteExec restarts.
    pub fn scenario(&self) -> &[u8] {
        self.strings.get(2).map(Vec::as_slice).unwrap_or_default()
    }
    /// R5: the record index the load-mode replay runs to.
    pub fn record(&self) -> i32 {
        self.normal.get(5).copied().unwrap_or(0)
    }
}

fn bank_header(bytes: &mut &[u8], name: &[u8], expected: usize) -> Result<()> {
    ensure!(take_string(bytes)? == name, "invalid ExHibit {} header", String::from_utf8_lossy(name));
    let count = word_at(bytes)? as usize;
    ensure!(count == expected, "unexpected ExHibit {} size {count}", String::from_utf8_lossy(name));
    Ok(())
}

/// loadEngine's checks and FCScenario read into a detached image.
pub(super) fn parse_slot(mut bytes: &[u8], resident: Resident, limits: Limits) -> Result<Loaded> {
    if resident.late() {
        // A first word other than 0 or 0x8000 is a headerless slot: loadEngine
        // seeks back and reads FCScenario directly.
        let mut probe = bytes;
        let first = word_at(&mut probe)?;
        if matches!(first, 0 | LATE_HEADER) {
            if first == LATE_HEADER {
                word_at(&mut probe)?;
            }
            let mode = word_at(&mut probe)?;
            for _ in 0..4 {
                word_at(&mut probe)?;
            }
            // checkSaveData with SVDATA 0 accepts only an unprotected slot.
            ensure!(mode == 0, "protected ExHibit save data (mode {mode})");
            bytes = probe;
        }
    }
    bank_header(&mut bytes, b"FCReg", limits.regs)?;
    let (words, rest) = bytes.split_at_checked(limits.regs * 4).context("truncated ExHibit FCReg")?;
    let mut normal: Vec<i32> = words.chunks_exact(4).map(|w| i32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
    bytes = rest;
    bank_header(&mut bytes, b"FCStrReg", limits.strings)?;
    let mut strings = Vec::with_capacity(limits.strings.min(4096));
    for _ in 0..limits.strings {
        strings.push(take_string(&mut bytes)?.to_vec());
    }
    take_string(&mut bytes)?;
    take_string(&mut bytes)?;
    word_at(&mut bytes)?;
    word_at(&mut bytes)?;
    take_string(&mut bytes)?;
    let r4 = normal.get(4).copied().context("short ExHibit FCReg")?;
    let version = (r4 >> 8) as u8;
    let supported = if resident.late() { 0..=2 } else { 0..=1 };
    ensure!(supported.contains(&version), "unsupported ExHibit {resident:?} save data version {version}");
    let mut jump_history = 0;
    if resident.late() && r4 & JUMP_HISTORY_BIT != 0 {
        jump_history = word_at(&mut bytes)?;
        let size = word_at(&mut bytes)?;
        ensure!(jump_history <= MAX_JUMP_HISTORY && size == 52, "invalid ExHibit jump history");
        bytes = bytes.get(jump_history as usize * 64..).context("truncated ExHibit jump history")?;
    }
    ensure!(bytes.is_empty(), "unexpected data after ExHibit save slot");
    if version == 0 {
        ensure!(normal.len() >= 132, "short ExHibit FCReg for version 0 migration");
        for i in 0..32 {
            normal[100 + i] = normal[29 + i];
        }
    }
    Ok(Loaded { version, normal, strings, jump_history })
}

pub(super) fn read_slot(storage: &dyn ClientStorage, layout: &Layout, kind: Kind, index: i32, limits: Limits) -> Result<Option<Loaded>> {
    let path = layout.slot_path(kind, index)?;
    optional(storage, &path)?.map(|data| parse_slot(&data, layout.resident, limits)).transpose()
}

/// action151 save/load permission flags (2011 RetouchSystem+0x110c, late
/// UxAdvSystem+0x7c): bit 0 disables saving (liteExec case 12 and the save
/// screen return at once), bit 1 disables loading.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Guard {
    pub invalid_save: bool,
    pub invalid_load: bool,
}

/// What action151 changed; `controls` asks for the toolbar save/load
/// buttons to follow (UxLocalCtrl::enable/disableSave/LoadControl).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct GuardChange {
    pub save: Option<bool>,
    pub load: Option<bool>,
    pub controls: bool,
}

impl Guard {
    /// action151(mode, value): mode -1 takes `value`, 1 means 34, else 17.
    /// Bits 0/1 select and set the save flag, 4/5 the load flag; 0x8000
    /// updates the controls. The action returns 4102.
    pub fn action151(&mut self, mode: i32, value: i32) -> GuardChange {
        let v = match mode {
            -1 => value,
            1 => 34,
            _ => 17,
        };
        let mut change = GuardChange { controls: v & 0x8000 != 0, ..Default::default() };
        let save = v & 2 != 0;
        if v & 3 != 0 && self.invalid_save != save {
            self.invalid_save = save;
            change.save = Some(save);
        }
        let load = v & 0x20 != 0;
        if v & 0x30 != 0 && self.invalid_load != load {
            self.invalid_load = load;
            change.load = Some(load);
        }
        change
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        Error, Result as CoreResult,
        service::{AssetReader, MemoryAssetReader, StorageLease},
        state::ClientId,
    };
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    #[derive(Default)]
    struct Files {
        files: Mutex<BTreeMap<(bool, String), Vec<u8>>>,
        fail: Option<&'static str>,
    }
    struct Lease;
    impl StorageLease for Lease {}
    impl ClientStorage for Files {
        fn acquire_lease(&self, _: &str) -> CoreResult<Box<dyn StorageLease>> {
            Ok(Box::new(Lease))
        }
        fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
            self.files.lock().unwrap().get(&(path.mount() == Mount::Save, path.relative().into())).cloned().ok_or(Error::NotFound)
        }
        fn open_read(&self, path: &VfsPath) -> CoreResult<Arc<dyn AssetReader>> {
            Ok(Arc::new(MemoryAssetReader(self.read(path)?.into())))
        }
        fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> CoreResult<()> {
            assert_eq!(path.mount(), Mount::Save);
            if self.fail == Some(path.relative()) {
                return Err(Error::ReadOnly);
            }
            self.files.lock().unwrap().insert((true, path.relative().into()), data.into());
            Ok(())
        }
        fn remove(&self, path: &VfsPath) -> CoreResult<()> {
            self.files.lock().unwrap().remove(&(true, path.relative().into()));
            Ok(())
        }
        fn list(&self, _: Mount, _: &str) -> CoreResult<Vec<String>> {
            Err(Error::Unsupported("test list"))
        }
    }

    fn limits() -> Limits {
        Limits { regs: 256, sys: 4864, strings: 256, cg: 2, scene: 2, sound: 2, characters: 0, messages: 32, locals: 20 }
    }

    fn layout(resident: Resident) -> Result<Layout> {
        let ini: &[u8] = if resident.late() {
            b"[setting]\r\nUSER_FOLDER=userdata\\\r\nN_USAVE=100\r\nN_ASAVE=3\r\nN_QSAVE=10\r\nSVDATA=0\r\n"
        } else {
            b"[setting]\r\nUSER_FOLDER=userdata\\\r\nN_USAVE=80\r\nN_ASAVE=3\r\nN_QSAVE=10\r\n"
        };
        Layout::parse(ini, resident)
    }

    fn clock() -> CivilTime {
        CivilTime {
            client: ClientId(1), unix_ms: 1795797055000, utc_offset_seconds: 0, year: 2026, month: 11,
            day: 27, hour: 16, minute: 30, second: 55, millisecond: 0,
        }
    }

    fn registers() -> Result<Registers> {
        let mut regs = Registers::for_scenario(Some(limits()), 3, [1024, 576])?;
        regs.scenario_loaded_native(br"rld\M0020101.rld".to_vec())?;
        regs.set_normal(5, 77)?;
        regs.set_normal(4, 0x00f3_4401)?;
        Ok(regs)
    }

    #[test]
    fn layout_reads_the_user_folder_counts_and_rejects_protection() -> Result<()> {
        let l = layout(Resident::Midori2011)?;
        assert_eq!(l.slot_path(Kind::Auto, 2)?.relative(), "userdata/a2");
        assert_eq!(l.index_path(Kind::Quick)?.unwrap().relative(), "userdata/qdb");
        assert!(l.slot_path(Kind::Auto, 3).is_err());
        assert!(l.slot_path(Kind::Scene, 0).is_err());
        assert_eq!(layout(Resident::LateVol1)?.slot_path(Kind::Scene, 7)?.relative(), "userdata/s7");
        assert!(Layout::parse(b"[setting]\nUSER_FOLDER=..\\x\nN_USAVE=1\nN_ASAVE=1\nN_QSAVE=1\n", Resident::Midori2011).is_err());
        assert!(Layout::parse(b"[setting]\nUSER_FOLDER=u\\\nN_USAVE=1\nN_ASAVE=1\nN_QSAVE=1\nSVDATA=1\n", Resident::LateVol2).is_err());
        Ok(())
    }

    #[test]
    fn autosave_writes_slot_index_and_system_ring_for_both_generations() -> Result<()> {
        for resident in [Resident::Midori2011, Resident::LateVol1] {
            let files = Files::default();
            let l = layout(resident)?;
            let mut regs = registers()?;
            regs.set_system(7, 2)?;
            regs.set_system(0, 5)?;
            let system = VfsPath::new(Mount::Save, "fixture.system.dat")?;
            let next = Pending::auto(&mut regs, limits(), resident, b"memo".to_vec(), Some(system.clone()))?
                .write(&files, &l, clock())?;
            assert_eq!(next, Some(0));
            let version = if resident.late() { 2 } else { 1 };
            assert_eq!(regs.read_normal(4)? >> 8 & 0xff, version);
            let raw = files.read(&VfsPath::new(Mount::Save, "userdata/a2")?)?;
            let loaded = parse_slot(&raw, resident, limits())?;
            assert_eq!((loaded.version, loaded.record(), loaded.scenario()), (version as u8, 77, &br"rld\M0020101.rld"[..]));
            assert_eq!(loaded.normal[4] & 0xffff_00ff_u32 as i32, if resident.late() { 0x0070_0001 } else { 0x00f3_0001 });
            if resident.late() {
                assert_eq!(&raw[..8], &[0, 0x80, 0, 0, 0, 0, 0, 0]);
            } else {
                assert_eq!(&raw[..9], b"\x06\0\0\0FCReg");
            }
            let index = read_index(&files, &l, Kind::Auto)?;
            assert_eq!(index[2].memo, b"memo");
            assert_eq!(index[2].time(), [2026, 11, 27, 16, 30, 54]);
            assert!(!index[0].used());
            let mut restored = Registers::for_scenario(Some(limits()), 3, [1024, 576])?;
            let bank = crate::v1_save::read_system_path(&files, &system, limits());
            // The fixture's sreg 16 history base is zero: an empty header.
            restored.load_system_bank(bank?.unwrap())?;
            assert_eq!((restored.read(Value::System(7))?, restored.read(Value::System(0))?), (0, 0));
        }
        Ok(())
    }

    #[test]
    fn failed_index_commit_restores_the_previous_slot() -> Result<()> {
        let files = Files { fail: Some("userdata/udb"), ..Files::default() };
        let l = layout(Resident::Midori2011)?;
        let slot = VfsPath::new(Mount::Save, "userdata/u4")?;
        files.write_atomic(&slot, b"old")?;
        let mut regs = registers()?;
        let error = Pending::slot(&mut regs, limits(), Resident::Midori2011, Kind::User, 4, b"m".to_vec())?
            .write(&files, &l, clock())
            .unwrap_err();
        assert!(error.to_string().contains("commit failed"));
        assert_eq!(files.read(&slot)?, b"old");
        assert!(matches!(files.read(&VfsPath::new(Mount::Save, "userdata/udb")?), Err(Error::NotFound)));
        Ok(())
    }

    #[test]
    fn versions_protection_and_jump_history_are_checked() -> Result<()> {
        let mut regs = registers()?;
        let late = capture(&mut regs, limits(), Resident::LateVol2)?;
        // Version 3 is unknown to both generations.
        let mut bad = late.clone();
        let r4 = 28 + 6 + 8 + 16;
        bad[r4 + 1] = 3;
        assert!(parse_slot(&bad, Resident::LateVol2, limits()).unwrap_err().to_string().contains("version 3"));
        let mut protected = late.clone();
        protected[8] = 1;
        assert!(parse_slot(&protected, Resident::LateVol2, limits()).unwrap_err().to_string().contains("protected"));
        // A headerless late slot reads like a 2011 one.
        assert!(parse_slot(&late[28..], Resident::LateVol1, limits()).is_ok());
        let mut history = late.clone();
        history[r4 + 2] |= 0x80;
        history.extend(2u32.to_le_bytes());
        history.extend(52u32.to_le_bytes());
        history.extend([0; 128]);
        assert_eq!(parse_slot(&history, Resident::LateVol2, limits())?.jump_history, 2);
        assert!(parse_slot(&history[..history.len() - 1], Resident::LateVol2, limits()).is_err());
        // Version 0 copies R29..R60 to R100..R131.
        let mut old = capture(&mut regs, limits(), Resident::Midori2011)?;
        let r = |i: usize| 4 + 6 + 4 + i * 4;
        old[r(4) + 1] = 0;
        old[r(29)..r(29) + 4].copy_from_slice(&9i32.to_le_bytes());
        let loaded = parse_slot(&old, Resident::Midori2011, limits())?;
        assert_eq!((loaded.version, loaded.normal[100]), (0, 9));
        assert!(parse_slot(&late, Resident::Midori2011, limits()).is_err());
        Ok(())
    }

    #[test]
    fn block_memo_follows_set_block_message() -> Result<()> {
        let mut regs = registers()?;
        regs.set_text_for_test(206, b"$s/$b");
        assert_eq!(block_memo(&regs, Resident::Midori2011, b"*", 12)?, br"rld\M0020101.rld/12");
        assert_eq!(block_memo(&regs, Resident::LateVol1, b"", 12)?, b"M0020101/12");
        assert_eq!(block_memo(&regs, Resident::LateVol1, b"x", 3)?, b"x");
        Ok(())
    }

    struct ClockHost(Arc<Files>);
    struct Ready;
    impl crysirror_core::service::CivilTimeQuery for Ready {
        fn client(&self) -> ClientId {
            ClientId(17)
        }
        fn poll(&mut self) -> CoreResult<crysirror_core::service::CivilTimeState> {
            Ok(crysirror_core::service::CivilTimeState::Ready(CivilTime { client: ClientId(17), ..clock() }))
        }
    }
    impl crysirror_core::service::FileSystem for ClockHost {
        fn read(&mut self, _: ClientId, path: &VfsPath) -> CoreResult<Vec<u8>> {
            self.0.read(path)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
            Err(Error::ReadOnly)
        }
    }
    impl crysirror_core::service::HostServices for ClockHost {
        fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> CoreResult<()> {
            Err(Error::Unsupported("save test renders nothing"))
        }
        fn now_ms(&self) -> u64 {
            0
        }
        fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
            Ok(self.0.clone())
        }
        fn begin_civil_time(&mut self, _: ClientId) -> CoreResult<Box<dyn crysirror_core::service::CivilTimeQuery>> {
            Ok(Box::new(Ready))
        }
    }

    #[test]
    fn block_message_record_commits_a_native_autosave_unless_saving_is_disabled() -> Result<()> {
        use crysirror_core::{service::InputFrame, vm::VmAdapter};
        for disabled in [false, true] {
            let mut vm = crate::scenario_load_tests::vm(3)?;
            vm.limits = Some(crate::native_state_tests::LIMITS);
            vm.sources = Some(Sources { exe: "ExHIBIT.exe".into(), ini: "ExHIBIT.ini".into(), resident: "resident.dll".into() });
            let system = VfsPath::new(Mount::Save, "fixture.system.dat")?;
            vm.midori_system_path = Some(system.clone());
            vm.native_guard.invalid_save = disabled;
            vm.registers.set_normal(3, 9)?;
            vm.registers.set_system(7, 1)?;
            vm.registers.scenario_loaded_native(br"rld\M0.rld".to_vec())?;
            let mut script = crate::Script::new(
                crate::scenario_load_tests::scenario(3, b"\x0c\0\0\x01Scene $b\0\x18\0\0\0", 2), 3,
            )?;
            script.resident = Some(Resident::Midori2011);
            vm.script = Some(script);
            let files = Files::default();
            files.files.lock().unwrap().insert(
                (false, "ExHIBIT.ini".into()),
                b"[setting]\r\nUSER_FOLDER=userdata\\\r\nN_USAVE=80\r\nN_ASAVE=3\r\nN_QSAVE=10\r\n".to_vec(),
            );
            let files = Arc::new(files);
            let mut host = ClockHost(files.clone());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            vm.step(&mut host, InputFrame::default(), 1)?;
            while vm.autosave.is_some() {
                vm.step(&mut host, InputFrame::default(), 1)?;
                ensure!(std::time::Instant::now() < deadline, "ExHibit save worker timed out");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(vm.registers.read_normal(3)?, -1);
            // Budget 1: the save completion step also runs the trailing record.
            assert_eq!(vm.script.as_ref().unwrap().remaining, u32::from(disabled));
            let slot = files.read(&VfsPath::new(Mount::Save, "userdata/a1")?);
            if disabled {
                assert!(slot.is_err());
                assert_eq!(vm.registers.read(Value::System(7))?, 1);
                continue;
            }
            let loaded = parse_slot(&slot?, Resident::Midori2011, crate::native_state_tests::LIMITS)?;
            assert_eq!(loaded.scenario(), br"rld\M0.rld");
            let layout = Layout::parse(&files.read(&VfsPath::new(Mount::Asset, "ExHIBIT.ini")?)?, Resident::Midori2011)?;
            assert_eq!(read_index(files.as_ref(), &layout, Kind::Auto)?[1].memo, b"Scene 0");
            assert_eq!(vm.registers.read(Value::System(7))?, 2);
            let bank = crate::v1_save::read_system_path(files.as_ref(), &system, crate::native_state_tests::LIMITS)?.unwrap();
            assert_eq!([bank[0], bank[7]], [0, 2]);
        }
        Ok(())
    }

    #[test]
    fn action151_follows_the_native_bits() {
        let mut g = Guard::default();
        assert_eq!(g.action151(1, 0), GuardChange { save: Some(true), load: Some(true), controls: false });
        assert_eq!(g.action151(0, 0), GuardChange { save: Some(false), load: Some(false), controls: false });
        assert_eq!(g.action151(-1, 0x8002), GuardChange { save: Some(true), load: None, controls: true });
        assert_eq!(g, Guard { invalid_save: true, invalid_load: false });
    }
}
