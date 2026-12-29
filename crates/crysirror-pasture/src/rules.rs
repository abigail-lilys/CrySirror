// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Game rules: the behaviour inventory, the 160-byte record block, the day
//! counter with its save deadline, and the save-slot labels.
//!
//! This module is the single truth source for the porting inventory:
//! [`BEHAVIOURS`] lists one row per behaviour group of
//! `docs/native-api/pasture.md` §4, and the module documents every constant and
//! branch it reproduces with the RVA that carries it. Rows whose behaviour the
//! port does not implement are [`Status::Open`] and fail by name with their RVA
//! instead of succeeding silently ([`Behaviour::require_implemented`]).
//!
//! The harness in [`replay`] drives the state over a script of [`RuleOp`]
//! steps, injects the merged layers (`crysirror-core` host services,
//! [`crate::save::write_slot`], [`crate::data::SystemTable`]) and returns a
//! transcript, so the same script over the same start state always produces the
//! same transcript. [`GameState`] also implements [`crate::vm::TickHooks`], so
//! [`crate::vm::Machine`] is the production entry that runs a record pass.
//!
//! Batch layout (the later leaves append, they do not renumber):
//! batch A (this leaf, 08.8.1) is sections A0–A4; batch B (08.8.2) appends after
//! the `batch B` marker and batch C (08.8.3) after the `batch C` marker.
//!
//! Native evidence for the constants below (all from the implemented title
//! archive `pasture-title-2026-06`, `game.exe` SHA-256 `9c5f86d6…4bd5da67`):
//!
//! - Record block: the per-pass loop starts at `0x27c50` with `mov esi,
//!   0xC4BC65C` (`0x27c4b`), steps `add esi, 0xA0` (`0x27ce8`) and stops on
//!   `cmp esi, 0xC4BCE7C` / `jl` (`0x27cef`–`0x27cf5`), so the block is
//!   `0xC4BCE7C - 0xC4BC65C = 0x820 = 13 x 160` bytes. The same stride appears as
//!   index arithmetic (`lea eax,[eax+eax*4]; shl eax,5` at `0x28964`–`0x28969`,
//!   `0x27bf6`–`0x27bfb`).
//! - Cooldown: `[esi-0x2C]` is read, decremented when positive and stored back
//!   (`0x27cdd`–`0x27ce5`), on the join path every record takes.
//! - Day counter: `mov eax,[0xC4BC320]; inc eax; mov [0xC4BC320],eax` at
//!   `0x27b17`–`0x27b22`, immediately followed by `cmp eax,0x3C` (`0x27b26`).
//!   The same word drives the weekly flag (`cmp esi,7` / `imul 0x92492493` /
//!   `cmp eax,1` at `0x27b67`–`0x27b8c`, i.e. `day > 7 && day % 7 == 1`), the
//!   day-36 gate (`cmp esi,0x24` at `0x27be3`) and the day-indexed schedule
//!   dispatch (`mov eax,0x55555556` / `imul [0xC4BC320]` at `0x7990`–`0x799a`
//!   and the `cmp eax,{0,4,8,0xC,0x10,0x14,1,5,9,0xD,0x11}` chain after it).
//!   The word is the day field at `+8` of the saveable state block that starts
//!   at `0xC4BC318` (`imul eax,[ebp+8],0xC18` at `0x30ab2`, `rep movsd` of
//!   `0x306` dwords from `0xC4BC318` at `0x30ac2`–`0x30acc`); it is not a wall
//!   clock. The word beside it, `0xC4BC324` (`+0xC`), is stored 1 by the
//!   new-game path (`mov dword ptr [0xC4BC324],1` @ `0x4084e4`) and cleared by
//!   every day advance (`0x427b36`); its consumers are screens the port has
//!   not recovered, so [`DayLoop`] carries it verbatim.
//! - Save deadline: `cmp dword ptr [0xC4BC320], 0x3C` / `pop` / `jge`
//!   (`0x27cfb`–`0x27d03`) skips the full-state write the block below performs
//!   once the counter reaches `0x3C`: `fopen_s` of `system\system.dat` (path
//!   push at `0x27d17`, call at `0x27d21`), `fwrite(0xC4CEAA0, 0x414, 1, file)`
//!   (pushes `0x27d32`–`0x27d3e`, call `0x27d3f`) and `fclose` (push `0x27d45`,
//!   call `0x27d4b`).
//! - HUD and slot labels (UTF-16 literals in `.rdata`): `DAY   %d` at RVA
//!   `0x50910`, built at `0x24e82`; `DATA  %d` at `0x508fc` and
//!   `DATA  %d  -AUTOSAVE-` at `0x508d0`, chosen by a flag and built at
//!   `0x24b95`–`0x24bac`; slot records are `0xC18` bytes (`imul` at `0x30ab2`,
//!   `0x30b64`) and `save.dat` carries 21 of them (`0xFDF8 = 21 x 0xC18`, write
//!   at `0x30ae3`, read at `0x40f56`).

use crate::{
    data::SystemTable,
    save::{self, SaveBlob, Slot},
    vm::Tick,
};
use anyhow::{Result, bail};
use crysirror_core::{service::HostServices, state::ClientId};

// ---------------------------------------------------------------------------
// A0. Behaviour inventory: the single truth source for pasture.md §4
// ---------------------------------------------------------------------------

/// Implementation size of one behaviour row, as the inventory estimates it:
/// `S` ≤ one day of logic work, `M` a few days, `L` weeks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    S,
    M,
    L,
}

/// Whether this port implements the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The behaviour exists in this crate and its tests pin it.
    Implemented,
    /// Named failure: invoking it returns the row's name and RVA.
    Open,
}

/// One behaviour group of `docs/native-api/pasture.md` §4.
///
/// `name` is the doc row's behaviour cell as a kebab-case slug, and `rva` is the
/// row's first anchor, so the inventory can be checked row by row against the
/// doc. `rva == 0` marks the two rows whose doc entry carries no code anchor
/// (they cite a census); those rows print `no code anchor` when they fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Behaviour {
    pub name: &'static str,
    pub rva: u32,
    pub size: Size,
    pub status: Status,
}

impl Behaviour {
    /// `true` for a row this port does not implement.
    pub const fn is_open(&self) -> bool {
        matches!(self.status, Status::Open)
    }

    /// Refuses an unimplemented row by name and RVA.
    ///
    /// Every caller that reaches a behaviour goes through this, so an `Open`
    /// row fails visibly instead of returning a stand-in result.
    pub fn require_implemented(&self) -> Result<()> {
        match self.status {
            Status::Implemented => Ok(()),
            Status::Open if self.rva == 0 => bail!(
                "Open: behaviour `{}` is not implemented (no code anchor; census row)",
                self.name
            ),
            Status::Open => bail!(
                "Open: behaviour `{}` at RVA {:#x} is not implemented",
                self.name,
                self.rva
            ),
        }
    }
}

use Size::{L, M, S};
use Status::{Implemented, Open};

/// The porting inventory; one row per `docs/native-api/pasture.md` §4 row, in
/// that table's order (`§4.1`, `§4.2`, `§4.3`, `§4.4`).
///
/// Flipping a row to [`Implemented`] belongs to the leaf that implements it;
/// batch B and batch C append their rows' implementations without renumbering
/// this table.
#[rustfmt::skip]
pub const BEHAVIOURS: [Behaviour; 27] = [
    // §4.1 Host and platform (replaceable by CrySirror services).
    Behaviour { name: "window-class", rva: 0x44d50, size: S, status: Open },
    Behaviour { name: "wm-timer-tick", rva: 0x44a610, size: S, status: Open },
    Behaviour { name: "keyboard-polling", rva: 0x448a0, size: S, status: Open },
    Behaviour { name: "d3d11-device-init", rva: 0x58c0, size: S, status: Open },
    Behaviour { name: "hlsl-compile", rva: 0x5b40, size: S, status: Open },
    Behaviour { name: "d2d1-dwrite-factory", rva: 0x44e89, size: S, status: Open },
    // §4.2 Asset and audio.
    Behaviour { name: "tad-header-tokeniser", rva: 0x6240, size: S, status: Open },
    Behaviour { name: "tad-segment-upload", rva: 0x64c0, size: S, status: Open },
    Behaviour { name: "tad-load-sites", rva: 0x5096c, size: M, status: Open },
    Behaviour { name: "riff-wav-playback", rva: 0x6e60, size: S, status: Open },
    Behaviour { name: "audio-trigger-sites", rva: 0x1240, size: M, status: Implemented },
    // §4.3 Text and narrative.
    Behaviour { name: "utf16-string-pool", rva: 0, size: S, status: Open },
    Behaviour { name: "wsprintf-text-draw", rva: 0x24e33, size: S, status: Open },
    Behaviour { name: "fixed-width-wrapping", rva: 0, size: M, status: Open },
    Behaviour { name: "choice-menus", rva: 0x387de, size: M, status: Implemented },
    Behaviour { name: "dialogue-sequencing", rva: 0x315a0, size: L, status: Implemented },
    // §4.4 Game rules.
    Behaviour { name: "day-progression-autosave-hud", rva: 0x24e33, size: M, status: Implemented },
    Behaviour { name: "patient-records", rva: 0x27ce8, size: L, status: Implemented },
    Behaviour { name: "trust-screen", rva: 0x42c9f, size: M, status: Implemented },
    // 04.2 closes the five-screen flow: the update is `0xc060` (through the
    // controller `0xe2e0`) and the five submits are `0xed70`/`0xfee0`/`0x10f10`/
    // `0x118c0`/`0x11430`. The row's previous first anchor `0x10000a` is not a
    // code RVA (`.text` ends at `0x4b293`); the site it transcribed is the
    // screen-1 jump target `0x1000a` (`0xffb0 jmp 0x41000a`).
    Behaviour { name: "examination-flow", rva: 0xed70, size: L, status: Implemented },
    Behaviour { name: "shop-economy", rva: 0x19520, size: M, status: Implemented },
    Behaviour { name: "dark-web-items", rva: 0x4ccc8, size: M, status: Implemented },
    Behaviour { name: "outbreak-counters", rva: 0x47b82, size: M, status: Implemented },
    Behaviour { name: "probability-rolls", rva: 0x1240, size: M, status: Implemented },
    Behaviour { name: "action-selection-navigation", rva: 0x43575, size: M, status: Implemented },
    Behaviour { name: "gallery-unlock", rva: 0x76504, size: S, status: Implemented },
    Behaviour { name: "save-slot-blobs", rva: 0x24270, size: M, status: Implemented },
];

/// Look one inventory row up by name. An unknown name fails with its own name,
/// so a typo cannot be read as "no such behaviour, carry on".
pub fn behaviour(name: &str) -> Result<Behaviour> {
    BEHAVIOURS
        .iter()
        .copied()
        .find(|row| row.name == name)
        .ok_or_else(|| anyhow::anyhow!("unknown behaviour `{name}`: not a row of BEHAVIOURS"))
}

// ---------------------------------------------------------------------------
// A1. The 160-byte record block
// ---------------------------------------------------------------------------

/// Bytes per patient/character record (`add esi, 0xA0` at `0x27ce8`).
pub const RECORD_STRIDE: usize = 0xA0;
/// Records in the block: `(0xC4BCE7C - 0xC4BC65C) / 0xA0`.
pub const RECORD_COUNT: usize = 13;
/// Native address of record 0 (`mov esi, 0xC4BC65C` at `0x27c4b`).
pub const RECORD_BASE: u32 = 0xC4_BC65C;
/// Native loop terminator (`cmp esi, 0xC4BCE7C` at `0x27cef`).
pub const RECORD_END: u32 = 0xC4_BCE7C;
/// Bytes of the whole block (`0x820`).
pub const RECORD_BLOCK_BYTES: usize = RECORD_STRIDE * RECORD_COUNT;
/// Distance from the start of one 160-byte structure to the native base pointer
/// (`esi`).
///
/// The pass addresses words from `[esi-0x50]` to `[esi+0x30]` and increments
/// `esi` by `0xA0`, so `esi` points 0x50 bytes into each structure: the
/// structures themselves start at `0xC4BC65C - 0x50 = 0xC4BC60C` and the
/// 13-structure block ends at `0xC4BCE2C` (0x820 bytes). Offsets below are also
/// measured from `esi`, and [`Record::word`] maps them into the structure.
pub const RECORD_BASE_OFFSET: i32 = 0x50;

/// Offsets the batch-A pass reads or writes, relative to a record base (`esi`).
///
/// Only [`COOLDOWN`](Self::COOLDOWN) carries a meaning the probe established.
/// The rest are named by their offset because the native code uses them without
/// a recoverable name: the pass reproduces the branch structure, never a
/// meaning, and every unnamed word is carried through verbatim.
pub mod offset {
    /// `[esi-0x2C]`: the cooldown the pass decrements while positive
    /// (`0x27cdd`–`0x27ce5`).
    pub const COOLDOWN: i32 = -0x2C;
    /// `[esi-0x50]`: the pass gate; `<= 0` skips to the cooldown step
    /// (`0x27c50`).
    pub const GATE: i32 = -0x50;
    /// `[esi-0x38]`: compared with `2` and cleared on several paths
    /// (`0x27c65`, `0x27cab`).
    pub const KIND: i32 = -0x38;
    /// `[esi-0x4C]`: compared with `1` next to [`KIND`](Self::KIND)
    /// (`0x27c6b`).
    pub const MODE: i32 = -0x4C;
    /// `[esi+0x30]`: incremented once per pass for a record that gets past the
    /// gate (`0x27c78`).
    pub const STEP: i32 = 0x30;
    /// `[esi]` / `[esi+4]`: both must be positive to take the advance path, else
    /// the pass clears the record (`0x27c5a`, `0x27c5f`).
    pub const HEAD: i32 = 0x0;
    /// See [`HEAD`](Self::HEAD).
    pub const HEAD_NEXT: i32 = 0x4;
    /// `[esi-0x8]`: the advance-path selector (`0x27c7b`).
    pub const BRANCH: i32 = -0x8;
    /// `[esi-0x10]`: compared with `1` inside the `BRANCH == 0` arm
    /// (`0x27c82`).
    pub const TRIGGER: i32 = -0x10;
    /// `[esi-0xC]`: decremented and clamped to 0 in that arm (`0x27c88`).
    pub const TIMER: i32 = -0xC;
    /// `[esi-0x4]`: incremented or set to 1 (`0x27c9a`, `0x27ca8`).
    pub const COUNTER: i32 = -0x4;
    /// `[esi-0x34]`: cleared on the advance and on the clear path (`0x27ca1`,
    /// `0x27cda`).
    pub const SLOT: i32 = -0x34;
    /// `[esi-0x28]` / `[esi-0x20]`: cleared on every advance path (`0x27cb3`,
    /// `0x27cbb`).
    pub const PENDING_A: i32 = -0x28;
    /// See [`PENDING_A`](Self::PENDING_A).
    pub const PENDING_B: i32 = -0x20;
    /// `[esi-0x30]`: cleared on the clear path (`0x27cd2`).
    pub const RESET: i32 = -0x30;
}

/// One 160-byte record. Words are little-endian `i32` in the native code
/// (`cmp dword ptr`, `mov dword`), so they are read and written as such; every
/// byte a field does not name stays exactly as it arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    bytes: [u8; RECORD_STRIDE],
}

impl Record {
    /// A record of zero words, as the zeroed BSS block starts.
    pub const fn zeroed() -> Self {
        Self {
            bytes: [0; RECORD_STRIDE],
        }
    }

    /// Wrap 160 bytes verbatim; any other length fails by name.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != RECORD_STRIDE {
            bail!(
                "record length {} != {RECORD_STRIDE} bytes (add esi,0xA0 at 0x27ce8)",
                bytes.len()
            );
        }
        let mut record = [0; RECORD_STRIDE];
        record.copy_from_slice(bytes);
        Ok(Self { bytes: record })
    }

    /// The record bytes, unchanged.
    pub fn bytes(&self) -> &[u8; RECORD_STRIDE] {
        &self.bytes
    }

    /// Read the 32-bit word at `offset`, measured from the native base pointer
    /// (`esi`); see [`RECORD_BASE_OFFSET`].
    pub fn word(&self, offset: i32) -> Result<i32> {
        let at = self.index(offset)?;
        let word = i32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap());
        Ok(word)
    }

    /// Write the 32-bit word at `offset`, measured from the native base pointer;
    /// every byte the field does not cover is untouched.
    pub fn set_word(&mut self, offset: i32, value: i32) -> Result<()> {
        let at = self.index(offset)?;
        self.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn index(&self, offset: i32) -> Result<usize> {
        let at = i64::from(offset) + i64::from(RECORD_BASE_OFFSET);
        if offset % 4 != 0 || at < 0 || at + 4 > RECORD_STRIDE as i64 {
            bail!(
                "record offset {offset} is not a 4-byte word inside {}..{} of the structure",
                -RECORD_BASE_OFFSET,
                RECORD_STRIDE as i32 - RECORD_BASE_OFFSET
            );
        }
        Ok(at as usize)
    }
}

impl Default for Record {
    fn default() -> Self {
        Self::zeroed()
    }
}

/// Receives the per-record update the native pass calls at `0x29480`.
///
/// [`OpenRecordHook`] fails by name and RVA, which is what a caller that has
/// not implemented the update wants; [`PatientUpdateHook`] is the implemented
/// one the adapter runs.
pub trait RecordHook {
    /// Called once per record that takes the advance path.
    fn update(&mut self, index: usize, record: &mut Record) -> Result<()>;

    /// The week word beside the day counter (`0xC4BC324`), handed over before
    /// each pass so a hook that reproduces `0x29480` reads the same gate the
    /// native body does. The default ignores it.
    fn observe_week(&mut self, _week: u32) {}
}

/// The unimplemented per-record update.
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenRecordHook;

impl RecordHook for OpenRecordHook {
    fn update(&mut self, index: usize, _record: &mut Record) -> Result<()> {
        bail!(
            "Open: per-record update at RVA 0x29480 (called from 0x27cc1) is not \
             implemented; record {index} needs a hook"
        )
    }
}

/// Counts the calls and leaves the record alone; for tests and for callers that
/// only need the bookkeeping.
#[derive(Clone, Copy, Debug, Default)]
pub struct CountingHook {
    pub calls: usize,
}

impl RecordHook for CountingHook {
    fn update(&mut self, _index: usize, _record: &mut Record) -> Result<()> {
        self.calls += 1;
        Ok(())
    }
}

/// What one record pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassReport {
    /// Records visited (the loop always covers the whole block).
    pub visited: usize,
    /// Records whose [`offset::GATE`] was `<= 0`, taking only the cooldown step.
    pub gated: usize,
    /// Records whose [`offset::HEAD`]/[`offset::HEAD_NEXT`] sent them to the
    /// clear path.
    pub cleared: usize,
    /// Records that took the advance path (and called the hook).
    pub advanced: usize,
    /// Records whose cooldown was positive and therefore decremented.
    pub cooldowns: usize,
    /// Hook calls, i.e. `advanced`.
    pub hook_calls: usize,
}

/// The 13-record block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordBlock {
    records: [Record; RECORD_COUNT],
}

impl RecordBlock {
    /// A zeroed block (the state the BSS block starts in).
    pub const fn zeroed() -> Self {
        Self {
            records: [Record::zeroed(); RECORD_COUNT],
        }
    }

    /// Wrap `RECORD_COUNT * RECORD_STRIDE` bytes verbatim; any other length
    /// fails by name.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != RECORD_BLOCK_BYTES {
            bail!(
                "record block length {} != {RECORD_BLOCK_BYTES} (13 x 160, \
                 0xC4BC65C..0xC4BCE7C)",
                bytes.len()
            );
        }
        let mut records = [Record::zeroed(); RECORD_COUNT];
        for (record, chunk) in records.iter_mut().zip(bytes.chunks_exact(RECORD_STRIDE)) {
            record.bytes.copy_from_slice(chunk);
        }
        Ok(Self { records })
    }

    /// The block bytes, each record unchanged.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(RECORD_BLOCK_BYTES);
        for record in &self.records {
            out.extend_from_slice(record.bytes());
        }
        out
    }

    /// One record by index; out of range fails by name.
    pub fn get(&self, index: usize) -> Result<&Record> {
        self.records
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("record {index} out of range 0..{RECORD_COUNT}"))
    }

    /// One record by index, for mutation.
    pub fn get_mut(&mut self, index: usize) -> Result<&mut Record> {
        self.records
            .get_mut(index)
            .ok_or_else(|| anyhow::anyhow!("record {index} out of range 0..{RECORD_COUNT}"))
    }

    /// One pass over the block, in native order (`0x27c50`–`0x27cf5`).
    ///
    /// Per record: gate on [`offset::GATE`]; clear the record when either head
    /// word is not positive; otherwise reproduce the advance arm (kind/mode
    /// clear, step increment, branch on [`offset::BRANCH`], the
    /// [`offset::TRIGGER`]/[`offset::TIMER`] clamp, counters, the pending clears
    /// and the `0x29480` call); finally decrement the cooldown while positive.
    pub fn advance<H: RecordHook>(&mut self, hook: &mut H) -> Result<PassReport> {
        let mut report = PassReport {
            visited: RECORD_COUNT,
            ..PassReport::default()
        };
        for (index, record) in self.records.iter_mut().enumerate() {
            if record.word(offset::GATE)? <= 0 {
                report.gated += 1;
            } else if record.word(offset::HEAD)? <= 0 || record.word(offset::HEAD_NEXT)? <= 0 {
                report.cleared += 1;
                record.set_word(offset::KIND, 0)?;
                record.set_word(offset::RESET, 0)?;
                record.set_word(offset::SLOT, 0)?;
            } else {
                report.advanced += 1;
                if record.word(offset::KIND)? == 2 && record.word(offset::MODE)? == 1 {
                    record.set_word(offset::KIND, 0)?;
                }
                let step = record.word(offset::STEP)?;
                record.set_word(offset::STEP, step.wrapping_add(1))?;
                let branch = record.word(offset::BRANCH)?;
                if branch == 0 {
                    if record.word(offset::TRIGGER)? == 1 {
                        let timer = record.word(offset::TIMER)?.wrapping_sub(1);
                        record.set_word(offset::TIMER, timer)?;
                        if timer <= 0 {
                            record.set_word(offset::TIMER, 0)?;
                            record.set_word(offset::BRANCH, 1)?;
                            record.set_word(offset::COUNTER, 1)?;
                            record.set_word(offset::SLOT, 0)?;
                        }
                    }
                } else if branch > 0 {
                    let counter = record.word(offset::COUNTER)?;
                    record.set_word(offset::COUNTER, counter.wrapping_add(1))?;
                }
                record.set_word(offset::KIND, 0)?;
                record.set_word(offset::PENDING_A, 0)?;
                record.set_word(offset::PENDING_B, 0)?;
                hook.update(index, record)?;
                report.hook_calls += 1;
            }
            let cooldown = record.word(offset::COOLDOWN)?;
            if cooldown > 0 {
                record.set_word(offset::COOLDOWN, cooldown - 1)?;
                report.cooldowns += 1;
            }
        }
        Ok(report)
    }
}

impl Default for RecordBlock {
    fn default() -> Self {
        Self::zeroed()
    }
}

// ---------------------------------------------------------------------------
// A1b. The per-record update (`0x29480`) and the patient-record views
// ---------------------------------------------------------------------------

/// The 13-slot patient record block (`0xc4bc60c`..`0xc4bce2c`) and the one
/// per-record update the pass calls.
///
/// Offsets here follow [`Record::word`] (measured from `esi = base + 0x50`,
/// [`RECORD_BASE_OFFSET`]); each constant also names its structure-base offset
/// (`[record+0x..]`). The update at `0x29480` is the only writer of the alert
/// word; every other word is a reader that must not invent a meaning.
pub mod patient {
    use super::{Record, RecordBlock, RECORD_COUNT, ROLL_PERCENT};
    use anyhow::Result;

    /// `[esi-0x50]` / `[record+0x00]`: the onset-day counter. The outbreak
    /// view reads it (`0x47a8e`), the pass gates on it (`0x27c50`) and the
    /// update requires it positive (`0x2948d`).
    pub const ONSET: i32 = -0x50;
    /// `[esi-0x4C]` / `[record+0x04]`: the pass compares it with `1`
    /// (`0x27c6b`); the update leaves it alone.
    pub const MODE: i32 = -0x4c;
    /// `[esi-0x38]` / `[record+0x18]`: cleared on the advance path
    /// (`0x27ca8`); the update requires it zero (`0x294d1`).
    pub const KIND: i32 = -0x38;
    /// `[esi-0x34]` / `[record+0x1c]`: cleared by the pass (`0x27ca1`,
    /// `0x27cda`); the update requires it zero (`0x294c8`).
    pub const SLOT: i32 = -0x34;
    /// `[esi-0x30]` / `[record+0x20]`: the word the update clears at entry and
    /// sets to `1` when its gate opens (`0x29494`, `0x29520`).
    pub const ALERT: i32 = -0x30;
    /// `[esi-0x2C]` / `[record+0x24]`: the cooldown the pass decrements
    /// (`0x27cdd`–`0x27ce5`).
    pub const COOLDOWN: i32 = -0x2c;
    /// `[esi-0x1C]` / `[record+0x34]`: the update requires it zero (`0x294a4`).
    pub const MARK_A: i32 = -0x1c;
    /// `[esi-0x8]` / `[record+0x48]`: the advance-path selector
    /// (`0x27c7b`); the update requires it zero (`0x294f6`).
    pub const BRANCH: i32 = -0x08;
    /// `[esi]` / `[record+0x50]`: the duty word. The pass requires it positive
    /// (`0x27c5a`); the end-of-examination scene body stores `1` into it
    /// (`0x46162`–`0x4616b`).
    pub const HEAD: i32 = 0x00;
    /// `[esi+0x4]` / `[record+0x54]`: the readiness word, positive required by
    /// the pass (`0x27c5f`) and by the update (`0x294b6`).
    pub const HEAD_NEXT: i32 = 0x04;
    /// `[esi+0xC]` / `[record+0x5c]`: a progress word the update requires at least `100`
    /// (`0x294ff`).
    pub const PROGRESS: i32 = 0x0c;
    /// `[esi+0x28]` / `[record+0x78]`: the trust word (`0xc4bc684`, signed
    /// `0x64` gate at `0x28984`).
    pub const TRUST: i32 = 0x28;
    /// `[esi+0x2C]` / `[record+0x7c]`: compared with `5` for onset 2 and 5 (`0x29517`).
    pub const MARKER: i32 = 0x2c;
    /// `[esi+0x30]` / `[record+0x80]`: the step word the pass increments
    /// (`0x27c78`).
    pub const STEP: i32 = 0x30;
    /// `[esi-0x3C]` / `[record+0x14]`: the update compares it with `6` (`0x294bf`).
    pub const MODE_14: i32 = -0x3c;

    /// RVA of the per-record update the pass calls (`0x27cc1`).
    pub const UPDATE_RVA: u32 = 0x29480;
    /// The roll bound the update draws against (`idiv 0x64` at `0x294e1`).
    pub const ROLL_LIMIT: u32 = ROLL_PERCENT;
    /// `rand() % 100 < 0x32` (`0x294e8`–`0x294eb`).
    pub const ALERT_CHANCE: u32 = 0x32;
    /// The week word gate `cmp [0xc4bc324],6` (`0x294ed`–`0x294f4`).
    pub const WEEK_LIMIT: u32 = 6;
    /// Onset values the marker branch special-cases (`0x2950d`, `0x29512`).
    pub const ONSET_BRANCHES: [i32; 2] = [2, 5];
    /// The marker value that suppresses the alert (`0x29517`).
    pub const ONSET_MARKER: i32 = 5;

    /// One record as the port's readers see it. Every word is named by the
    /// offset the native body reads; no unlisted word is interpreted.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct View {
        /// Record index (`0..13`).
        pub record: usize,
        /// Onset days (`+0x00`).
        pub onset: i32,
        /// Pass mode (`+0x04`).
        pub mode: i32,
        /// Kind (`+0x18`).
        pub kind: i32,
        /// Slot (`+0x1c`).
        pub slot: i32,
        /// Alert (`+0x20`), written by [`update`].
        pub alert: i32,
        /// Cooldown (`+0x24`).
        pub cooldown: i32,
        /// Duty (`+0x50`).
        pub head: i32,
        /// Readiness (`+0x54`).
        pub head_next: i32,
        /// Trust (`+0x78`).
        pub trust: i32,
        /// Step (`+0x80`).
        pub step: i32,
    }

    /// Read one record's named words; the record is not modified.
    pub fn view(records: &RecordBlock, index: usize) -> Result<View> {
        let record = records.get(index)?;
        Ok(View {
            record: index,
            onset: record.word(ONSET)?,
            mode: record.word(MODE)?,
            kind: record.word(KIND)?,
            slot: record.word(SLOT)?,
            alert: record.word(ALERT)?,
            cooldown: record.word(COOLDOWN)?,
            head: record.word(HEAD)?,
            head_next: record.word(HEAD_NEXT)?,
            trust: record.word(TRUST)?,
            step: record.word(STEP)?,
        })
    }

    /// Reproduce the per-record update at `0x29480`, in native order.
    ///
    /// The alert word is cleared first on every call (`0x29494`), then the ten
    /// gates are tested; `draw` is called exactly once, at the point the native
    /// body calls `rand` (`0x294da`), and only when every earlier gate opened.
    /// The return value is `true` when the alert word was set (`0x29520`).
    pub fn update(
        record: &mut Record,
        week: u32,
        draw: &mut dyn FnMut() -> Result<u32>,
    ) -> Result<bool> {
        record.set_word(ALERT, 0)?;
        let onset = record.word(ONSET)?;
        if onset <= 0
            || record.word(MARK_A)? != 0
            || record.word(HEAD)? <= 0
            || record.word(HEAD_NEXT)? <= 0
            || record.word(MODE_14)? == 6
            || record.word(SLOT)? != 0
            || record.word(KIND)? != 0
        {
            return Ok(false);
        }
        // `0x294da`–`0x294eb`: one draw against 100, then the `< 0x32` gate.
        let drawn = draw()?;
        if drawn >= ALERT_CHANCE
            || week >= WEEK_LIMIT
            || record.word(BRANCH)? != 0
            || record.word(PROGRESS)? < i32::try_from(ROLL_LIMIT).unwrap_or(100)
        {
            return Ok(false);
        }
        if ONSET_BRANCHES.contains(&onset) && record.word(MARKER)? == ONSET_MARKER {
            return Ok(false);
        }
        record.set_word(ALERT, 1)?;
        Ok(true)
    }

    /// The number of records one block carries.
    pub const COUNT: usize = RECORD_COUNT;
}

/// The implemented per-record update: [`patient::update`] over the session's
/// roll stream.
///
/// The native `rand` stream is process-scoped, not part of `save.dat`, so a
/// resumed session starts a fresh stream exactly as the original does; this
/// hook keeps its stream in the hook instead of the port section. A pass whose
/// records all stay gated never draws, which is why a host without the
/// session-seed service can still run the tick loop until a record reaches the
/// roll gate; at that point the update fails by name instead of reading a
/// clock.
#[derive(Debug, Default)]
pub struct PatientUpdateHook {
    rolls: Option<Rolls>,
    week: u32,
}

impl PatientUpdateHook {
    /// A hook over one explicit stream (the replay and test entry).
    pub fn with_rolls(rolls: Rolls) -> Self {
        Self {
            rolls: Some(rolls),
            week: 0,
        }
    }

    /// Begin the session-seed handover the host's worker samples
    /// (`srand` at `0x41017` takes one word).
    pub fn seed(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.rolls = Some(Rolls::from_host(host, client)?);
        Ok(())
    }

    /// Whether the stream exists; a hook without one has no seed service.
    pub const fn has_stream(&self) -> bool {
        self.rolls.is_some()
    }

    /// Poll a pending seed handover; `true` once the stream exists.
    pub fn ready(&mut self) -> Result<bool> {
        match self.rolls.as_mut() {
            Some(rolls) => rolls.ready(),
            None => Ok(false),
        }
    }

    /// The stream, for the examination entry that draws its own words from the
    /// same session seed.
    pub fn rolls_mut(&mut self) -> Option<&mut Rolls> {
        self.rolls.as_mut()
    }

    /// The week word the update reads (`0xC4BC324`).
    pub const fn week(&self) -> u32 {
        self.week
    }
}

impl RecordHook for PatientUpdateHook {
    fn update(&mut self, index: usize, record: &mut Record) -> Result<()> {
        let week = self.week;
        let Some(rolls) = self.rolls.as_mut() else {
            bail!(
                "record {index}: the per-record update at RVA {:#x} reached its random gate \
                 with no session seed: the host exposes no session-seed service (srand at \
                 RVA {:#x})",
                patient::UPDATE_RVA,
                SRAND_SITE
            );
        };
        let mut draw = || rolls.outcome(patient::ROLL_LIMIT).map(|(drawn, _)| drawn);
        patient::update(record, week, &mut draw)?;
        Ok(())
    }

    fn observe_week(&mut self, week: u32) {
        self.week = week;
    }
}


// ---------------------------------------------------------------------------
// A2. Day counter, save deadline, HUD and slot labels
// ---------------------------------------------------------------------------

/// Native address of the day counter (`0xC4BC320`, `+8` of the state block at
/// `0xC4BC318`).
pub const DAY_COUNTER: u32 = 0xC4_BC320;
/// The `0x3C` the day counter is compared against: at `0x27b26` (schedule pass)
/// and at `0x27cfb` (full-state write deadline).
///
/// The operand is the day counter, so the unit is days: the same word feeds the
/// weekly flag (`day > 7 && day % 7 == 1`, `0x27b67`–`0x27b8c`), the day-36 gate
/// (`0x27be3`) and the day-indexed schedule dispatch (`0x7990`).
pub const AUTOSAVE_DEADLINE: u32 = 0x3C;
/// Days in one native week, from the `% 7` in the weekly flag (`0x27b7f`).
pub const DAYS_PER_WEEK: u32 = 7;
/// The day-36 milestone (`cmp esi,0x24` at `0x27be3`).
pub const DAY_MILESTONE: u32 = 0x24;
/// `%d` placeholders the HUD and slot labels carry.
pub const HUD_DAY_FORMAT: &str = "DAY   %d";
const SLOT_FORMAT: &str = "DATA  %d";
const SLOT_AUTOSAVE_FORMAT: &str = "DATA  %d  -AUTOSAVE-";
/// Byte size of one `save.dat` slot record (`imul eax,[ebp+8],0xC18` at
/// `0x30ab2`, `0x30b64`).
pub const SAVE_SLOT_BYTES: usize = 0xC18;
/// Slot records `save.dat` carries (`0xFDF8 / 0xC18`).
pub const SAVE_DAT_SLOTS: usize = 21;

/// The HUD day label, formatted the way `0x24e82` does with the `DAY   %d`
/// literal at RVA `0x50910` (three spaces).
pub fn day_label(day: u32) -> String {
    HUD_DAY_FORMAT.replacen("%d", &day.to_string(), 1)
}

/// A slot label: `DATA  %d  -AUTOSAVE-` (RVA `0x508d0`) when `autosave`, else
/// `DATA  %d` (RVA `0x508fc`), as the builder at `0x24b95`–`0x24bac` chooses.
pub fn slot_label(slot: u32, autosave: bool) -> String {
    let format = if autosave {
        SLOT_AUTOSAVE_FORMAT
    } else {
        SLOT_FORMAT
    };
    format.replacen("%d", &slot.to_string(), 1)
}

/// The day counter and what one advance changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayChange {
    /// The counter after the advance.
    pub day: u32,
    /// `0x27b67`–`0x27b8c`: `day > 7 && day % 7 == 1`.
    pub weekly: bool,
    /// `0x27be3`: `day == 0x24`.
    pub milestone: bool,
    /// `0x27b26`: the schedule pass runs while the counter is below
    /// [`AUTOSAVE_DEADLINE`].
    pub scheduled: bool,
    /// `0x27cfb`: the full-state write runs while the counter is below the
    /// deadline, and is skipped once it is reached.
    pub deadline_open: bool,
    /// The HUD label for this day (`0x24e82`).
    pub hud: String,
}

/// The day counter (`0xC4BC320`) and the week word beside it (`0xC4BC324`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DayLoop {
    day: u32,
    week: u32,
}

impl DayLoop {
    /// State at boot: both words zero (the BSS block).
    pub const fn new() -> Self {
        Self { day: 0, week: 0 }
    }

    /// Counter value.
    pub const fn day(self) -> u32 {
        self.day
    }

    /// The word at `0xC4BC324`, carried verbatim.
    ///
    /// The new-game path stores 1 (`mov dword ptr [0xC4BC324], 1` @ `0x4084e4`)
    /// and every day advance clears it (`mov dword ptr [0xC4BC324], 0` @
    /// `0x427b36`). The screens that compare it with 6 (`0x4156dc`, `0x4294ed`,
    /// `0x42a473`, `0x42bb9f`, `0x441647`, `0x44191a`, `0x446f9e`) are not
    /// recovered, so the port only carries the word instead of interpreting it.
    pub const fn week(self) -> u32 {
        self.week
    }

    /// The new-game store pair: day = 1 (`0x4084c6`), week = 1 (`0x4084e4`).
    pub const fn start() -> Self {
        Self { day: 1, week: 1 }
    }

    /// Restore both words taken from a snapshot.
    pub const fn with(day: u32, week: u32) -> Self {
        Self { day, week }
    }

    /// `day + 1` (`0x27b17`–`0x27b22`) plus the branches the same word feeds.
    pub fn advance(&mut self) -> DayChange {
        self.day = self.day.wrapping_add(1);
        // The same body clears the week word (`0x427b36`).
        self.week = 0;
        let day = self.day;
        DayChange {
            day,
            weekly: day > DAYS_PER_WEEK && day % DAYS_PER_WEEK == 1,
            milestone: day == DAY_MILESTONE,
            scheduled: day < AUTOSAVE_DEADLINE,
            deadline_open: day < AUTOSAVE_DEADLINE,
            hud: day_label(day),
        }
    }

    /// Whether the full-state write still runs at the current counter
    /// (`0x27cfb`: `cmp [0xC4BC320], 0x3C` / `jge` skip).
    pub const fn deadline_open(self) -> bool {
        self.day < AUTOSAVE_DEADLINE
    }
}

// ---------------------------------------------------------------------------
// A3. The rules state and the harness
// ---------------------------------------------------------------------------

/// Bytes of one rules port section before the record block: the day word
/// (`0xC4BC320`), the week word (`0xC4BC324`) and the pass count.
pub const PORT_HEAD_BYTES: usize = 4 + 4 + 8;
/// Bytes of one rules port section: header plus the 13-record block.
pub const PORT_BYTES: usize = PORT_HEAD_BYTES + RECORD_BLOCK_BYTES;

/// The day word of one rules port section (`GameState::port_bytes`).
///
/// A DATA slot carries this section as its blob payload (the day path writes
/// `SaveBlob::new(system, port_bytes())`); the list needs the day word without
/// restoring a live machine, so this reader applies the same length check
/// `restore_port` does.
pub fn port_day(bytes: &[u8]) -> Result<u32> {
    if bytes.len() != PORT_BYTES {
        bail!("rules port section length {} != {PORT_BYTES}", bytes.len());
    }
    Ok(u32::from_le_bytes(bytes[..4].try_into().unwrap()))
}

/// Rules state: the day counter, the record block and the `system.dat` table the
/// save carries.
#[derive(Clone, Debug)]
pub struct GameState<H: RecordHook = OpenRecordHook> {
    day: DayLoop,
    records: RecordBlock,
    system: SystemTable,
    passes: u64,
    hook: H,
}

impl<H: RecordHook> GameState<H> {
    /// Boot state: day counter 0, zeroed record block, and the `system.dat`
    /// bytes the saves carry.
    pub const fn new(system: SystemTable, hook: H) -> Self {
        Self {
            day: DayLoop::new(),
            records: RecordBlock::zeroed(),
            system,
            passes: 0,
            hook,
        }
    }

    /// The counter.
    pub const fn day(&self) -> DayLoop {
        self.day
    }

    /// The week word beside the day counter (`0xC4BC324`).
    pub const fn week(&self) -> u32 {
        self.day.week()
    }

    /// The campaign start a new game lands on: day = 1 (`0x4084c6`) and
    /// week = 1 (`0x4084e4`).
    ///
    /// The native new-game branch (`0x408369`) writes these two words among
    /// the rest of the fresh campaign state; the port carries the two words it
    /// models and leaves the record block and the pass count untouched (a new
    /// campaign starts from the boot-zeroed block).
    pub fn start_campaign(&mut self) {
        self.day = DayLoop::start();
    }

    /// The record block.
    pub const fn records(&self) -> &RecordBlock {
        &self.records
    }

    /// The record block, for mutation.
    pub const fn records_mut(&mut self) -> &mut RecordBlock {
        &mut self.records
    }

    /// Passes run since boot.
    pub const fn passes(&self) -> u64 {
        self.passes
    }

    /// The injected record hook.
    pub const fn hook_mut(&mut self) -> &mut H {
        &mut self.hook
    }

    /// Replace the `system.dat` table, keeping the day, the record block, the
    /// pass count and the injected hook.
    ///
    /// The native reader replaces the table before the state block is used;
    /// the port keeps the hook because its random stream is session-scoped
    /// (`srand` at `0x41017`) and a table swap does not reseed it.
    pub fn replace_system(&mut self, system: SystemTable) {
        self.system = system;
    }

    /// Hand the live week word to the hook before a day advance clears it
    /// (`0x427b36`).
    pub fn sync_hook_week(&mut self) {
        self.hook.observe_week(self.day.week());
    }

    /// The table the save blob carries.
    pub const fn system(&self) -> &SystemTable {
        &self.system
    }

    /// The table, for the words the native code writes outside the day path:
    /// the slot writer stores the written record index in `system.dat[0]`
    /// (`0x430b07`) and the delete path stores `-1` (`0x4310be`).
    pub const fn system_mut(&mut self) -> &mut SystemTable {
        &mut self.system
    }

    /// One record pass (`0x27c50`–`0x27cf5`), in the native loop order.
    ///
    /// The week word is handed to the hook first: the update at `0x29480`
    /// reads `0xC4BC324` directly, so a hook that reproduces it must see the
    /// same value the pass is about to leave in place for the day.
    pub fn pass(&mut self) -> Result<PassReport> {
        let week = self.day.week();
        let Self {
            records,
            hook,
            passes,
            ..
        } = self;
        *passes += 1;
        hook.observe_week(week);
        records.advance(hook)
    }

    /// One day advance (`0x27b17`), including the full-state write the
    /// deadline at `0x27cfb` guards.
    ///
    /// The native write at `0x27d12`–`0x27d47` rewrites `system\system.dat`
    /// whole (`fwrite(0xC4CEAA0, 0x414, 1, file)`); the port writes
    /// [`Slot::Autosave`] instead, because a [`SaveBlob`] carries that same
    /// table plus the port's own state and the client's Save namespace is the
    /// only writable surface (`crate::save`).
    pub fn advance_day(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> Result<(DayChange, Option<Slot>)> {
        // The update at `0x29480` reads `0xC4BC324` directly; the day body
        // clears it, so the hook sees the value the day path starts from.
        self.sync_hook_week();
        let change = self.day.advance();
        if !change.deadline_open {
            return Ok((change, None));
        }
        let slot = Slot::Autosave;
        let blob = SaveBlob::new(self.system.clone(), self.port_bytes());
        save::write_slot(host, client, slot, &blob)?;
        Ok((change, Some(slot)))
    }

    /// The port section of a save: day counter, week word, pass count and the
    /// record block, in that order.
    pub fn port_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(PORT_BYTES);
        out.extend_from_slice(&self.day.day().to_le_bytes());
        out.extend_from_slice(&self.day.week().to_le_bytes());
        out.extend_from_slice(&self.passes.to_le_bytes());
        out.extend_from_slice(&self.records.bytes());
        out
    }

    /// Replace the rules state from a port section; a malformed section fails by
    /// name before anything is replaced.
    pub fn restore_port(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != PORT_BYTES {
            bail!("rules port section length {} != {PORT_BYTES}", bytes.len());
        }
        let day = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let week = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let passes = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let records = RecordBlock::parse(&bytes[16..])?;
        self.day = DayLoop::with(day, week);
        self.passes = passes;
        self.records = records;
        Ok(())
    }
}

impl<H: RecordHook> crate::vm::TickHooks for GameState<H> {
    /// One admitted tick runs one record pass.
    ///
    /// The native cadence of the record loop is not established: the loop has no
    /// direct caller anywhere in `.text` and is reached through the interface
    /// dispatch of `docs/native-api/pasture.md` §5, so the tick stage is where the
    /// port places it. The pass itself is the measured code; this placement is a
    /// port decision.
    fn advance_rules(&mut self, _tick: &Tick) -> Result<()> {
        self.pass()?;
        Ok(())
    }
}

/// One step of a replay script.
///
/// Batch B (08.8.2) and batch C (08.8.3) append their steps here; batch A has
/// the record pass and the day advance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleOp {
    /// One record pass.
    Pass,
    /// One day advance with its guarded full-state write.
    Day,
}

/// The observable trace of a replay: one line per step, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transcript {
    pub lines: Vec<String>,
}

impl Transcript {
    /// The trace as one string, for comparison and for failure messages.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }
}

/// Replays `ops` over `state`, writing saves through `host`.
///
/// Every step appends a line built only from state the step changed, so two runs
/// over the same start state and the same script produce the same transcript.
pub fn replay<H: RecordHook>(
    state: &mut GameState<H>,
    ops: &[RuleOp],
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Transcript> {
    let mut transcript = Transcript::default();
    for op in ops {
        match op {
            RuleOp::Pass => {
                let report = state.pass()?;
                transcript.lines.push(format!(
                    "pass {} advanced={} gated={} cleared={} cooldowns={}",
                    state.passes(),
                    report.advanced,
                    report.gated,
                    report.cleared,
                    report.cooldowns
                ));
            }
            RuleOp::Day => {
                let (change, slot) = state.advance_day(host, client)?;
                transcript.lines.push(format!(
                    "day {} weekly={} milestone={} scheduled={} deadline={} hud={} slot={}",
                    change.day,
                    change.weekly,
                    change.milestone,
                    change.scheduled,
                    change.deadline_open,
                    change.hud,
                    slot.map(|slot| slot_label(change.day, matches!(slot, Slot::Autosave)))
                        .unwrap_or_else(|| "none".to_owned())
                ));
            }
        }
    }
    Ok(transcript)
}

// --- batch B (08.8.2) appends its implementation below this line ---

use crysirror_core::{
    random::Mt19937,
    service::{SessionSeedQuery, SessionSeedSource, SessionSeedState},
};

// ---------------------------------------------------------------------------
// B0. Probability rolls: session seed plus the shared random source
// ---------------------------------------------------------------------------

/// Where the program seeds its CRT stream: `srand` at RVA `0x41017`, fed with
/// `GetTickCount` (doc §4.4).
///
/// The port does not read a tick count. The seed arrives as session seed words
/// from the host ([`HostServices::begin_session_seed`], whose contract forbids an
/// ambient/simulation clock fallback), so a session replays from its seed words
/// and a roll can never silently pick up wall-clock time.
pub const SRAND_SITE: u32 = 0x41017;

/// The seven `rand` anchors the §4.4 census names out of its 92 call sites in 46
/// bodies; the `probability-rolls` row of [`BEHAVIOURS`] carries the first.
pub const RAND_SITES: [u32; 7] = [0x1240, 0x32a5, 0x7b88, 0x8100, 0x9daa, 0x378c3, 0x39130];

/// The bound a percent roll compares against: the outcome sites have the shape
/// `rand() % 100 < threshold`.
pub const ROLL_PERCENT: u32 = 100;

/// Words in the shared [`Mt19937`] state (624 x 32 bit).
const ROLL_WORDS: usize = 624;

/// The program's random stream.
///
/// Native evidence: 92 `rand` call sites in 46 bodies (doc §4.4, anchors
/// [`RAND_SITES`]) drawing from one CRT stream, seeded once by `srand` at
/// [`SRAND_SITE`]. Every site uses the CRT shape `rand() % n`, a uniform draw
/// over `0..n`, and compares it against a threshold.
///
/// Port: the seed comes from the host's session-seed service and the stream is
/// the shared [`Mt19937`], not the CRT's 15-bit LCG. The draw *shape* is the
/// same (uniform over `0..n`, one state step per draw); the sequence is not the
/// CRT's. Same seed words, same rolls; a roll before the seed arrives fails by
/// name instead of falling back to a clock, so non-determinism is never a
/// "known limitation" of this port.
pub struct Rolls {
    stream: Option<Mt19937>,
    admission: Option<(ClientId, Box<dyn SessionSeedQuery>)>,
}

impl Rolls {
    /// A stream over one explicit seed word; the replay and test entry.
    pub fn with_seed(seed: u32) -> Self {
        Self {
            stream: Some(Mt19937::new(seed)),
            admission: None,
        }
    }

    /// Ask the host for the session's seed word (`srand` takes one `u32`); poll
    /// with [`Rolls::ready`] until it arrives.
    pub fn from_host(host: &mut dyn HostServices, client: ClientId) -> Result<Self> {
        let admission = host.begin_session_seed(client, SessionSeedSource::Os { words: 1 })?;
        Ok(Self {
            stream: None,
            admission: Some((client, admission)),
        })
    }

    /// Poll the pending admission: `true` once the stream exists, `false` while
    /// the host's worker is still sampling.
    pub fn ready(&mut self) -> Result<bool> {
        let Some((client, query)) = self.admission.as_mut() else {
            return Ok(self.stream.is_some());
        };
        match query.poll()? {
            SessionSeedState::Pending => Ok(false),
            SessionSeedState::Ready(material) => {
                if material.client != *client {
                    bail!(
                        "session seed of client {} handed to client {} (srand at RVA {SRAND_SITE:#x})",
                        material.client.0,
                        client.0
                    );
                }
                if material.words.len() != 1 {
                    bail!(
                        "session seed words {} != 1 (srand takes one u32 at RVA {SRAND_SITE:#x})",
                        material.words.len()
                    );
                }
                self.stream = Some(Mt19937::new(material.words[0]));
                self.admission = None;
                Ok(true)
            }
            SessionSeedState::Failed(error) => {
                bail!("session seed at RVA {SRAND_SITE:#x}: {error}")
            }
            SessionSeedState::Cancelled => {
                bail!("session seed at RVA {SRAND_SITE:#x} was cancelled")
            }
        }
    }

    /// `rand() % bound`: a uniform draw over `0..bound`.
    pub fn below(&mut self, bound: u32) -> Result<u32> {
        if bound == 0 {
            bail!("roll bound 0 would divide by zero at a §4.4 `rand` site");
        }
        let range = i32::try_from(bound)
            .map_err(|_| anyhow::anyhow!("roll bound {bound} is outside the signed draw range"))?;
        let stream = self.stream.as_mut().ok_or_else(|| {
            anyhow::anyhow!("roll before the session seed is ready (srand at RVA {SRAND_SITE:#x})")
        })?;
        Ok(stream.signed_remainder(range) as u32)
    }

    /// `rand() % 100 < percent`: the compare that gates an outcome branch, with
    /// the drawn value it compared.
    ///
    /// Both bounds consume one draw, exactly as the native compare does, so a
    /// `0` threshold (never true) and a `100` threshold (always true) still
    /// advance the stream.
    pub fn outcome(&mut self, percent: u32) -> Result<(u32, bool)> {
        if percent > ROLL_PERCENT {
            bail!("outcome {percent}% is outside the {ROLL_PERCENT}-value roll");
        }
        let drawn = self.below(ROLL_PERCENT)?;
        Ok((drawn, drawn < percent))
    }

    /// The stream for a save: the 624 words and the cursor, or `None` before the
    /// session seed arrived.
    pub fn state(&self) -> Option<([u32; ROLL_WORDS], usize)> {
        self.stream.as_ref().map(|stream| {
            let (words, cursor) = stream.state();
            (*words, cursor)
        })
    }

    /// Resume a saved stream; a malformed state fails by name.
    pub fn restore(&mut self, words: [u32; ROLL_WORDS], cursor: usize) -> Result<()> {
        self.stream = Some(
            Mt19937::from_state(words, cursor)
                .map_err(|error| anyhow::anyhow!("roll stream state: {error}"))?,
        );
        self.admission = None;
        Ok(())
    }
}

impl std::fmt::Debug for Rolls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rolls")
            .field("stream", &self.stream.is_some())
            .field("pending", &self.admission.is_some())
            .finish()
    }
}

// ---------------------------------------------------------------------------
// B1. Shop and economy: unit price, purchase/held quantity, cost, funds, %d.%dK
// ---------------------------------------------------------------------------

// The shop screen's six labels are game text, so they are spelled in
// `docs/native-api/pasture.md` §4.4 and cited here only by RVA: entry `0x19520`,
// row `0x1a720`, amount label `0x1dfc5`. Repo sources stay free of pool text
// (`tests/text.rs::test_sources_embed_no_game_text`).

/// One shop row: the unit price the screen prints and the held quantity it
/// counts.
///
/// The catalogue itself is the game's data (the adapter supplies it), not a
/// table this module invents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub unit_price: u32,
    pub held: u32,
}

/// One accepted purchase: the cost paid and the two words it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Purchase {
    pub item: usize,
    pub quantity: u32,
    pub cost: u32,
    /// Research funds after the payment (`0x1a720` prints them).
    pub funds: u32,
    /// Held quantity of the row after the purchase.
    pub held: u32,
}

/// Research funds and the catalogue a purchase draws on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Economy {
    funds: u32,
    items: Vec<Item>,
}

impl Economy {
    /// Funds and catalogue as the game's data carries them.
    pub fn new(funds: u32, items: Vec<Item>) -> Self {
        Self { funds, items }
    }

    /// The research funds (`0x1a720`).
    pub const fn funds(&self) -> u32 {
        self.funds
    }

    /// Held quantity of one row.
    pub fn held(&self, item: usize) -> Result<u32> {
        let row = self
            .items
            .get(item)
            .ok_or_else(|| anyhow::anyhow!("shop item {item} out of range 0..{}", self.items.len()))?;
        Ok(row.held)
    }

    /// A purchase: `cost = unit price x purchase quantity`, paid out of the
    /// research funds and added to the row's held quantity.
    ///
    /// The labels and the screen they sit on are measured (`0x19520` entry,
    /// `0x1a720` row, `0x1dfc5` amount label); the arithmetic is their reading,
    /// and the native store order is not recovered. A purchase the funds cannot
    /// cover, a zero quantity and a word that cannot hold the result are all
    /// refused before a single word changes, so a rejected purchase leaves the
    /// funds and the holdings exactly as they were.
    pub fn purchase(&mut self, item: usize, quantity: u32) -> Result<Purchase> {
        let row = self
            .items
            .get(item)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("shop item {item} out of range 0..{}", self.items.len()))?;
        if quantity == 0 {
            bail!("purchase quantity 0 for shop item {item}: nothing to buy");
        }
        let cost = row.unit_price.checked_mul(quantity).ok_or_else(|| {
            anyhow::anyhow!(
                "cost does not fit a word: unit price {} x purchase quantity {quantity}",
                row.unit_price
            )
        })?;
        if cost > self.funds {
            bail!(
                "cost {cost} exceeds the research funds {} for shop item {item}: purchase refused",
                self.funds
            );
        }
        let held = row.held.checked_add(quantity).ok_or_else(|| {
            anyhow::anyhow!("held quantity does not fit a word: {} + {quantity}", row.held)
        })?;
        self.funds -= cost;
        self.items[item].held = held;
        Ok(Purchase {
            item,
            quantity,
            cost,
            funds: self.funds,
            held,
        })
    }
}

/// The `%d.%dK` label the shop prints beside the research funds (RVA
/// `0x1dfc5`): whole
/// thousands, then the hundreds digit, truncated. No rounding, no padding, and
/// the integer part is `0` below one thousand, which is what two `%d`s do.
pub fn funds_label(funds: u32) -> String {
    format!("{}.{}K", funds / 1_000, funds % 1_000 / 100)
}

// ---------------------------------------------------------------------------
// B2. Action selection and map/room navigation
// ---------------------------------------------------------------------------

/// The day's action: one choice a day, picked from the day's menu.
///
/// The menu entries are the game's data (the adapter supplies the ids). The
/// port reproduces the selection contract: one choice per day, an out-of-range
/// index refused by name, and the choice cleared when the day advances. That
/// once-per-day rule is a port decision: the census anchors the action screen
/// (`0x43575`, `0x19520`, whose label is spelled in the doc) and the day
/// counter, not the menu table.
#[derive(Debug)]
pub struct Actions {
    menu: Vec<u32>,
    chosen: Option<usize>,
}

impl Actions {
    /// A day's menu, in the order it is displayed.
    pub fn new(menu: Vec<u32>) -> Self {
        Self {
            menu,
            chosen: None,
        }
    }

    /// The chosen index, `None` while the day has no action yet.
    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    /// Choose this day's action; a second choice the same day is refused.
    pub fn choose(&mut self, index: usize) -> Result<u32> {
        if let Some(chosen) = self.chosen {
            bail!("action {chosen} is already chosen for this day; advance the day first");
        }
        let id = self
            .menu
            .get(index)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("action {index} out of range 0..{}", self.menu.len()))?;
        self.chosen = Some(index);
        Ok(id)
    }

    /// A new day admits a new choice.
    pub fn clear(&mut self) {
        self.chosen = None;
    }
}

/// Map/room navigation (`0x43575` for the action screen, `0x19520` for the map
/// entry the shop is reached from): the rooms the map offers and the room the
/// player stands in.
///
/// The room ids and their order are the game's data (the adapter supplies them);
/// travelling to an id the map does not offer fails by name instead of moving
/// the player to a stand-in room.
#[derive(Debug)]
pub struct Navigation {
    rooms: Vec<u32>,
    at: usize,
}

impl Navigation {
    /// The map's rooms plus the starting room index.
    pub fn new(rooms: Vec<u32>, at: usize) -> Result<Self> {
        if rooms.is_empty() {
            bail!("map has no rooms: navigation has no destination");
        }
        if at >= rooms.len() {
            bail!("start room {at} out of range 0..{}", rooms.len());
        }
        Ok(Self { rooms, at })
    }

    /// Move to `room`; a room the map does not offer is refused by name.
    pub fn travel(&mut self, room: u32) -> Result<u32> {
        let at = self
            .rooms
            .iter()
            .position(|entry| *entry == room)
            .ok_or_else(|| anyhow::anyhow!("room {room} is not on this map"))?;
        self.at = at;
        Ok(self.rooms[at])
    }
}

// ---------------------------------------------------------------------------
// B3. The batch-B state, its save section and the replay
// ---------------------------------------------------------------------------

/// Batch-B rules state: the economy, the day's action menu and room, and the
/// roll stream.
///
/// The batch leaves run concurrently and append their own state next to batch
/// A's [`GameState`] instead of editing it; the adapter leaf (08.10) composes
/// both into the machine's hooks and the save blob.
#[derive(Debug)]
pub struct DayState {
    economy: Economy,
    actions: Actions,
    map: Navigation,
    rolls: Rolls,
}

impl DayState {
    /// The state a day starts from.
    pub fn new(economy: Economy, actions: Actions, map: Navigation, rolls: Rolls) -> Self {
        Self {
            economy,
            actions,
            map,
            rolls,
        }
    }

    /// A new day admits a new action (the day counter itself lives in
    /// [`GameState`]).
    pub fn next_day(&mut self) {
        self.actions.clear();
    }

    /// The batch-B port section: the research funds, the catalogue and its held
    /// quantities, the day's choice, the current room index, and the roll stream.
    ///
    /// A save that dropped these words would reset the funds, the holdings and
    /// the stream, so a resumed session would draw different rolls from the same
    /// seed; the section is what keeps "same seed, same rolls" true across a
    /// load.
    pub fn port_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + self.economy.items.len() * 8);
        out.extend_from_slice(&self.economy.funds.to_le_bytes());
        out.extend_from_slice(&(self.economy.items.len() as u32).to_le_bytes());
        for item in &self.economy.items {
            out.extend_from_slice(&item.unit_price.to_le_bytes());
            out.extend_from_slice(&item.held.to_le_bytes());
        }
        let chosen = self.actions.chosen.map_or(u32::MAX, |index| index as u32);
        out.extend_from_slice(&chosen.to_le_bytes());
        out.extend_from_slice(&(self.map.at as u32).to_le_bytes());
        match self.rolls.state() {
            Some((words, cursor)) => {
                out.extend_from_slice(&1u32.to_le_bytes());
                for word in words {
                    out.extend_from_slice(&word.to_le_bytes());
                }
                out.extend_from_slice(&(cursor as u32).to_le_bytes());
            }
            None => out.extend_from_slice(&0u32.to_le_bytes()),
        }
        out
    }

    /// Replace the batch-B state from a port section; a malformed section fails
    /// by name before anything is replaced.
    pub fn restore_port(&mut self, bytes: &[u8]) -> Result<()> {
        let mut cursor = SectionCursor::new(bytes, "batch-B port section");
        let funds = cursor.word("research funds")?;
        let count = cursor.word("shop item count")? as usize;
        // Bound the allocation from the section length before reserving, so a
        // corrupt count cannot ask for gigabytes.
        let section_end = count
            .checked_mul(8)
            .and_then(|words| words.checked_add(8 + 12))
            .ok_or_else(|| {
                anyhow::anyhow!("batch-B port section shop item count {count} overflows")
            })?;
        if bytes.len() < section_end {
            bail!(
                "batch-B port section holds {} bytes, expected at least {section_end} for {count} shop items",
                bytes.len()
            );
        }
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            let unit_price = cursor.word("unit price")?;
            let held = cursor.word("held quantity")?;
            items.push(Item { unit_price, held });
        }
        let chosen = cursor.word("action")?;
        let room = cursor.word("room index")? as usize;
        let present = cursor.word("roll stream flag")?;
        let rolls = match present {
            0 => Rolls {
                stream: None,
                admission: None,
            },
            1 => {
                let mut words = [0u32; ROLL_WORDS];
                for word in words.iter_mut() {
                    *word = cursor.word("roll stream word")?;
                }
                let cursor_at = cursor.word("roll stream cursor")? as usize;
                let mut rolls = Rolls {
                    stream: None,
                    admission: None,
                };
                rolls.restore(words, cursor_at)?;
                rolls
            }
            other => bail!("batch-B port section roll stream flag {other} is not 0 or 1"),
        };
        if cursor.remaining() != 0 {
            bail!(
                "batch-B port section carries {} trailing bytes",
                cursor.remaining()
            );
        }
        if room >= self.map.rooms.len() {
            bail!("batch-B port section room {room} is not on this map");
        }
        let chosen = match chosen {
            u32::MAX => None,
            index if (index as usize) < self.actions.menu.len() => Some(index as usize),
            index => bail!("batch-B port section action {index} is not on this menu"),
        };
        self.economy = Economy { funds, items };
        self.actions.chosen = chosen;
        self.map.at = room;
        self.rolls = rolls;
        Ok(())
    }
}

/// Reads the batch-B port section word by word, failing by name past its end.
struct SectionCursor<'a> {
    bytes: &'a [u8],
    at: usize,
    what: &'static str,
}

impl<'a> SectionCursor<'a> {
    const fn new(bytes: &'a [u8], what: &'static str) -> Self {
        Self { bytes, at: 0, what }
    }

    fn word(&mut self, name: &str) -> Result<u32> {
        let end = self.at + 4;
        let raw = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| anyhow::anyhow!("{} ends before {name}", self.what))?;
        self.at = end;
        Ok(u32::from_le_bytes(raw.try_into().unwrap()))
    }

    const fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }
}

/// One step of a batch-B replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayOp {
    /// One day advance through batch A's measured day path
    /// ([`GameState::advance_day`]), then the new day's empty action.
    Day,
    /// A shop purchase: buy `quantity` of catalogue row `item`.
    Buy { item: usize, quantity: u32 },
    /// The day's action: choose menu entry `index`.
    Choose { index: usize },
    /// Map/room navigation to room id `room`.
    Travel { room: u32 },
    /// One outcome roll: `rand() % 100 < percent`.
    Roll { percent: u32 },
}

/// Replays `ops` over the batch-B state and batch A's [`GameState`], writing
/// saves through `host`.
///
/// Every step appends a line built only from the words it changed, so the same
/// start state, the same script and the same seed produce the same transcript.
pub fn replay_day<H: RecordHook>(
    day: &mut DayState,
    game: &mut GameState<H>,
    ops: &[DayOp],
    host: &mut dyn HostServices,
    client: ClientId,
) -> Result<Transcript> {
    let mut transcript = Transcript::default();
    for op in ops {
        match *op {
            DayOp::Day => {
                let (change, slot) = game.advance_day(host, client)?;
                day.next_day();
                transcript.lines.push(format!(
                    "day {} weekly={} hud={} slot={} funds={} funds_label={} action={}",
                    change.day,
                    change.weekly,
                    change.hud,
                    slot.map(|slot| slot_label(change.day, matches!(slot, Slot::Autosave)))
                        .unwrap_or_else(|| "none".to_owned()),
                    day.economy.funds(),
                    funds_label(day.economy.funds()),
                    day.actions
                        .chosen()
                        .map_or_else(|| "none".to_owned(), |index| index.to_string())
                ));
            }
            DayOp::Buy { item, quantity } => {
                let purchase = day.economy.purchase(item, quantity)?;
                transcript.lines.push(format!(
                    "buy item={} quantity={} cost={} funds={} held={}",
                    purchase.item, purchase.quantity, purchase.cost, purchase.funds, purchase.held
                ));
            }
            DayOp::Choose { index } => {
                let id = day.actions.choose(index)?;
                transcript
                    .lines
                    .push(format!("action index={index} id={id}"));
            }
            DayOp::Travel { room } => {
                let at = day.map.travel(room)?;
                transcript.lines.push(format!("travel room={at}"));
            }
            DayOp::Roll { percent } => {
                let (drawn, outcome) = day.rolls.outcome(percent)?;
                transcript
                    .lines
                    .push(format!("roll {drawn} < {percent} = {outcome}"));
            }
        }
    }
    Ok(transcript)
}

// --- batch C (08.8.3) appends its implementation below this line ---

// ---------------------------------------------------------------------------
// C0. Batch C evidence
// ---------------------------------------------------------------------------
//
// Every constant below was read from the profile build's bytes. Code sites are
// given as RVAs like the rest of this module (the listing prints VA, so RVA
// `0x28984` is `0x428984` there; the image base is `0x400000`); data words keep
// their absolute address, as batch A does.
//
// - Trust gate: `cmp $0x64, 0xC4BC684(%eax)` / `jl` at `0x28984`–`0x2898b`
//   skips the block when the word is signed-less than `0x64`; the same word
//   and immediate drive `cmovge` at `0x2891a`–`0x28924` for the selected
//   record index at `0xC4BC520`. `eax` is `index * 160` (`lea`/`shl` at
//   `0x28964`), so the word is record base `0xC4BC65C` + `0x28`.
// - Trust screen: the two builders that fill the screen's UI blocks start at
//   `0x42c9f` (block `0x4A64C0`) and `0x23000` (block `0x4A5B90`).
// - Dark web: the item labels are pool segments in `.rdata`; the recorded span
//   is `0x4ccc8`–`0x4cdc4` (`design.md`), and a raw UTF-16 scan of the same
//   `.rdata` places the first exact-text segment of each label at the ids
//   below. The pointer slot that addresses each label copy is not established,
//   so the ids are the census address of the segment, not a claim about a slot.
// - Onset counter: `mov 0xC4BC60C(%esi),%ecx` / `cmp $0xa,%ecx` / `jge`
//   (`0x47a8e`, `0x47ade`–`0x47ae1`) picks between the format table at
//   `0x47c208` (`lea (%ecx,%ecx,2)` then `push [0x47C208+eax*4]`, i.e. a
//   12-byte stride) and the `%d`-style format at `0x52410`; both paths reach
//   the draw at `0x47b82`.
// - Outing panel: the stored stage word `0xC4BD2CC` takes `1` at `0x140d2`,
//   `2` at `0x14208` and `0` at `0x143a2` (also `0x14470`, `0x190c6`); the
//   highlighted slot word `0xC4BD2D0` takes `esi+1` at `0x141b5` over the
//   three-slot loop `cmp $0x3,%esi` / `jl` at `0x14218`, the chosen word
//   `0xC4BD2D4` is `highlight + 0xC4BD2E0` at `0x141ee`–`0x14212`, and the
//   panel body starts at `0x144a0`.
// - Gallery: the two container literals are pushed at `0x52224`
//   (`0x476504`) and `0x52d8` (`0x4766c0`) and handed to the `.tad` loader
//   `0x64c0` like every other `pic\*.tad` site.

// ---------------------------------------------------------------------------
// C1. Trust/relationship screen and its 0x64 threshold
// ---------------------------------------------------------------------------

/// The trust/relationship screen: the record word at `+0x28`, the signed
/// `0x64` threshold that gates it, and the screen's label segments.
pub mod trust {
    use super::RecordBlock;
    use anyhow::Result;

    /// `[esi+0x28]`: the trust word (`cmp $0x64, 0xC4BC684(%eax)` at `0x28984`).
    pub const OFFSET: i32 = 0x28;
    /// Absolute address of record 0's trust word: `0xC4BC65C + 0x28`.
    pub const NATIVE_ADDR: u32 = 0xC4_BC684;
    /// The `0x64` (100) the word is compared against, signed.
    ///
    /// `jl` at `0x2898b` skips the block below the threshold, so the gate opens
    /// at or above it; `cmovge` at `0x28921` uses the same comparison for the
    /// selected record.
    pub const THRESHOLD: i32 = 0x64;
    /// Screen builder that fills UI block `0x4A64C0`.
    pub const SCREEN_RVA: u32 = 0x42C9F;
    /// Screen builder that fills UI block `0x4A5B90`.
    pub const PANEL_RVA: u32 = 0x23000;
    /// The three label segments the screen addresses, by pool id (segment RVA).
    ///
    /// A raw UTF-16 scan of `.rdata` gives these as the first exact-text
    /// segments; the slot that addresses each label is not established, so the
    /// port carries the ids and leaves the label-to-widget mapping to the screen
    /// builder it does not reproduce (the drawing belongs to the render row).
    pub const LABELS: [u32; 3] = [0x4_D060, 0x5_463E, 0x5_2536];

    /// The screen's view of one record.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct View {
        /// Record index the screen is showing.
        pub record: usize,
        /// The trust word as it sits in the record.
        pub trust: i32,
        /// `trust >= THRESHOLD`, signed, i.e. the gate at `0x28984` opens.
        pub qualifies: bool,
    }

    /// The gate itself: `cmp $0x64` / `jl`, signed.
    pub const fn qualifies(trust: i32) -> bool {
        trust >= THRESHOLD
    }

    /// Read the trust screen's view of `index`; the record is not modified.
    pub fn of(records: &RecordBlock, index: usize) -> Result<View> {
        let trust = records.get(index)?.word(OFFSET)?;
        Ok(View {
            record: index,
            trust,
            qualifies: qualifies(trust),
        })
    }
}

// ---------------------------------------------------------------------------
// C2. Dark-web and research items
// ---------------------------------------------------------------------------

/// The dark-web/research item catalogue: three label segments of `.rdata`
/// (`0x4ccc8`–`0x4cdc4` per `design.md`) and the item each one names.
pub mod dark_web {
    /// The `.rdata` span `design.md` records for this row.
    pub const LABEL_SPAN: (u32, u32) = (0x4_CCC8, 0x4_CDC4);

    /// Which research/contraband family an item belongs to; the labels are
    /// `contraband trade`, `forged data` and `virus research`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        Contraband,
        ForgedData,
        VirusResearch,
    }

    /// One catalogue row: the label's pool id and its family.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Item {
        pub label: u32,
        pub kind: Kind,
    }

    /// The catalogue, in the label order the `.rdata` scan gives.
    pub const ITEMS: [Item; 3] = [
        Item {
            label: 0x4_CCBC,
            kind: Kind::Contraband,
        },
        Item {
            label: 0x4_CBD0,
            kind: Kind::ForgedData,
        },
        Item {
            label: 0x4_CAEC,
            kind: Kind::VirusResearch,
        },
    ];

    /// The catalogue as the screen lists it: label ids in row order.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Menu {
        pub labels: [u32; 3],
    }

    impl Menu {
        /// The measured catalogue.
        pub const fn new() -> Self {
            Self {
                labels: [ITEMS[0].label, ITEMS[1].label, ITEMS[2].label],
            }
        }
    }

    impl Default for Menu {
        fn default() -> Self {
            Self::new()
        }
    }

    /// One catalogue row by family; an unknown family cannot exist, so the
    /// lookup is total.
    pub const fn item(kind: Kind) -> Item {
        match kind {
            Kind::Contraband => ITEMS[0],
            Kind::ForgedData => ITEMS[1],
            Kind::VirusResearch => ITEMS[2],
        }
    }
}

// ---------------------------------------------------------------------------
// C3. Onset days and the outing panel
// ---------------------------------------------------------------------------

/// The onset-day counter (`onset days`, drawn at `0x47b82`) and the outing
/// panel (`away...`, body at `0x144a0`, stage word `0xC4BD2CC`).
pub mod outbreak {
    use super::RecordBlock;
    use anyhow::{Result, bail};

    /// The counter's record word: `mov 0xC4BC60C(%esi),%ecx` at `0x47a8e`,
    /// i.e. the record's first word (structure base, `esi-0x50`).
    pub const ONSET_WORD: i32 = -0x50;
    /// `cmp $0xa,%ecx` at `0x447ade`: below ten the draw uses the format table,
    /// at or above it the formatted branch.
    pub const ONSET_LIMIT: i32 = 0xA;
    /// The counter's label segment (`onset days`), pool id.
    pub const LABEL_ID: u32 = 0x7_5554;
    /// The draw site both branches reach.
    pub const DRAW_RVA: u32 = 0x47B82;
    /// Format table for counts below the limit, indexed by `12 * count`
    /// (`lea (%ecx,%ecx,2)` then `push 0x47C208(,%eax,4)`).
    pub const SHORT_TABLE: u32 = 0x7_C208;
    /// Format used at or above the limit (`0x452410`, two numeric arguments).
    pub const LONG_FORMAT: u32 = 0x5_2410;

    /// Outing panel: panel body RVA and the words its state machine stores.
    pub const PANEL_RVA: u32 = 0x1_44A0;
    /// The `away...` label segment, pool id.
    pub const LABEL_ID_OUTING: u32 = 0x7_559C;
    /// Stored stage word, values `0`, `1`, `2`.
    pub const STAGE_ADDR: u32 = 0xC4_BD2CC;
    /// Highlighted slot word; `0` means none, `slot + 1` a selection.
    pub const HIGHLIGHT_ADDR: u32 = 0xC4_BD2D0;
    /// Chosen word; the native store is `highlight + 0xC4BD2E0`.
    pub const CHOSEN_ADDR: u32 = 0xC4_BD2D4;
    /// Window slot base added to the highlight when the pick is stored.
    pub const SLOT_BASE_ADDR: u32 = 0xC4_BD2E0;
    /// Stage transitions: to `1` at `0x140d2`, to `2` at `0x14208`, to `0`
    /// at `0x143a2`.
    pub const OPEN_RVA: u32 = 0x1_40D2;
    pub const PICK_RVA: u32 = 0x1_4208;
    pub const CLOSE_RVA: u32 = 0x1_43A2;
    /// The three-slot loop `cmp $0x3,%esi` / `jl` at `0x14218`.
    pub const SLOT_COUNT: u32 = 3;

    /// Where the draw takes its format from.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum LabelSource {
        /// A literal format string from the table at [`SHORT_TABLE`].
        Table { format: u32 },
        /// The formatted branch at [`LONG_FORMAT`].
        Formatted { format: u32 },
    }

    /// Pick the format source for `count`, reproducing `cmp $0xa` / `jge`.
    ///
    /// The native branch indexed the table with the raw count, so a negative
    /// count reads before the table; the port refuses it instead.
    pub fn label_source(count: i32) -> Result<LabelSource> {
        if count < 0 {
            bail!(
                "onset count {count} is negative; the table at {SHORT_TABLE:#x} is \
                 indexed by 12 * count (0x47b0b / 0x47b20)"
            );
        }
        if count < ONSET_LIMIT {
            Ok(LabelSource::Table {
                format: SHORT_TABLE + 12 * count as u32,
            })
        } else {
            Ok(LabelSource::Formatted {
                format: LONG_FORMAT,
            })
        }
    }

    /// The onset-day HUD's view of one record.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct View {
        pub record: usize,
        pub days: i32,
        pub source: LabelSource,
    }

    /// Read the onset counter of `index`; the record is not modified.
    pub fn of(records: &RecordBlock, index: usize) -> Result<View> {
        let days = records.get(index)?.word(ONSET_WORD)?;
        Ok(View {
            record: index,
            days,
            source: label_source(days)?,
        })
    }

    /// The stored stage word's values.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum Stage {
        /// `0`: the panel is not open.
        #[default]
        Closed,
        /// `1`: the slot list is up, nothing picked yet.
        Choosing,
        /// `2`: a slot was picked.
        Picked,
    }

    impl Stage {
        /// The value the native word holds.
        pub const fn code(self) -> i32 {
            match self {
                Stage::Closed => 0,
                Stage::Choosing => 1,
                Stage::Picked => 2,
            }
        }

        /// Decode a stored word; an unknown value fails by name.
        pub fn from_code(code: i32) -> Result<Self> {
            match code {
                0 => Ok(Stage::Closed),
                1 => Ok(Stage::Choosing),
                2 => Ok(Stage::Picked),
                other => bail!(
                    "outing stage {other} is not one of the three values stored at \
                     {STAGE_ADDR:#x} (0x140d2, 0x14208, 0x143a2)"
                ),
            }
        }
    }

    /// The outing panel's stored words, in port state.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Panel {
        stage: Stage,
        highlight: u32,
        chosen: u32,
    }

    impl Panel {
        /// The words at boot: everything zero.
        pub const fn new() -> Self {
            Self {
                stage: Stage::Closed,
                highlight: 0,
                chosen: 0,
            }
        }

        pub const fn stage(self) -> Stage {
            self.stage
        }

        /// The stored highlight word (`0` = none).
        pub const fn highlight(self) -> u32 {
            self.highlight
        }

        /// The stored chosen word.
        pub const fn chosen(self) -> u32 {
            self.chosen
        }

        /// `0x140d2`: the click that opens the slot list stores stage `1`.
        pub fn open(&mut self) {
            self.stage = Stage::Choosing;
            self.highlight = 0;
        }

        /// `0x141b5`: the hovered slot stores `slot + 1`.
        pub fn select(&mut self, slot: u32) -> Result<()> {
            if slot >= SLOT_COUNT {
                bail!("outing slot {slot} outside the {SLOT_COUNT}-slot loop at 0x14218");
            }
            self.highlight = slot + 1;
            Ok(())
        }

        /// `0x141ee`–`0x14212`: the pick stores stage `2` and the chosen word.
        ///
        /// The native value is `highlight + [0xC4BD2E0]`; the port has no window
        /// slot base, so the stored word is the highlight itself.
        pub fn pick(&mut self) -> Result<u32> {
            if self.stage != Stage::Choosing {
                bail!(
                    "outing pick while the stage word is {} not 1 (0x14208)",
                    self.stage.code()
                );
            }
            let highlight = self.highlight;
            if highlight == 0 {
                bail!("outing pick with no highlighted slot (0x141b5 stores slot + 1)");
            }
            self.stage = Stage::Picked;
            self.chosen = highlight;
            Ok(self.chosen)
        }

        /// `0x143a2`: the panel closes and the stage word returns to `0`.
        pub fn close(&mut self) {
            self.stage = Stage::Closed;
        }
    }

    impl Default for Panel {
        fn default() -> Self {
            Self::new()
        }
    }
}

// ---------------------------------------------------------------------------
// C4. Gallery/CG unlock view
// ---------------------------------------------------------------------------

/// The gallery view's two `.tad` containers.
pub mod gallery {
    /// `pic\menu\gal.tad`, pool id and the literal's RVA.
    pub const MENU_TAD_ID: u32 = 0x7_6504;
    /// `pic\icon\gal.tad`, pool id and the literal's RVA.
    pub const ICON_TAD_ID: u32 = 0x7_66C0;
    /// The two literals as the loader at `0x64c0` receives them.
    pub const MENU_TAD_PATH: &str = "pic\\menu\\gal.tad";
    pub const ICON_TAD_PATH: &str = "pic\\icon\\gal.tad";
    /// Load sites: the literal push before the `0x64c0` call.
    pub const MENU_LOAD_RVA: u32 = 0x5_2224;
    pub const ICON_LOAD_RVA: u32 = 0x5_2D8;

    /// One of the gallery's containers.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Container {
        Menu,
        Icon,
    }

    /// The containers the view loads, in load order.
    pub const CONTAINERS: [Container; 2] = [Container::Menu, Container::Icon];

    /// The container's pool id.
    pub const fn id(container: Container) -> u32 {
        match container {
            Container::Menu => MENU_TAD_ID,
            Container::Icon => ICON_TAD_ID,
        }
    }

    /// The container's path literal.
    pub const fn path(container: Container) -> &'static str {
        match container {
            Container::Menu => MENU_TAD_PATH,
            Container::Icon => ICON_TAD_PATH,
        }
    }

    /// The gallery view: the containers it loads, decoded through
    /// [`crate::image::decode_tad`] by the caller that holds the bytes.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct View {
        pub containers: [u32; 2],
    }

    impl View {
        pub const fn new() -> Self {
            Self {
                containers: [MENU_TAD_ID, ICON_TAD_ID],
            }
        }
    }

    impl Default for View {
        fn default() -> Self {
            Self::new()
        }
    }
}

// ---------------------------------------------------------------------------
// C5. The batch-C harness: screen steps over the same state
// ---------------------------------------------------------------------------

impl<H: RecordHook> GameState<H> {
    /// The trust screen's view of `index` (`0x28984`).
    pub fn trust_view(&self, index: usize) -> Result<trust::View> {
        trust::of(self.records(), index)
    }

    /// The onset-day HUD's view of `index` (`0x47b82`).
    pub fn onset_view(&self, index: usize) -> Result<outbreak::View> {
        outbreak::of(self.records(), index)
    }

    /// The dark-web catalogue (`0x4ccc8`–`0x4cdc4`).
    pub const fn dark_web(&self) -> dark_web::Menu {
        dark_web::Menu::new()
    }

    /// The gallery's containers (`pic\menu\gal.tad`, `pic\icon\gal.tad`).
    pub const fn gallery(&self) -> gallery::View {
        gallery::View::new()
    }
}

/// One step of a batch-C screen script.
///
/// The batch-A script ([`RuleOp`]) drives the record pass and the day advance;
/// the screen steps are read-only over the same [`GameState`], so they append a
/// line and never change the block, the counter or the saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenOp {
    /// The trust screen for one record.
    Trust(usize),
    /// The onset-day HUD for one record.
    Onset(usize),
    /// The dark-web catalogue.
    DarkWeb,
    /// The gallery's containers.
    Gallery,
    /// The outing panel driven through its four measured stores.
    Outing,
}

/// Replays `ops` over `state`, returning the screen trace.
///
/// No step writes state, so the same state and the same script always produce
/// the same transcript; the transcript is built only from the words the steps
/// read.
pub fn replay_screens<H: RecordHook>(state: &GameState<H>, ops: &[ScreenOp]) -> Result<Transcript> {
    let mut transcript = Transcript::default();
    for op in ops {
        match op {
            ScreenOp::Trust(index) => {
                let view = state.trust_view(*index)?;
                transcript.lines.push(format!(
                    "trust record {} value={} qualifies={} threshold={}",
                    view.record,
                    view.trust,
                    view.qualifies,
                    trust::THRESHOLD
                ));
            }
            ScreenOp::Onset(index) => {
                let view = state.onset_view(*index)?;
                let (branch, format) = match view.source {
                    outbreak::LabelSource::Table { format } => ("table", format),
                    outbreak::LabelSource::Formatted { format } => ("formatted", format),
                };
                transcript.lines.push(format!(
                    "onset record {} days={} branch={} format={format:#x}",
                    view.record, view.days, branch
                ));
            }
            ScreenOp::DarkWeb => {
                let menu = state.dark_web();
                transcript.lines.push(format!(
                    "dark-web labels={:#x},{:#x},{:#x}",
                    menu.labels[0], menu.labels[1], menu.labels[2]
                ));
            }
            ScreenOp::Gallery => {
                let view = state.gallery();
                transcript.lines.push(format!(
                    "gallery containers={:#x},{:#x}",
                    view.containers[0], view.containers[1]
                ));
            }
            ScreenOp::Outing => {
                let mut panel = outbreak::Panel::new();
                let mut stages = vec![panel.stage().code()];
                panel.open();
                stages.push(panel.stage().code());
                panel.select(1)?;
                stages.push(panel.stage().code());
                let chosen = panel.pick()?;
                panel.close();
                stages.push(panel.stage().code());
                transcript.lines.push(format!(
                    "outing stages={} chosen={chosen}",
                    stages
                        .iter()
                        .map(|code| code.to_string())
                        .collect::<Vec<_>>()
                        .join(">")
                ));
            }
        }
    }
    Ok(transcript)
}
