// SPDX-License-Identifier: MPL-2.0
//! The base-data terrain tables behind `getTerrainFromPos`'s in-bounds arm.
//!
//! `0x403990` turns the installed map's cell word into a terrain record through
//! three base-data structures; their loaders and records are read below from
//! `game.exe` 1.316 (PE32, image base `0x400000`), statically.
//!
//! # The chip lists (`project+0x490` / `project+0x4D0`)
//!
//! `0x48ED80` routes the cell's selector (bits 28..31 of the high `u16`) to one
//! block of sixteen class-`0x12C` lists (`0x48EDD3..0x48EE1D`): `0`/`1`/`4`/`5`
//! read `[project+0x4D0]`, `2`/`3` read `[project+0x490]`, and `6`..`15` read the
//! uninitialised stack byte at `0x48EDFF`. Both reads take the block's **first**
//! list, not a list indexed by the selector. Only `+0x490` has a loader in this
//! image (`0x495250` from the `0x492220` chain, and `0x45CF54` in the retail
//! chain gated on the stream word `+0xF4`); no writer fills `+0x4D0`.
//!
//! The record is class `0x12C` (factory `0x48D6E4`: size `0x38`, constructor
//! `0x47E2A0`, vtable `0x4E1168`). Its load `0x47E2E0` reads one word into
//! `+0x10`, one text into `+0xC` (the name) and one word into `+0x24`, then runs
//! the name parser `0x47EAD0` into `+0x28`..`+0x34`. The base constructor
//! `0x47DEA0` zeroes `+0x14` and nothing in this image writes it, so the chip's
//! `+0x14` discriminator is always `0`: the terrain table is looked up by name.
//!
//! # The terrain tables (`project+0x210` / `project+0x214`)
//!
//! `0x494160` loads two class-`0x64` lists into base-data `+0x18`/`+0x1C`
//! (`project+0x210`/`+0x214`, `0x4941DC..0x4941EF`). The record (factory
//! `0x48D7FD`: size `0x28`, vtable `0x4E1FC0`) is read by `0x480810`:
//!
//! | Stream | Field |
//! | --- | --- |
//! | word | `+0xC` (the row width the index math multiplies) |
//! | word | `+0x10` |
//! | text | `+0x24` (the name the `+0x210` lookup compares) |
//! | word | `+0x14` (the byte count of each array) |
//! | `count` bytes | `+0x18` (the `u16` id array; heap block, zero-filled) |
//! | `count` bytes | `+0x1C` (the second array; the port reads its `u16`s) |
//! | list `0x65` | `+0x20` (the terrain records) |
//!
//! The two arrays are `HeapAlloc(heap, 8, count)` + `memcpy` of `count` bytes
//! (`0x480871..0x4808D8`), so a record stores `count/2` words each.
//!
//! # The terrain record (`+0x20` list, class `0x65`)
//!
//! Factory `0x48D846` (size `0x128`, constructor `0x480970`, vtable `0x4E2290`);
//! load `0x480A30` reads, at container tag `0x524`:
//!
//! | Stream | Field |
//! | --- | --- |
//! | word | `+0x20`, `+0x24`, `+0x28`, `+0x2C` |
//! | pair | `+0x30`/`+0x34` |
//! | text | `+0x3C` |
//! | word (tag `>= 0x441`) | `+0x38` |
//! | list `0x9C6` (tag `>= 0x465`) | `+0x40` |
//! | text (tag `>= 0x487`) | `+0xA4` |
//! | word | low `u16` → `+0xA8`; high `u16` non-zero (tag `>= 0x4FD`) selects the `0x483F60` block into `+0xB0` (`0x30` + `0x30` bytes, then one word at tag `>= 0x41B`) |
//! | list `0x9C6` | `+0xAC` |
//! | 12 pairs (`0x60` bytes) | `+0x44`..`+0xA0` |
//! | pair | `+0x10`/`+0x14` (the script-visible pair; `+0x14` bit 16..31 is the retry test) |
//! | text | `+0x18` |
//! | text | `+0x1C` |
//!
//! `+0x8` is the list index `loadDataList` writes.
//!
//! # The lookup
//!
//! With the chip record found, `0x48EE98..0x48EED4` picks the table: `chip+0x14`
//! zero searches `[project+0x210]` comparing `[candidate+0x24]` (name) with
//! `[chip+0xC]` through `lstrcmpW`; non-zero searches `[project+0x214]` by id
//! (`[candidate+8]` vs `[chip+8]`). A first match wins. A chip miss (empty list
//! or no id) falls back to the **first record of `[project+0x214]`**
//! (`0x48EE3C..0x48EE4C`), and no record there reaches the decoder's error arm
//! `0x48EE52` (`wsprintfW` + `MessageBoxW`).
//!
//! The table record then answers (`0x48EEE8..0x48EF22`):
//!
//! ```text
//! index = (cell_low >> 8) * [table+0xC] + (cell_low & 0xFF)
//! id    = i16 [[table+0x18] + index*2]
//! record = first node of [table+0x20] whose [node+8] == id, else the list head
//! ```
//!
//! and the helper also fills `[table+0x1C][index]` as a `u16` when the caller
//! passes that out-parameter (`0x403A6E..0x403A89`).
//!
//! # The retry (`0x403A15..0x403A3C`)
//!
//! When the resolved record's `+0x14` bits 16..31 equal `3`, the helper re-runs
//! the whole lookup on the record's **second** cell array (`+0x220`, the flag's
//! first array) with the flag cleared.
//!
//! # The script wrapper (`+0x114`)
//!
//! The post-load pass binds a wrapper per terrain record: `0x45BDD0` walks each
//! table record whose chip matches (by name for pass `0`, by id for pass `1`,
//! `0x45A03B`/`0x45A048` in the load pass), and for every record of its `+0x20`
//! list creates the `0x20`-byte object at `+0x114` (vtable `0x4E0218`, script
//! template `0x4E325C`): `+4` = the record, `+8` = 0, `+0xC` = the chip id
//! (`| 0x10000` on the by-id pass), `+0x10` = the pass flag, `+0x14` = 1,
//! `+0x18` = 0. `0x43D8E0` AddRefs and answers that object.
//!
//! The typelib names it `IScriptTerrain` (`0x14F844`): `getMapChipImage`,
//! `getAvoid`, `getDef` (property), `getMdf` (property),
//! `getBattleBackgroundImage`, `getMovePoint`, `getMovePointFromMoveTypeId`,
//! `getPassableAggregation`, `getTerrainGroup`. `getId` (`0x42BB90`, vtable
//! slot 7) answers `[wrapper+4][+8]`, i.e. the record's list id.
//!
//! # Where the two structures sit in the stream
//!
//! `0x492220` runs the project loader's cursor in stream order: the project map
//! list (`0x494CE0`, class `0x190`), one class-`0x1F4` list, then
//! `0x495250(project+0x490)` — the sixteen class-`0x12C` chip lists — then the
//! `project+0x10` block, the `+0x4C` block, a class-`0x464` block and only then
//! the base-data pair `0x494160` (classes `0`/`1`/`2`/`3`/`4`/`5`, the two
//! class-`0x64` tables, class `0xCF`, ...). So the chip block lies **between
//! the map list and the class-0 unit list**, and the two class-`0x64` tables lie
//! **after the class-1 list**. The port therefore scans each structure in its
//! own window instead of one window after the class list.
//!
//! The retail chain `0x45CCC0` instead takes both structures from the document
//! header's own block table: `0x45D225` splits the word at header `+0x10`
//! (`0x3F` in this copy) into five "already present elsewhere" flags, and
//! `0x45CF2F` skips the sixteen class-`0x12C` lists when bit 0 is set
//! (`0x45D200` frees the same lists under the same flag), while `0x494160`'s
//! class-`0x64` reads are unconditional in both chains. In this copy bit 0 is
//! set, so the native has **no** chip list for either selector family and the
//! decoder's chip-miss fallback (`0x48EE3C`) is the arm the installed map
//! reaches; the terrain tables are present and real.
//!
//! # What this copy carries
//!
//! The retail section (21,919,990 plaintext bytes) carries **no** class-`0x12C`
//! chip block: a strict scan of the window between the map list (ends
//! `0xB91FEE`) and the class-0 unit list (`0x13B572C`) finds no sixteen-list run
//! whose records carry names, which matches header `+0x10` bit 0 above. The two
//! class-`0x64` lists are present at `0x146C7DA` (the by-name list, seventeen
//! tables, ends `0x1473E0C`) and `0x1473E0C` (the by-id list, seven tables, ends
//! `0x1478964`), each table carrying its `u16` arrays and its class-`0x65`
//! records (`genndai32W`/`Mountains`/`a named terrain record`/... by name, `the outdoor class`/`the indoor class`/... by
//! id). `tests/title.rs` pins the pair and the answer the installed map's
//! `(10, 9)` cell resolves to. A copy without the pair installs the empty state
//! and the lookup answers the decoder's own error arm ([`GAP_TERRAIN`]).

use anyhow::{Result, bail};

/// Gap: the terrain members whose cells are candidates only, and the copies
/// whose base-data block carries the tables this scan cannot address.
pub const GAP_TERRAIN: &str = "map scene";

/// The sixteen chip lists the loader writes at `project+0x490`.
pub const CHIP_LISTS: usize = 16;
/// Upper bound on one list count, so a corrupt count fails by name.
const MAX_RECORDS: u32 = 1 << 16;
/// Upper bound on one text (`0x48EFD0` reads a byte length and copies it).
const MAX_TEXT_BYTES: u32 = 1 << 16;

/// One class-`0x12C` chip record: the list id, the name and the `+0x14`
/// discriminator the table lookup branches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipRecord {
    /// The list index the generic loader stores at `+0x8`.
    pub id: u32,
    /// The name at `+0xC` the `+0x210` lookup compares.
    pub name: String,
    /// `+0x14`, zero for every record this image builds (no writer).
    pub selector: u32,
}

/// One class-`0x65` terrain record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainRecord {
    /// The list index at `+0x8`, the id the table's `u16` array carries.
    pub id: u32,
    /// `+0x20`..`+0x2C`, the four leading words.
    pub words: [u32; 4],
    /// `+0x10`/`+0x14`; the high half of `+0x14` is the retry test.
    pub pair: (u32, u32),
    /// The text at `+0x18`.
    pub name: String,
    /// The text at `+0x1C`.
    pub description: String,
    /// The `+0x40` `0x9C6` list's ids, in list order. The script binder
    /// `0x45BDD0` builds the record's `+0x118` reference list over this list
    /// (`+0x238` = `record+0x40`, `+0x23C = 4`, the class-4 skill data list),
    /// and `0x436000` (wrapper slot 15) answers it AddRef'd, which is the
    /// `getSkillReferenceList` the script's `_pushSkillValue` calls on a
    /// terrain (`singleton\singleton-skillcontrol.js:317`).
    pub skills: Vec<u32>,
}

/// One class-`0x64` terrain table: the row width, the two id arrays and the
/// records its `+0x20` list holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainTable {
    /// The list index at `+0x8`.
    pub id: u32,
    /// `+0xC`, the row width of the index math.
    pub width: u32,
    /// `+0x10`.
    pub second_word: u32,
    /// The text at `+0x24`, the name the by-name pass compares.
    pub name: String,
    /// The `u16`s of the `+0x18` array.
    pub cells: Vec<u16>,
    /// The `u16`s of the `+0x1C` array.
    pub seconds: Vec<u16>,
    /// The `+0x20` list.
    pub records: Vec<TerrainRecord>,
}

/// The three structures one section carries, with the offsets they were read at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Terrain {
    /// The chip block's first list (`project+0x490`), in list order.
    pub chips: Vec<ChipRecord>,
    /// The by-name table (`project+0x210`).
    pub by_name: Vec<TerrainTable>,
    /// The by-id table (`project+0x214`).
    pub by_id: Vec<TerrainTable>,
    /// Offset of the first chip list, when one was addressed.
    pub chip_block: Option<usize>,
    /// Offset of the by-name table list.
    pub by_name_at: Option<usize>,
    /// Offset of the by-id table list.
    pub by_id_at: Option<usize>,
}

impl Terrain {
    /// Whether the section carried no chip record and no terrain table.
    pub fn is_empty(&self) -> bool {
        self.chips.is_empty() && self.by_name.is_empty() && self.by_id.is_empty()
    }

    /// Resolve one cell word the way `0x48ED80` and `0x403990` do.
    ///
    /// `second` is the member's third argument: `false` selects the map
    /// record's first cell array (`+0x220`), `true` the second (`+0x224`).
    pub fn resolve(&self, word: u32, second: bool) -> Answer {
        // `0x48EDD3..0x48EE1D`: the selector picks the block, and both reads take
        // the block's first list.
        let selector = (word >> 28) & 0xF;
        let chips: Option<&[ChipRecord]> = match selector {
            2 | 3 => Some(&self.chips),
            0 | 1 | 4 | 5 => None,
            6..=15 => {
                return Answer::Refused(format!(
                    "selector {selector} (cell word {word:#010X}) reads the uninitialised stack \
                     byte at 0x48EDFF; the native route is undefined there, so the port does not \
                     pick a chip list for it"
                ));
            }
            _ => unreachable!("a four-bit selector is 0..=15"),
        };
        let low = word & 0xFFFF;
        // The chip lookup walks `[node+8] == chip` (`0x48EE30`). A miss (or a
        // block with no loader, `+0x4D0`) falls back to the `+0x214` head.
        let chip = chips.and_then(|list| list.iter().find(|chip| chip.id == (word >> 16) & 0xFFF));
        let lookup = |second_array: bool| -> Answer {
            let table = match chip {
                // `0x48EE98`: `chip+0x14` is zero for every record this image
                // builds, so the name table is the one every found chip selects.
                Some(chip) => {
                    if chip.selector == 0 {
                        self.by_name
                            .iter()
                            .find(|table| table.name == chip.name)
                            .or_else(|| self.by_name.first())
                    } else {
                        self.by_id
                            .iter()
                            .find(|table| table.id == chip.id)
                            .or_else(|| self.by_id.first())
                    }
                }
                // `0x48EE3C..0x48EE4C`: the first record of the by-id table.
                None => match self.by_id.first() {
                    Some(table) => Some(table),
                    None => {
                        return Answer::Refused(format!(
                            "the chip block at [0x503270]+0x490 carries no record for chip {} \
                             and the by-id terrain table at +0x214 is empty; 0x48EE52 is the \
                             decoder's own error arm (wsprintfW + MessageBoxW) and reads the \
                             null chip record's +0x8/+0xC before it returns",
                            (word >> 16) & 0xFFF
                        ));
                    }
                },
            };
            let Some(table) = table else {
                return Answer::Refused(format!(
                    "the terrain table lists at [0x503270]+0x210/+0x214 are empty; 0x48EE52 is \
                     the decoder's own error arm (wsprintfW + MessageBoxW) and reads the null \
                     chip record's +0x8/+0xC before it returns"
                ));
            };
            let index = (low >> 8) as usize * table.width as usize + (low & 0xFF) as usize;
            let Some(id) = table.cells.get(index) else {
                return Answer::Refused(format!(
                    "cell {word:#010X} indexes the terrain table {:?} ({}+0x18) at {index}, \
                     past its {} entries; the native reads the array unchecked",
                    table.name.trim_end_matches('\0'),
                    "class-0x64 record",
                    table.cells.len()
                ));
            };
            let id = i32::from(*id as i16);
            let record = table
                .records
                .iter()
                .find(|record| i32::try_from(record.id).is_ok_and(|value| value == id))
                .or_else(|| table.records.first());
            let Some(record) = record else {
                return Answer::Refused(format!(
                    "terrain id {id} resolves no record in the table {:?}'s +0x20 list, which is \
                     empty",
                    table.name.trim_end_matches('\0')
                ));
            };
            Answer::Resolved(Resolved {
                chip: chip.map(|chip| chip.id),
                chip_name: chip.map(|chip| chip.name.clone()),
                selector,
                table: table.name.clone(),
                table_width: table.width,
                index: u16::try_from(index).unwrap_or(u16::MAX),
                id: table.cells[index],
                second: second_array,
                record: record.clone(),
            })
        };
        let answer = lookup(second);
        // `0x403A15..0x403A3C`: a record whose `+0x14` high half is 3 re-runs
        // the lookup on the first array with the flag cleared.
        match &answer {
            Answer::Resolved(resolved) if resolved.record.pair.1 >> 16 == 3 => {
                lookup(!second).into_answer_after_retry(resolved)
            }
            _ => answer,
        }
    }
}

/// One resolved terrain: the table, the record and the index that selected it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The chip record's id, when the cell's id matched one.
    pub chip: Option<u32>,
    /// The chip record's name.
    pub chip_name: Option<String>,
    /// The cell's selector.
    pub selector: u32,
    /// The table record's name at `+0x24`.
    pub table: String,
    /// The table's row width at `+0xC`.
    pub table_width: u32,
    /// The index into the arrays.
    pub index: u16,
    /// The `u16` id the array carried at that index.
    pub id: u16,
    /// The cell array the answer read: `true` is the map record's `+0x224`.
    pub second: bool,
    /// The terrain record.
    pub record: TerrainRecord,
}

/// The two outcomes of the native lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A record was resolved.
    Resolved(Resolved),
    /// The native has no record; the reason names the arm.
    Refused(String),
}

impl Answer {
    /// The retry keeps the resolved record but reports the array it read.
    fn into_answer_after_retry(self, retried: &Resolved) -> Answer {
        match self {
            Answer::Resolved(mut resolved) => {
                resolved.second = !retried.second;
                Answer::Resolved(resolved)
            }
            refused => refused,
        }
    }
}

/// Decode the three structures from a section.
///
/// `chips` is the window the project loader walks between the map list and the
/// class-0 unit list, where `0x495250` reads the sixteen class-`0x12C` lists;
/// `tables_from` is where `0x494160` reads the two class-`0x64` lists, after the
/// class-1 list. Each structure is addressed by its own grammar the way
/// [`crate::class_list`] addresses its pair: one fully walked run of sixteen
/// class-`0x12C` lists and one fully walked pair of class-`0x64` lists, with
/// every table naming itself and at least one list carrying a terrain record.
/// Zero runs install the native constructor's empty state; two or more fail by
/// name instead of picking one.
pub fn decode(
    section: &crate::event::DataSection,
    tag: u32,
    chips: (usize, usize),
    tables_from: usize,
) -> Result<Terrain> {
    let bytes = section.bytes();
    let mut terrain = Terrain::default();
    // The chip block: sixteen class-`0x12C` lists in the stream window. A run
    // is accepted only when every list carries at least one named chip record,
    // because a zero-filled payload and an event record both parse as sixteen
    // empty lists.
    let (chip_from, chip_to) = chips;
    let chip_to = chip_to.min(bytes.len());
    let mut chip_runs: Vec<(usize, Vec<Vec<ChipRecord>>)> = Vec::new();
    let mut at = chip_from.max(section.cursor());
    // Lists are not four-byte aligned (records carry texts), so the scan steps
    // two bytes.
    while at + 4 <= chip_to {
        if let Some((end, lists)) = chip_run_at(bytes, at, chip_to) {
            chip_runs.push((at, lists));
            at = end;
            continue;
        }
        at += 2;
    }
    if chip_runs.len() > 1 {
        let offsets: Vec<String> = chip_runs.iter().map(|run| format!("{:#x}", run.0)).collect();
        bail!(
            "srpgstudio terrain: {} structurally complete chip blocks ({}); refusing to pick one",
            chip_runs.len(),
            offsets.join(", ")
        );
    }
    if let Some((at, lists)) = chip_runs.pop() {
        terrain.chip_block = Some(at);
        // `0x48ED80` reads the block's **first** list, never a list indexed by
        // the selector.
        terrain.chips = lists.into_iter().next().unwrap_or_default();
    }
    // The two class-`0x64` lists, read back to back by `0x494160`.
    let mut table_pairs: Vec<(usize, Vec<TerrainTable>, usize, Vec<TerrainTable>)> = Vec::new();
    let mut at = tables_from.max(section.cursor());
    while at + 4 <= bytes.len() {
        if let Some(found) = table_pair_at(bytes, at, tag) {
            at = found.2;
            table_pairs.push(found);
            continue;
        }
        at += 2;
    }
    if table_pairs.len() > 1 {
        let offsets: Vec<String> = table_pairs
            .iter()
            .map(|pair| format!("{:#x}", pair.0))
            .collect();
        bail!(
            "srpgstudio terrain: {} structurally complete class-0x64 table pairs ({}); refusing \
             to pick one",
            table_pairs.len(),
            offsets.join(", ")
        );
    }
    if let Some((at, by_name, _, by_id)) = table_pairs.pop() {
        terrain.by_name_at = Some(at);
        terrain.by_name = by_name;
        terrain.by_id = by_id;
    }
    Ok(terrain)
}

#[inline]
fn peek_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// One run of [`CHIP_LISTS`] class-`0x12C` lists at `at`, all inside `limit`.
fn chip_run_at(bytes: &[u8], at: usize, limit: usize) -> Option<(usize, Vec<Vec<ChipRecord>>)> {
    let count = peek_u32(bytes, at)?;
    if count == 0 || count > MAX_RECORDS {
        return None;
    }
    let second = peek_u32(bytes, at + 8)?;
    if second > 0x10_0000 {
        return None;
    }
    let name_len = peek_u32(bytes, at + 12)?;
    if name_len > MAX_TEXT_BYTES || name_len % 2 != 0 {
        return None;
    }
    let trailing_at = at.checked_add(16)?.checked_add(name_len as usize)?;
    if trailing_at.checked_add(4)? > limit {
        return None;
    }
    let trailing = peek_u32(bytes, trailing_at)?;
    if trailing > 0x10_0000 {
        return None;
    }
    let mut cursor = Cursor { bytes, at };
    let mut lists = Vec::with_capacity(CHIP_LISTS);
    for _ in 0..CHIP_LISTS {
        if cursor.at >= limit {
            return None;
        }
        let list = cursor.chip_list().ok()?;
        // A chip list names its chips; an all-empty list is a zero run, not a
        // block member (`0x48EE30` compares the name's sibling id, but a block
        // with no names at all is not a chip block).
        if !list.iter().any(|chip| !chip.name.trim_end_matches('\0').is_empty()) {
            return None;
        }
        lists.push(list);
    }
    Some((cursor.at, lists))
}

/// One pair of class-`0x64` lists at `at`; the tuple is
/// `(offset, by-name, end, by-id)`.
fn table_pair_at(
    bytes: &[u8],
    at: usize,
    tag: u32,
) -> Option<(usize, Vec<TerrainTable>, usize, Vec<TerrainTable>)> {
    let count = peek_u32(bytes, at)?;
    if count == 0 || count > MAX_RECORDS {
        return None;
    }
    let width = peek_u32(bytes, at + 8)?;
    if width == 0 || width > 0x100 {
        return None;
    }
    let name_len = peek_u32(bytes, at + 16)?;
    if name_len == 0 || name_len > MAX_TEXT_BYTES || name_len % 2 != 0 {
        return None;
    }
    let arr_len_at = at.checked_add(20)?.checked_add(name_len as usize)?;
    let arr_bytes = peek_u32(bytes, arr_len_at)?;
    if arr_bytes == 0 || arr_bytes > 0x8000 || arr_bytes % 2 != 0 {
        return None;
    }
    let after_arrays = arr_len_at
        .checked_add(4)?
        .checked_add((arr_bytes as usize).checked_mul(2)?)?;
    if after_arrays > bytes.len() {
        return None;
    }
    let mut cursor = Cursor { bytes, at };
    let by_name = cursor.table_list(tag).ok()?;
    let second = cursor.at;
    let by_id = cursor.table_list(tag).ok()?;
    // `0x480810`'s text at `+0x24` is the name the `+0x210` lookup compares, so
    // a real table names itself; its `+0x20` list is the terrain set, so at
    // least one list carries a named record. The section's zero runs and event
    // payloads parse as nameless tables with empty record lists.
    for list in [&by_name, &by_id] {
        if !list
            .iter()
            .all(|table| !table.name.trim_end_matches('\0').is_empty())
        {
            return None;
        }
        if !list.iter().any(|table| {
            table
                .records
                .iter()
                .any(|record| !record.name.trim_end_matches('\0').is_empty())
        }) {
            return None;
        }
    }
    Some((at, by_name, second, by_id))
}

/// A sequential reader over the section bytes with named failures.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn word(&mut self, what: &str) -> Result<u32> {
        let end = self.at + 4;
        if end > self.bytes.len() {
            bail!("the {what} word at {:#x} runs past the section", self.at);
        }
        let value = u32::from_le_bytes(self.bytes[self.at..end].try_into().unwrap());
        self.at = end;
        Ok(value)
    }

    fn take(&mut self, count: usize, what: &str) -> Result<&[u8]> {
        let end = self.at + count;
        if end > self.bytes.len() {
            bail!("the {what} at {:#x} ({count} bytes) runs past the section", self.at);
        }
        let bytes = &self.bytes[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn text(&mut self, what: &str) -> Result<String> {
        let at = self.at;
        let len = self.word(what)?;
        if len == 0 {
            return Ok(String::new());
        }
        if len > MAX_TEXT_BYTES || len % 2 != 0 {
            bail!("the {what} text at {at:#x} declares {len} byte(s)");
        }
        let bytes = self.take(len as usize, what)?;
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    }

    fn count(&mut self, what: &str, limit: u32) -> Result<u32> {
        let at = self.at;
        let count = self.word(what)?;
        if count > limit {
            bail!("the {what} at {at:#x} declares {count} records (limit {limit})");
        }
        Ok(count)
    }

    /// One class-`0x12C` list (`0x495250`'s `loadDataList(0x12C)`).
    fn chip_list(&mut self) -> Result<Vec<ChipRecord>> {
        let count = self.count("chip list", MAX_RECORDS)?;
        let mut chips = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let id = self.word("chip record id +0x8")?;
            let second = self.word("chip record word +0x10")?;
            // `0x47E2E0` reads this word unbounded; the bound is this port's
            // corruption guard, wide enough for the `0x20000`-shaped values the
            // map payloads here carry.
            if second > 0x10_0000 {
                bail!("the chip record {id} carries +0x10 = {second:#x}");
            }
            let name = self.text("chip name +0xC")?;
            let trailing = self.word("chip record word +0x24")?;
            if trailing > 0x10_0000 {
                bail!("the chip record {id} carries +0x24 = {trailing:#x}");
            }
            chips.push(ChipRecord {
                id,
                name,
                selector: 0,
            });
        }
        Ok(chips)
    }

    /// One class-`0x64` list (`0x494160`'s `loadDataList(0x64)`).
    fn table_list(&mut self, tag: u32) -> Result<Vec<TerrainTable>> {
        let count = self.count("terrain table list", MAX_RECORDS)?;
        if count == 0 {
            bail!("the terrain table list at {:#x} is empty", self.at);
        }
        let mut tables = Vec::with_capacity(count as usize);
        for _ in 0..count {
            tables.push(self.table(tag)?);
        }
        Ok(tables)
    }

    /// One class-`0x64` record (`0x480810`).
    fn table(&mut self, tag: u32) -> Result<TerrainTable> {
        let id = self.word("terrain table id +0x8")?;
        let width = self.word("terrain table width +0xC")?;
        if width == 0 || width > 0x100 {
            bail!("the terrain table {id} declares width {width}");
        }
        let second_word = self.word("terrain table word +0x10")?;
        let name = self.text("terrain table name +0x24")?;
        let bytes = self.word("terrain table array byte count +0x14")?;
        if bytes == 0 || bytes > 0x8000 || bytes % 2 != 0 {
            bail!("the terrain table {id} declares a {bytes}-byte array");
        }
        let first = words(self.take(bytes as usize, "terrain table array +0x18")?);
        let second = words(self.take(bytes as usize, "terrain table array +0x1C")?);
        let records = self.record_list(tag)?;
        Ok(TerrainTable {
            id,
            width,
            second_word,
            name,
            cells: first,
            seconds: second,
            records,
        })
    }

    /// The `+0x20` class-`0x65` list (`loadDataList(0x65)`).
    fn record_list(&mut self, tag: u32) -> Result<Vec<TerrainRecord>> {
        let count = self.count("terrain record list", MAX_RECORDS)?;
        let mut records = Vec::with_capacity(count as usize);
        for _ in 0..count {
            records.push(self.record(tag)?);
        }
        Ok(records)
    }

    /// One class-`0x65` record (`0x480A30`).
    fn record(&mut self, tag: u32) -> Result<TerrainRecord> {
        let id = self.word("terrain record id +0x8")?;
        let mut words = [0u32; 4];
        for (slot, what) in words.iter_mut().zip([
            "terrain record word +0x20",
            "terrain record word +0x24",
            "terrain record word +0x28",
            "terrain record word +0x2C",
        ]) {
            *slot = self.word(what)?;
        }
        self.word("terrain record word +0x30")?;
        self.word("terrain record word +0x34")?;
        self.text("terrain record text +0x3C")?;
        if tag >= 0x441 {
            self.word("terrain record word +0x38")?;
        }
        // `+0x40`: the class-4 skill id list the script binder turns into the
        // record's `getSkillReferenceList`.
        let skills = if tag >= 0x465 {
            self.id_list()?
        } else {
            Vec::new()
        };
        if tag >= 0x487 {
            self.text("terrain record text +0xA4")?;
            let packed = self.word("terrain record word +0xA8")?;
            self.id_list()?;
            if tag >= 0x4FD && packed >> 16 != 0 {
                self.take(0x60, "terrain record block +0xB0")?;
                if tag >= 0x41B {
                    self.word("terrain record word +0x110")?;
                }
            }
        }
        self.take(12 * 8, "terrain record twelve pairs")?;
        let pair = (
            self.word("terrain record word +0x10")?,
            self.word("terrain record word +0x14")?,
        );
        let name = self.text("terrain record text +0x18")?;
        let description = self.text("terrain record text +0x1C")?;
        Ok(TerrainRecord {
            id,
            words,
            pair,
            name,
            description,
            skills,
        })
    }

    /// One `0x9C6` id list: a count, then `{ id, word }` per record
    /// (`0x47DDF0`). The answers are the `+0xC` words, the ids `getTypeData`
    /// resolves in the owner's data list.
    fn id_list(&mut self) -> Result<Vec<u32>> {
        let count = self.count("0x9C6 id list", MAX_RECORDS)?;
        let mut values = Vec::with_capacity(count as usize);
        for _ in 0..count {
            self.word("0x9C6 record id +0x8")?;
            values.push(self.word("0x9C6 record word +0xC")?);
        }
        Ok(values)
    }
}

/// The `u16` words of one array block.
fn words(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}
