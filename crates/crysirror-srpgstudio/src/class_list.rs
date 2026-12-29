// SPDX-License-Identifier: MPL-2.0
//! The base-data class list: project `+0x1FC`, data class 1.
//!
//! `IScriptUnit.getClass` (`0x42C4C0`, `IScriptUnit` slot 18) resolves the
//! element's `+0x54` class id in this list: it walks `[[0x503270]+0x1FC]`'s
//! nodes comparing `[node+8]` with the id, falls back to the head node when no
//! node matches, and answers the node itself (the `+0x144` field it reads is the
//! unlocated wrapper, see below). The list is the **second** `loadDataList` of
//! the base-data block: `0x494160` reads class `0` into `project+0x1F8` and
//! class `1` into `project+0x1FC` before any other list (`0x494176..0x494192`).
//!
//! # Where the list is
//!
//! The project loader runs the whole section in cursor order: the map list
//! first (`0x494CE0`, 169 records ending at `0xB91FEE` on this copy), then the
//! `0x384`/`0x385`/`0x1F4` lists, the `project+0x130` block (`0x495110`) and
//! then the base-data block (`0x494160`). The classes between the map list and
//! the base-data pairs are not decoded by this port, so the list is addressed
//! by its own structure, exactly like the project-config block: a **class-0
//! list immediately followed by a class-1 list**. The left list is the
//! base-data unit list (`push 0`), whose `0x475940` record grammar the map walk
//! already implements; the right list is this file's record.
//!
//! On the retail copy (`game.exe` 1.316, tag `0x524`) exactly one such pair
//! exists: the unit list at `0x13B572C` (111 records) ends at `0x13D2CDE`,
//! where the class list declares **191** records and ends at `0x13FEAFA`.
//! `tests/project.rs` pins those offsets, the first record, the record the
//! start map's enemy resolves to (`+0x54` = `0`, record id `0`) and an FNV-1a
//! digest over every record's measured fields. A second structurally complete
//! pair is refused by name instead of silently picking one.
//!
//! # The record (`0x168` bytes, load `0x477240`)
//!
//! Factory case `0x48C98C` (`cmp ecx,1`: `push 0x168`, vtable `0x4E1D0C`).
//! The load reads, at tag `0x524`:
//!
//! | Read | Cell | Reader |
//! | --- | --- | --- |
//! | word | `+0x20` | `0x477257` |
//! | word | `+0x24` | `0x477266` |
//! | word | `+0x28` | `0x477275` |
//! | pair | `+0x30`/`+0x34` | `0x477288` |
//! | word | `+0x48` | `0x47729A` |
//! | word | `+0x4C` | `0x4772A9` |
//! | `0x9C6` list (tag `>= 0x461`) | `+0x60` | `0x4772C9` |
//! | word (tag `>= 0x42A`) | `+0x50` | `0x477312` |
//! | `0x9C6` list | `+0x5C` | `0x477327` |
//! | `0x9C6` list | `+0x58` | `0x477336` |
//! | presence table | `+0x6C` | `0x483B50` |
//! | presence table | `+0x98` | `0x483B50` |
//! | word | `+0x64` | `0x47735A` |
//! | three `0x9D0` lists (tag `>= 0x43F`) | `+0xC4`/`+0xC8`/`+0xCC` | `0x476AA0` |
//! | `0x9CA` list | `+0x54` | `0x477379` |
//! | `+0xD0` object load (`0x474950`) | `+0xD0` | `0x4773DA` |
//! | max-parameter table (tag `>= 0x3F3`) | `+0xD4` | `0x474860` |
//! | two pairs (tag `>= 0x3FA`) | `+0x38`..`+0x44` | `0x4774A3` |
//! | word (tag `>= 0x40C`) | `+0x100` | `0x47753B` |
//! | presence table (tag `>= 0x418`) | `+0x104` | `0x483B50` |
//! | `0xDE` list (tag `>= 0x443`) | `+0x134` | `0x47757A` |
//! | word + text (tag `>= 0x4A4`) | `+0x138`/`+0x13C` | `0x47759A` |
//! | text | `+0x130` | `0x4773ED` |
//! | pair | `+0x10`/`+0x14` | `0x4773F5` |
//! | text | `+0x18` (name) | `0x47740E` |
//! | text | `+0x1C` (description) | `0x477413` |
//!
//! # The three parameter tables
//!
//! `+0x6C` (base), `+0x98` (growth) and `+0xD4` (maximum) are eleven-word
//! tables in `IScriptUnit.getParamValue`'s order (`element+0xC+4*i`). The base
//! and growth tables use `0x483B50`'s presence encoding: a **non-zero** word
//! stores eleven zeros and consumes nothing more, a **zero** word is followed
//! by the eleven words. `0x474860` copies the maximum table's `0x2C` bytes (tag
//! `>= 0x418`; below it nine words plus `0x1E` at indices 9 and 10, which the
//! reader keeps). `0x45D860` clamps the unit's eleven stats to the maximum
//! table and `0x45DAB0` adds the base table's signed entries, which is what
//! `ParamBonus.getMhp` ultimately reads.
//!
//! # The `+0xD0` object
//!
//! The load creates the `0x50`-byte object when the cell is null (`0x49ADC7`,
//! vtable `0x4E14E8`) and runs its slot-2 load `0x474950`: a pair at
//! `+0x38`/`+0x3C`, two texts at `+0x40`/`+0x44`, eleven words at `+0xC`
//! (`0x483A10`) and a `0x9CA` list at `+0x48`. Its `getPrototypeInfo` member
//! binding is not proven by the probe, so the port keeps the record but does
//! not answer the member.
//!
//! # What the port does not answer
//!
//! The `+0x144` field is the `IScriptClass` wrapper `0x42C4C0` answers; the
//! post-load pass `0x4596A5..0x4596C1` creates it (and the record's parameter
//! and reference-list objects) with the binder `0x4778D0`, so the port answers
//! the class **record** the wrapper carries and builds the script members from
//! the record's cells. The binder creates three `CScriptReferenceList` objects:
//! `+0x154` over `+0x58` (class 4, skills), `+0x150` over `+0x5C` (class
//! `0xCB`) and `+0x158` over `+0x60` (class `0xDD`). Which of the latter two is
//! the weapon-type list and which the race list is not proven, so those two
//! member bindings stay `class list`; the `+0x154` list is
//! `getSkillReferenceList` (slot 21, `0x42DBB0`). The `+0xC4`/`+0xC8`/`+0xCC`
//! `0x9D0` lists are arrays built by `0x476AA0`, not these reference lists.

use anyhow::{Result, bail};

use crate::event::DataSection;

/// Gap: the `IScriptClass` member bindings the probe did not prove, the
/// `+0x144` wrapper's writer and the two-word `getMaxLv` choice.
pub const GAP_CLASS_LIST: &str = "class list";

/// Gap: the class record's `+0x130` custom-data text, which the binder
/// `0x4778D0` evaluates through `sys_getObjectFromString` (`0x46F8C0`) into the
/// `+0x15C` object `IScriptClass.custom` (`0x42E040`) answers. This port does
/// not run a record's custom-data text, so the member fails by name instead of
/// answering an empty object the record does not describe.
pub const GAP_CLASS_CUSTOM: &str = "class custom";

/// Upper bound on one list count, so a corrupt count fails by name.
const MAX_RECORDS: u32 = 1 << 16;
/// Upper bound on one text (`0x48EFD0` reads a byte length and copies it).
const MAX_TEXT_BYTES: u32 = 1 << 16;
/// Upper bound on the `+0x134` `0xDE` list count.
const MAX_EVENTS: u32 = 1 << 16;
/// Youngest container tag the record reader prices. The `0x483B50` presence
/// reader changes shape below `0x418` (plain words, no flag) and the three
/// `0x9D0` lists below `0x43F` are built as arrays by `0x476AA0`; neither
/// branch is decoded, so an older copy fails by name instead of mis-reading.
pub const MIN_TAG: u32 = 0x418;
/// The presence-table width: eleven signed words in `ParamGroup` order.
pub const PARAMETERS: usize = 11;

/// One presence-encoded eleven-word table (`0x483B50`).
///
/// `present` is the file's flag word: non-zero means the eleven words are
/// omitted and the table is all zeros, zero means the words follow. The
/// measured class records use both encodings (the first record's base and
/// growth tables are flag `1`, its prototype growth table is flag `0` rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterTable {
    /// The flag word `0x483B50` reads before the table.
    pub present: u32,
    /// The eleven words, `0` when `present != 0`.
    pub values: [i32; PARAMETERS],
}

impl ParameterTable {
    /// The table `i`, or `0` for an index past the eleventh (the native reader
    /// bounds the same way as `getParamValue`).
    pub fn value(&self, index: i64) -> i32 {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.values.get(index).copied())
            .unwrap_or(0)
    }

    fn read(bytes: &[u8], at: &mut usize, what: &str) -> Result<Self> {
        let flag = word(bytes, at, what)?;
        let mut values = [0i32; PARAMETERS];
        if flag == 0 {
            for value in &mut values {
                *value = word(bytes, at, what)? as i32;
            }
        }
        Ok(Self {
            present: flag,
            values,
        })
    }
}

/// One `0x9CA` record: a presence-encoded eleven-word table with a list index.
///
/// The `0x9CA` load is `0x483B50` on the record's `+0xC` (`0x484300` jumps
/// straight to it), so the record body is exactly one table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassReference {
    /// The list index the generic loader writes to `+0x8`.
    pub index: u32,
    /// The `+0xC` table.
    pub table: ParameterTable,
}

/// The `+0xD0` object the class record creates and loads (`0x474950`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrototypeInfo {
    /// `+0x38`/`+0x3C`.
    pub graphics: (u32, u32),
    /// `+0x40`.
    pub name: String,
    /// `+0x44`.
    pub description: String,
    /// `+0xC`: the eleven words `0x483A10` reads.
    pub parameters: [u32; PARAMETERS],
    /// `+0x48`: the `0x9CA` list. On the first measured record this is the
    /// 49-row growth table the doc calls the prototype growth array.
    pub tables: Vec<ClassReference>,
}

/// One class-`1` record: a class (job) of the game's data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassRecord {
    /// The list index the loader stores at `+0x8`; `0x42C4C0` matches the
    /// unit's `+0x54` against it.
    pub index: u32,
    /// `+0x20`: the class-type word. `0x414F88` compares it against an
    /// argument of `0`, `1` or `2`.
    pub class_type: u32,
    /// `+0x24`: the variant/tag word `0x477430` rewrites `0 -> 1 -> 2 -> 4`.
    pub tag: u32,
    /// `+0x28`: the third leading word (`getClassMotionFlag` candidate).
    pub word_28: u32,
    /// `+0x30`/`+0x34`: the motion/anime pair.
    pub motion: (u32, u32),
    /// `+0x48`/`+0x4C`: the two `getMaxLv` candidates; which word is the member
    /// is not proven. Both are `1` on every measured record.
    pub max_lv: (u32, u32),
    /// `+0x50`: the gated scalar (`getBonusExp` candidate).
    pub word_50: u32,
    /// `+0x64`: the option word (`getClassOption` candidate).
    pub word_64: u32,
    /// `+0x100`: absent-below-`0x40C` word; `-1` is the closed-gate default.
    pub word_100: u32,
    /// `+0x138`: `1` on the measured records.
    pub word_138: u32,
    /// `+0x10`/`+0x14`: the graphics handle pair.
    pub graphics: (u32, u32),
    /// `+0x18`: the first text (the display name shape).
    pub name: String,
    /// `+0x1C`: the second text (the description shape).
    pub description: String,
    /// `+0x130`: the third text.
    pub text_130: String,
    /// `+0x13C`: the gated text (empty when the gate is closed).
    pub text_13c: String,
    /// `+0x6C`: the base-parameter table.
    pub base: ParameterTable,
    /// `+0x98`: the growth table (`getPrototypeGrowthArray` by position).
    pub growth: ParameterTable,
    /// `+0xD4`: the maximum-parameter table.
    pub maximum: [i32; PARAMETERS],
    /// `+0x104`: the second gated presence table.
    pub growth_104: ParameterTable,
    /// `+0xD0`: the prototype object.
    pub prototype: PrototypeInfo,
    /// `+0x54`: the `0x9CA` reference list.
    pub references: Vec<ClassReference>,
    /// `+0x58`: the class skill id list. The binder `0x4778D0` builds the
    /// `+0x154` `CScriptReferenceList` over it (`+0x23C = 4`, the class-4 data
    /// list), which `IScriptClass.getSkillReferenceList` (`0x42DBB0`, vtable
    /// slot 21) answers.
    pub list_58: Vec<u32>,
    /// `+0x5C`: the second `0x9C6` list. The `+0x150` list (class `0xCB`) is
    /// built over it; weapon type or race, unproven.
    pub list_5c: Vec<u32>,
    /// `+0x60`: the third `0x9C6` list (tag `>= 0x461`). The `+0x158` list
    /// (class `0xDD`) is built over it; the other of weapon type/race.
    pub list_60: Vec<u32>,
    /// `+0xC4`/`+0xC8`/`+0xCC`: the three `0x9D0` lists.
    pub list_c4: [Vec<u32>; 3],
    /// `+0x134`: the `0xDE` list (events/skills); its records are priced only.
    pub event_count: u32,
    /// Record offset and byte length, for the tests' digest.
    pub at: usize,
    /// Bytes the record consumed.
    pub size: usize,
}

impl ClassRecord {
    /// The maximum parameter at `index` (`getMaxParameter`), `0` past eleven.
    pub fn max_parameter(&self, index: i64) -> i32 {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.maximum.get(index).copied())
            .unwrap_or(0)
    }
}

/// One decoded class list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassList {
    /// Offset of the class list's count word.
    pub at: usize,
    /// The declared record count.
    pub count: u32,
    /// The records in section order.
    pub records: Vec<ClassRecord>,
    /// Offset after the last record.
    pub end: usize,
    /// Offset of the class-0 unit-list count that anchors the scan.
    pub unit_list_at: usize,
    /// The unit list's declared count.
    pub unit_count: u32,
}

impl ClassList {
    /// The record whose `+8` index is `id` (`0x42C4C0`'s comparison).
    pub fn record_with_index(&self, id: u32) -> Option<&ClassRecord> {
        self.records.iter().find(|record| record.index == id)
    }

    /// The record `0x42C4C0` answers for `id`: the matching record, or the head
    /// node when no node matches (`0x42C4F2` falls back to `edx`).
    pub fn resolve(&self, id: u32) -> Option<&ClassRecord> {
        self.record_with_index(id).or_else(|| self.records.first())
    }
}

/// Decode the base-data class list of `section`.
///
/// The list is the class-1 `loadDataList` that follows the class-0 unit list of
/// `0x494160`. The classes in between are not decoded, so the pair is found by
/// structure: one fully walked class-0 list immediately followed by one fully
/// decoded class-1 list. The scan starts at `from`, the end of the map list:
/// the loader runs the section in cursor order, so every byte before that
/// offset belongs to a map record and cannot be a top-level list (a class-0
/// walk over a map record's payload is a false positive, not a list). Exactly
/// one pair must exist after `from`; zero and two or more both fail by name,
/// like [`crate::project`]'s block scan.
pub fn decode(section: &DataSection, tag: u32, from: usize) -> Result<ClassList> {
    if tag < MIN_TAG {
        bail!(
            "srpgstudio class list: the container tag {tag:#x} is below {MIN_TAG:#x}; the \
             presence reader (0x483B50) and the three 0x9D0 lists (0x476AA0) change shape \
             below it and this port does not price those branches ({GAP_CLASS_LIST})"
        );
    }
    let bytes = section.bytes();
    let mut found: Vec<ClassList> = Vec::new();
    let mut at = from.max(section.cursor());
    // Lists are not four-byte aligned (the class-0 record carries a `u16`), so
    // the scan steps two bytes; the count word itself is a full word.
    while at + 4 <= bytes.len() {
        if let Some(list) = pair_at(bytes, at, tag) {
            found.push(list);
            if found.len() > 1 {
                let offsets: Vec<String> =
                    found.iter().map(|list| format!("{:#x}", list.at)).collect();
                bail!(
                    "srpgstudio class list: {} structurally complete pairs ({}); refusing to \
                     pick one",
                    found.len(),
                    offsets.join(", ")
                );
            }
        }
        at += 2;
    }
    match found.pop() {
        Some(list) => Ok(list),
        None => bail!(
            "srpgstudio class list: the section carries no class-0 list followed by a class-1 \
             list; the base-data block is not addressed ({GAP_CLASS_LIST})"
        ),
    }
}

#[inline]
fn peek_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// One scan position: the class-0 list at `at`, then a class-1 list at its end.
fn pair_at(bytes: &[u8], at: usize, tag: u32) -> Option<ClassList> {
    let count = peek_u32(bytes, at)?;
    if count == 0 || count > MAX_RECORDS {
        return None;
    }
    let min_needed = (count as usize).saturating_mul(0x1A0);
    if min_needed > bytes.len().saturating_sub(at + 4) {
        return None;
    }
    // Zero-allocation pre-check of the first class-0 place record's three UTF-16LE
    // text lengths and skill-reference count before invoking the full walker.
    let mut off = at
        .checked_add(4 + 4 + 16 + 0x50 + 0x28 + 24 + 32)?
        .checked_add(if tag >= 0x429 { 2 } else { 0 })?
        .checked_add(if tag >= 0x46B { 4 } else { 0 })?;
    let name_len = peek_u32(bytes, off)?;
    if name_len > MAX_TEXT_BYTES || name_len % 2 != 0 {
        return None;
    }
    off = off.checked_add(4)?.checked_add(name_len as usize)?;
    let desc_len = peek_u32(bytes, off)?;
    if desc_len > MAX_TEXT_BYTES || desc_len % 2 != 0 {
        return None;
    }
    off = off
        .checked_add(4)?
        .checked_add(desc_len as usize)?
        .checked_add(40)?
        .checked_add(if tag >= 0x418 { 44 } else { 40 })?;
    let flag = peek_u32(bytes, off)?;
    off = off.checked_add(4)?;
    if flag == 0 {
        off = off.checked_add(0x2C)?;
    }
    let script_len = peek_u32(bytes, off)?;
    if script_len > MAX_TEXT_BYTES || script_len % 2 != 0 {
        return None;
    }
    off = off.checked_add(4)?.checked_add(script_len as usize)?;
    let skill_count = peek_u32(bytes, off)?;
    if skill_count > MAX_RECORDS {
        return None;
    }
    let unit_end = crate::map_list::walk_place_list(bytes, at, tag).ok()?;
    let mut list = list_at(bytes, unit_end, tag).ok()?;
    list.unit_list_at = at;
    list.unit_count = count;
    Some(list)
}

/// The class-1 list at `at`.
fn list_at(bytes: &[u8], at: usize, tag: u32) -> Result<ClassList> {
    let mut cursor = Cursor { bytes, at, tag };
    let count = cursor.word("class list count")?;
    if count == 0 || count > MAX_RECORDS {
        bail!("the class list at {at:#x} declares {count} records");
    }
    let mut records = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let start = cursor.at;
        let index = cursor
            .word("class record index")
            .map_err(|error| anyhow::anyhow!("class record {} of {count}: {error}", ordinal + 1))?;
        let record = cursor.record(index, start).map_err(|error| {
            anyhow::anyhow!(
                "the class list at {at:#x} record {} of {count} (index {index}): {error}",
                ordinal + 1
            )
        })?;
        records.push(record);
    }
    Ok(ClassList {
        at,
        count,
        records,
        end: cursor.at,
        unit_list_at: at,
        unit_count: 0,
    })
}

/// A sequential reader over the section bytes with named failures.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    tag: u32,
}

impl Cursor<'_> {
    fn word(&mut self, what: &str) -> Result<u32> {
        word(self.bytes, &mut self.at, what)
    }

    fn pair(&mut self, what: &str) -> Result<(u32, u32)> {
        Ok((self.word(what)?, self.word(what)?))
    }

    fn take(&mut self, count: usize, what: &str) -> Result<()> {
        let end = self.at + count;
        if end > self.bytes.len() {
            bail!(
                "srpgstudio class: {what} at {:#x} ({count} bytes) runs past the section's {} \
                 bytes",
                self.at,
                self.bytes.len()
            );
        }
        self.at = end;
        Ok(())
    }

    /// A text: `u32` byte length, then that many UTF-16LE bytes (`0x48EFD0`).
    fn text(&mut self, what: &str) -> Result<String> {
        let at = self.at;
        let length = self.word(what)?;
        if length % 2 != 0 {
            bail!(
                "srpgstudio class: {what} at {at:#x} declares an odd byte length {length}, not \
                 a UTF-16LE length"
            );
        }
        if length > MAX_TEXT_BYTES {
            bail!("srpgstudio class: {what} at {at:#x} declares {length} bytes (limit {MAX_TEXT_BYTES})");
        }
        let start = self.at;
        self.take(length as usize, what)?;
        let units: Vec<u16> = self.bytes[start..self.at]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16(&units)
            .map_err(|_| anyhow::anyhow!("srpgstudio class: {what} at {at:#x} is not UTF-16LE"))
    }

    /// One `0x9C6`/`0x9D0` list: count, then each record's index and one word
    /// (`0x47DDF0`).
    fn word_list(&mut self, what: &str) -> Result<Vec<u32>> {
        let count = self.word(what)?;
        if count > MAX_RECORDS {
            bail!("srpgstudio class: {what} declares {count} records (limit {MAX_RECORDS})");
        }
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            self.word("list record index")?;
            values.push(self.word(what)?);
        }
        Ok(values)
    }

    /// One `0x9CA` list: count, then each record's index and presence table.
    fn reference_list(&mut self, what: &str) -> Result<Vec<ClassReference>> {
        let count = self.word(what)?;
        if count > MAX_RECORDS {
            bail!("srpgstudio class: {what} declares {count} records (limit {MAX_RECORDS})");
        }
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let index = self.word("list record index")?;
            let table = ParameterTable::read(self.bytes, &mut self.at, what)?;
            values.push(ClassReference { index, table });
        }
        Ok(values)
    }

    /// One record body (`0x477240`), from the byte after its list index.
    fn record(&mut self, index: u32, at: usize) -> Result<ClassRecord> {
        let class_type = self.word("class type +0x20")?;
        let tag = self.word("class tag +0x24")?;
        let word_28 = self.word("class word +0x28")?;
        let motion = self.pair("class motion +0x30/+0x34")?;
        let max_lv = self.pair("class max-lv +0x48/+0x4C")?;
        let list_60 = if self.tag >= 0x461 {
            self.word_list("class 0x9C6 list +0x60")?
        } else {
            Vec::new()
        };
        let word_50 = if self.tag >= 0x42A {
            self.word("class word +0x50")?
        } else {
            0
        };
        let list_5c = self.word_list("class 0x9C6 list +0x5C")?;
        let list_58 = self.word_list("class 0x9C6 list +0x58")?;
        let base = ParameterTable::read(self.bytes, &mut self.at, "class base table +0x6C")?;
        let growth = ParameterTable::read(self.bytes, &mut self.at, "class growth table +0x98")?;
        let word_64 = self.word("class word +0x64")?;
        if self.tag < 0x43F {
            bail!(
                "srpgstudio class: the record at {at:#x} is read at tag {:#x}; below 0x43F the \
                 three 0x9D0 lists are built as arrays by 0x476AA0, which this port does not \
                 price ({GAP_CLASS_LIST})",
                self.tag
            );
        }
        let list_c4 = [
            self.word_list("class 0x9D0 list +0xC4")?,
            self.word_list("class 0x9D0 list +0xC8")?,
            self.word_list("class 0x9D0 list +0xCC")?,
        ];
        let references = self.reference_list("class 0x9CA list +0x54")?;
        let prototype = self.prototype()?;
        let maximum = self.maximum_table()?;
        if self.tag >= 0x3FA {
            self.pair("class pair +0x38/+0x3C")?;
            self.pair("class pair +0x40/+0x44")?;
        }
        let word_100 = if self.tag >= 0x40C {
            self.word("class word +0x100")?
        } else {
            u32::MAX
        };
        let growth_104 =
            ParameterTable::read(self.bytes, &mut self.at, "class presence table +0x104")?;
        let event_count = if self.tag >= 0x443 {
            self.event_list()?
        } else {
            0
        };
        let (word_138, text_13c) = if self.tag >= 0x4A4 {
            let word = self.word("class word +0x138")?;
            (word, self.text("class text +0x13C")?)
        } else {
            (1, String::new())
        };
        let text_130 = self.text("class text +0x130")?;
        let graphics = self.pair("class graphics +0x10/+0x14")?;
        let name = self.text("class name +0x18")?;
        let description = self.text("class description +0x1C")?;
        Ok(ClassRecord {
            index,
            class_type,
            tag,
            word_28,
            motion,
            max_lv,
            word_50,
            word_64,
            word_100,
            word_138,
            graphics,
            name,
            description,
            text_130,
            text_13c,
            base,
            growth,
            maximum,
            growth_104,
            prototype,
            references,
            list_58,
            list_5c,
            list_60,
            list_c4,
            event_count,
            at,
            size: self.at - at,
        })
    }

    /// The `+0xD0` object (`0x474950`).
    fn prototype(&mut self) -> Result<PrototypeInfo> {
        let graphics = self.pair("prototype graphics +0x38/+0x3C")?;
        let name = self.text("prototype text +0x40")?;
        let description = self.text("prototype text +0x44")?;
        let mut parameters = [0u32; PARAMETERS];
        for word in &mut parameters {
            *word = self.word("prototype parameter +0xC")?;
        }
        let tables = self.reference_list("prototype 0x9CA list +0x48")?;
        Ok(PrototypeInfo {
            graphics,
            name,
            description,
            parameters,
            tables,
        })
    }

    /// The `+0xD4` maximum table (`0x474860`).
    fn maximum_table(&mut self) -> Result<[i32; PARAMETERS]> {
        let mut values = [0i32; PARAMETERS];
        if self.tag >= 0x418 {
            for value in &mut values {
                *value = self.word("class maximum +0xD4")? as i32;
            }
        } else {
            for value in values.iter_mut().take(9) {
                *value = self.word("class maximum +0xD4")? as i32;
            }
            values[9] = 0x1E;
            values[10] = 0x1E;
        }
        Ok(values)
    }

    /// The `+0x134` `0xDE` list: the count is kept and every record is walked
    /// with `0x47D450`'s grammar. The generic list loader (`0x48F120`) reads
    /// each record's index into `+0x8` before the record's own load, then the
    /// load reads word (`+0xC`), pair (`+0x10`/`+0x14`), text (`+0x18`), the
    /// count word (`+0x1C`, low half the `0x9C6` list count, high half the
    /// `0x483F60` gate), the `0x9C6` list (`+0x20`) and, when the high half is
    /// set, the `0x30`-byte block and `0x4747C0`'s `0x30` bytes (tag
    /// `>= 0x4F9`) plus the `+0x60` word (tag `>= 0x41B`).
    fn event_list(&mut self) -> Result<u32> {
        let count = self.word("class 0xDE list +0x134")?;
        if count > MAX_EVENTS {
            bail!("srpgstudio class: the 0xDE list declares {count} records (limit {MAX_EVENTS})");
        }
        for _ in 0..count {
            self.word("0xDE record index +0x8")?;
            self.word("0xDE record word +0xC")?;
            self.pair("0xDE record pair +0x10/+0x14")?;
            self.text("0xDE record text +0x18")?;
            let word = self.word("0xDE record count word +0x1C")?;
            self.word_list("0xDE record 0x9C6 list +0x20")?;
            if self.tag >= 0x4FD && (word >> 16) != 0 {
                // `0x483F60` at tag >= 0x4FD: `0x30` bytes, then `0x4747C0`'s
                // `0x30` bytes (tag >= 0x4F9), then the `+0x60` word
                // (tag >= 0x41B).
                self.take(0x60, "0xDE record 0x483F60 block")?;
                self.word("0xDE record word +0x60")?;
            }
        }
        Ok(count)
    }
}

/// Read one little-endian word at `*at` and advance.
fn word(bytes: &[u8], at: &mut usize, what: &str) -> Result<u32> {
    let start = *at;
    let Some(slice) = bytes.get(start..start + 4) else {
        bail!(
            "srpgstudio class: {what} at {start:#x} runs past the section's {} bytes",
            bytes.len()
        );
    };
    *at = start + 4;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_tables_keep_the_two_encodings() {
        // Flag 0: the eleven words follow.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for value in 1..=11i32 {
            bytes.extend_from_slice(&(value as u32).to_le_bytes());
        }
        let mut at = 0;
        let table = ParameterTable::read(&bytes, &mut at, "table").expect("the table parses");
        assert_eq!(at, 48);
        assert_eq!(table.present, 0);
        assert_eq!(table.values[0], 1);
        assert_eq!(table.values[10], 11);
        // Flag 1: the words are omitted and the table is zeros.
        let mut at = 0;
        let table = ParameterTable::read(&1u32.to_le_bytes(), &mut at, "table")
            .expect("the flagged table parses");
        assert_eq!(at, 4);
        assert_eq!(table.present, 1);
        assert_eq!(table.values, [0; PARAMETERS]);
    }
}
