// SPDX-License-Identifier: MPL-2.0
//! The project map list: project `+0xA0`, class `0x190`.
//!
//! `SceneController.newGame` (`0x438F80` → `0x416530`) pushes the start map id
//! from project `+0x374` and `ecx = session+0x250` into `0x418A50`, which looks
//! the id up in this list (`0x45A730`), builds the `0x320`-byte map object
//! (`0x47F270`) and installs it (`0x418E00`); the stack then resets with top
//! `3` and `0x46EF50(3, -1)` enters `SceneType.BATTLESETUP`.
//!
//! # Where the list starts
//!
//! The project loader `0x45CCC0` takes its stream from the data section's own
//! hand-off: `[reader+0x40]` is the file base and `[reader+0x60] + 0xA8` the
//! cursor (`0x45CD04..0x45CD37`). `0x45C6F0` copies the container's `0xA8`-byte
//! header to `reader+0x4C` (`0x45C84C..0x45C856`), so `reader+0x60` is header
//! word `+0x14`; on this copy that word plus `0xA8` is the first byte of the
//! plaintext section. **The project block therefore starts at the section
//! start**, and the map list's count sits at [`crate::event::DataSection::cursor`]
//! (`0x14`, leading word `238`).
//!
//! # The record
//!
//! `0x48F120` reads a `u32` count, then per record one `u32` list index (written
//! to the record's `+8`) and the class's `load` (vtable slot 2). The class-`0x190`
//! record is the `0x320`-byte object of factory case `0x48D7D7` (ctor `0x47F270`,
//! vtable `0x4E1350`), and `0x47FA80` reads, in order: `+0x20` width, `+0x24`
//! height, `+0x28` sortie-position count with `count*8` bytes into `+0x30`,
//! `+0x2C`, `+0x1E0`, `+0x1C0`, `+0x1C4`, `+0x1C8` (tag `>= 0x406`),
//! `+0x1CC`/`+0x1D0`
//! (tag `>= 0x43D`), `+0x1D8`/`+0x1DC`, `0x38` bytes at `+0x1E8`, then
//! `width*height*4` bytes twice (the cell arrays at `+0x220`/`+0x224`), the
//! `+0x28C` tile text and the `+0x290` custom-data script text (the cell the
//! `custom` member's object is built from), the words `+0x10`/`+0x14`, the name
//! `+0x18`, the description `+0x1C`, six sub-lists (`0x196`/`0x196`/`0xCE`/`0`/`0`/`0`, the
//! last gated at tag `>= 0x3EE`) and then the tail `0x47FEDC`.
//!
//! Tag `0x524` (this copy) passes every gate. The editor-only copy branch
//! (`[0x510554]`) is not reached by a player run and is refused by name.
//!
//! # The record classes
//!
//! Every class below is the factory's list-element class (`0x48D7D7`), whose
//! vtable slot 2 is the loader named in the table. `0x1F7` in particular is
//! **two** objects: the list element is the `0x14`-byte object of vtable
//! `0x4E1560` (the `0x197` grammar), while command type `0x1F7` is the `0x24`-byte
//! object of vtable `0x4E2140`, whose load reads three `0x1F7` lists.
//!
//! | Class | Load | Reads |
//! | ---: | ---: | --- |
//! | `0x196` | `0x47DD70` | one text |
//! | `0xCE` | `0x482690` | two words, two texts, one word |
//! | `0x9C6` | `0x47DDF0` | one word |
//! | `0x9CC` | `0x484370` | two words |
//! | `0x9CE` | `0x47DE60` | two words |
//! | `0x9D2` | `0x4771C0` | three `0x9CC` lists |
//! | `0xD8` | `0x47D7D0` | two words, tag `>= 0x41F` two words |
//! | `0xD3` | `0x47D600` | one word, `0x483E60`, a `0x9C6` list, tag `>= 0x4CE` a `0x1FE` list |
//! | `0xD6` | `0x47DAF0` | one word, tag `>= 0x462` a `0x195` list |
//! | `0x197` | `0x47D3C0` | two words |
//! | `0x191` | `0x482030` | one class-`0` list |
//! | `0x192` | `0x482730` | two words, a `0x193` list |
//! | `0x193` | `0x4827A0` | five words, one skipped word, tag `>= 0x446` one word, two words, a `0x48A800` block when the second is set |
//! | `0x194` | `0x482E00` | two words (the second gates `0x48A800`), a type sub-record, one word, a `0x9C6` list, one word, tag `>= 0x424` a word with a `0x9C6` list (high half gates `0x483F60`), tag `>= 0x40D` a word with a `0x9CE` list |
//! | `0x195` | `0x482120` | two words, tag `>= 0x43D` one word and a `0x9C6` list, tag `>= 0x4F3` a `0x1FE` list |
//! | `0x1F4` | `0x489A20` | the event: type word, `+0x5C`, the type body, two words, a `0x1F5` list, a text, two words, name, description |
//! | `0x1F5` | `0x48A760` | one condition word (gates a `0x48A800` block), a `0x1F6` list |
//! | `0x1F6` | `0x4856D0` | the type word, one word, a `+0x20` text when its high half is `1`, a `+0x14` word (gates `0x48A800`), a word into the command object's `+8`, then the command class's own load |
//! | `0x1FA` | `0x482A40` | five words, tag `>= 0x488` one word, one word, `0x483F60`, four words, a count word, a `0x9C6` list, tag `>= 0x4FD` `0x483F60` when its high half is set, tag `>= 0x442` two words |
//! | `0x1FE` | `0x4828C0` | thirteen words, tag `>= 0x4D5` one word |
//! | `0` | `0x475940` | the placement record: the prefix below, then six lists |
//!
//! # The class-`0` prefix
//!
//! `0x475940` reads from `C` (the byte after the list index), and `+0xE8` is a
//! **`u16`** (`0x475AA4` loads `ax`, `0x475AAF` advances two), so the stream is
//! two-byte granular from `C+0xA0` on. The measured checkpoints on this copy are
//! `0xC0A` (`+0x40`), `0xC1C` (`+0x44`), `0xC96` (`0x483B50` flag), `0xCC6`
//! (`+0x134` script), `0xED8` (`0xD3` list), `0xF3C` (`0x9CC` list) and `0x1344`
//! (the record's end) for record 1's only placement record at `0xB40`.
//!
//! # The walk completes
//!
//! The retail list declares 169 records and the walk finishes all of them,
//! ending at `0xB91FEE`; the independent Python model
//! (`~/.pc2android/analysis/residue/walk28.py`, reading the same decrypted
//! section) walks the same 169 records and reports the same per-record index,
//! size, the `+0x28` count, name and end offset. `tests/project.rs`
//! `srpg_map_list_real_copy_walks_all_records` pins the first record (`0x136C`),
//! record 2 (`0x987C`, `tile_text_probe`, `map_name_probe`), the last record
//! (`0xB91FEE`, `last_map_name_probe`) and one FNV-1a digest over all 169 records'
//! measured fields, so a port that drifts anywhere in the walk fails.
//!
//! The walk *retains* each record's header (`index`, size, the `+0x28` count), its
//! two `+0x28C`/`+0x290` texts, the `+0x10`/`+0x14` words, name, description
//! and the six sub-list counts. The bodies it walks — the placement records,
//! events, pages and commands — are priced and discarded, so no sub-list
//! element is addressable yet; that is what the remaining gap covers.
//!
//! # The project's map-common-event list
//!
//! The same sub-loader `0x494CE0` reads the project block's `+0xB0` list right
//! after the map list: two class-`0x384` name lists (`+0xA4`/`+0xA8`), one
//! class-`0x385` list (`+0xAC`, tag `>= 0x4FE`) and the class-`0x1F4` list at
//! `+0xB0` (tag `>= 0x3F9`, `0x494D5D`). That list is the one
//! `session.getMapCommonEventList` answers (`[0x503270]+0xB0` through the
//! `0x45A960` slot array's `+0x1C`, `0x45AA4C..0x45AA5D`).
//! [`decode_project_events`] follows the loader's cursor from the map list's end
//! through the three prefix lists ([`list_384`], [`list_385`]) and keeps each
//! element's type word and type-9 block, whose word 0 is
//! `getCommonEventInfo().getEventType()` and word 1 `isFirst()`.

use anyhow::{Context, Result, bail};

use crate::event::DataSection;

/// Gap: the `IScriptReferenceList` element resolution behind
/// `IScriptUnit.getSkillReferenceList` — the class-4 (skill) data record and
/// the `+0x1A8` script object its `getTypeData` answers.
pub const GAP_SKILL_REFERENCE_LIST: &str = "skill reference list";

/// Gap: the class-0 record's `+0x134` custom-data text, which the native
/// evaluates through `sys_getObjectFromString` (`0x46F8C0`) into the element's
/// `+0x1E8` object. This port does not run a record's custom-data text, so
/// `IScriptUnit.custom` fails by name instead of answering an empty object the
/// record does not describe.
pub const GAP_UNIT_CUSTOM: &str = "unit custom";

/// The class of the map list (`0x494CF8`).
pub const MAP_CLASS: u32 = 0x190;
/// The class of the two one-text sub-lists (`0x47FD05..0x47FD24`).
pub const MAP_EVENT_CLASS: u32 = 0x196;
/// The class of the point sub-list (`0x47FD29..0x47FD36`).
pub const MAP_PLACE_CLASS: u32 = 0xCE;
/// The class of the three placement sub-lists (`0x47FD3B..0x47FD74`).
pub const MAP_OBJECT_CLASS: u32 = 0;
/// `+0x1C8` is read from this container tag on (`0x47FB40`).
pub const MAP_FLAG_TAG: u32 = 0x406;
/// `+0x1CC`/`+0x1D0` are read from this tag on (`0x47FB77`).
pub const MAP_PAIR_TAG: u32 = 0x43D;
/// The sixth sub-list exists from this tag on (`0x47FD62`).
pub const MAP_SIXTH_TAG: u32 = 0x3EE;
/// The editor branch is entered below this tag (`0x47DA60`).
pub const MAP_EDITOR_TAG: u32 = 0x404;
/// The `0x48A800` condition object's arms exist from this tag on (`0x48B1E6`).
pub const CONDITION_TAG: u32 = 0x432;
/// The `0x1FA` count word's high half gates `0x483F60` from this tag on.
pub const CONDITION_COUNT_TAG: u32 = 0x4FD;

/// Upper bound on one list count, so a corrupt count fails by name.
const MAX_RECORDS: u32 = 1 << 16;
/// Upper bound on one text (`0x48EFD0` reads a byte length and copies it).
const MAX_TEXT_BYTES: u32 = 1 << 16;
/// The sortie-position block is `count*8` bytes copied into `+0x30`
/// (`0x47FAB8`: the copy is `0x49F770`, destination `+0x30`, length
/// `count*8`); the next fixed field the loader reads is `+0x1E0`, so at most
/// `(0x1E0-0x30)/8` fit.
const MAX_REGIONS: u32 = ((0x1E0 - 0x30) / 8) as u32;
/// Upper bound on one map's cell count, so a corrupt width/height fails first.
const MAX_CELLS: u32 = 1 << 24;
/// Upper bound on the counted blobs the record classes carry.
const MAX_BLOB: u32 = 1 << 20;
/// The fewest bytes one class-`0` placement record can consume at this copy's
/// tag: every fixed field and list count the loader reads, with two empty
/// texts (`0x475940`). A list whose `count * this` exceeds the bytes left is
/// refused before any record walk, which keeps the structural scans (the
/// class-list pair search) from allocating on a random count.
const MIN_PLACE_RECORD: usize = 0x1A0;
/// The loader's fixed `0x38`-byte music-handle block (`+0x1E8..+0x220`).
#[cfg(test)]
const TRANSFORM_BYTES: usize = 0x38;
/// The class-`0` prefix's `0x50`-byte block (`C+0x10`).
const PLACE_BLOCK: usize = 0x50;
/// The `0x4834B0` block: four words, the tag word, then a `0x195` list.
const TAIL_BLOCK: usize = 0x14;
/// Depth guard: the classes nest (`0x191` holds class-`0` records).
const MAX_DEPTH: usize = 32;

/// The six sub-list classes, in loader order (`0x47FD05..0x47FD74`).
const SUB_LIST_CLASSES: [u32; 6] = [
    MAP_EVENT_CLASS,
    MAP_EVENT_CLASS,
    MAP_PLACE_CLASS,
    MAP_OBJECT_CLASS,
    MAP_OBJECT_CLASS,
    MAP_OBJECT_CLASS,
];

/// One class-`0` placement record: the element the session's unit lists answer.
///
/// The grammar is the walk's (`0x475940`), and every field below is a cell the
/// `IScriptUnit` implementation reads. The interface is one name table in the
/// `MyScriptLib` typelib (`game.exe` file offset `0x14E044`, 119 records: one
/// interface, 16 properties and 102 methods) whose method order is the wrapper
/// vtable's order: base `0x4DFB04`, slot `7 + index` per method, exactly like
/// `IScriptGameSession`'s `0x4DEB70`. `[wrapper+4]` is this object, so each
/// getter's `element + N` names the cell:
///
/// | Member | Slot | Body | Cell |
/// | --- | ---: | ---: | --- |
/// | `getName` | 8 | `0x42BBB0` | `+0x40` (`SysAllocString` of the `BSTR`) |
/// | `getDescription` | 10 | `0x42BBD0` | `+0x44` |
/// | `getLv` | 33 | `0x42BD90` | `+0x50` |
/// | `getExp` | 35 | `0x42BDD0` | `+0x16C` |
/// | `getHp` | 37 | `0x42BE10` | `+0x168` |
/// | `getClassUpCount` | 60 | `0x42D070` | `+0x190` |
/// | `getMapX` | 63 | `0x42BE70` | `+0x48` |
/// | `getMapY` | 65 | `0x42BED0` | `+0x4C` |
/// | `getAliveState` | 74 | `0x42C230` | `+0x174` |
/// | `getSortieState` | 76 | `0x42C270` | `+0x170` |
/// | `isWait` | 91 | `0x42CCA0` | `+0x178` |
/// | `isInvisible` | 93 | `0x42CCE0` | `+0x17C` |
/// | `isImmortal` | 95 | `0x42CD20` | `+0x180` |
/// | `isInjury` | 97 | `0x42CDA0` | `+0x184` |
/// | `isActionStop` | 101 | `0x42CE20` | `+0x18C` |
/// | `saveMhp` (setter) | 39 | `0x42BE50` | `+0x2B8` |
/// | `getParamValue` | 40 | `0x42CAF0` | `+0xC + i*4` (`i <= 0xA`) |
/// | `setParamValue` (setter) | 41 | `0x42CB60` | `+0xC + i*4` (`i <= 0xA`) |
/// | `getItem` | 42 | `0x42C3B0` | `+0x1FC + i*4` (`i <= 0x13`), a pointer |
/// | `getSkillReferenceList` | 45 | `0x42D2F0` | `+0x1B4`, the reference list |
/// | `getClass` | 18 | `0x42C4C0` | id `+0x54`, class object `[node+0x144]` |
///
/// The slots are the `0x4DFB04` table's own (`slot 18 = 0x42C4C0`), read
/// directly; the earlier figures `saveMhp 41`, `getParamValue 43`,
/// `setParamValue 44`, `getItem 45` and `getClass 14` counted the table by
/// hand and are corrected here (the bodies were right).
///
/// `+0x54` is the class id `0x401090` falls back to when the unit is not
/// fused, so `getClass` (`0x42C4C0`) resolves it through the session's class
/// list at `[0x503270]+0x1FC` (`[node+8]` id, `[node+0x144]` object); the port
/// keeps the id as a word and answers the class record the list holds. `StartEndType` is not
/// a unit member at all: the word is the session's (`setStartEndType`, slot 45,
/// `0x43D7C0`), while a unit carries `SortieType` at `+0x170` and `AliveType`
/// at `+0x174`.
///
/// On this copy's start map (record 63, `+8` index 1, `OP`, `25x18`) the enemy
/// list's single element is `unit_name_probe` at `10, 9`, level `1`, hp `23`, and
/// `sub_lists[4..6]` are `0, 0`, so the ally and guest lists hold no element
/// (pinned in `tests/project.rs`). **Erratum 2026-12-09:** the note this struct
/// replaced claimed the ally list's element was `ally_name_probe` at `0, 0`; the two
/// counts are zero, so that element belongs to another list (the map's class-0
/// tail lists at `+0x22C`/`+0x234`, which no session member answers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceUnit {
    /// `+8`: the list index `0x48F191` writes, which `0x436200` compares when
    /// a reinforcement page's `getSourceUnit` resolves its unit id in the
    /// map's `+0x254` list.
    pub index: u32,
    /// `+0x40`: the text `getName` (`0x42BBB0`) answers.
    pub name: String,
    /// `+0x44`: the text `getDescription` (`0x42BBD0`) answers.
    pub description: String,
    /// `+0x48`: `getMapX` (`0x42BE70`).
    pub map_x: u32,
    /// `+0x4C`: `getMapY` (`0x42BED0`).
    pub map_y: u32,
    /// `+0x50`: `getLv` (`0x42BD90`).
    pub level: u32,
    /// `+0x54`: loader-written, read by no `IScriptUnit` member.
    pub word_54: u32,
    /// `+0xA8`: `getUnitType` (`0x42CC00`).
    pub unit_type: u32,
    /// `+0xAC`: `getImportance` (`0x42CC20`).
    pub importance: u32,
    /// `+0xDC`: the cell `getImportSrcId` (`0x42C190`) reads. Kept as the
    /// record's word: the member is not answered because the native's return
    /// width (a signed sentinel would read `-1`, not `4294967295`) is unmeasured.
    pub import_src_id: u32,
    /// `+0xE4`: `getOriginalMotionColor` (`0x42BFB0`).
    pub original_motion_color: u32,
    /// `+0x168`: `getHp` (`0x42BE10`).
    pub hp: u32,
    /// `+0x16C`: `getExp` (`0x42BDD0`).
    pub exp: u32,
    /// `+0x170`: `getSortieState` (`0x42C270`), a `SortieType`.
    pub sortie_state: u32,
    /// `+0x174`: `getAliveState` (`0x42C230`), an `AliveType`.
    pub alive_state: u32,
    /// `+0x178`: `isWait` (`0x42CCA0`).
    pub wait: u32,
    /// `+0x17C`: `isInvisible` (`0x42CCE0`).
    pub invisible: u32,
    /// `+0x180`: `isImmortal` (`0x42CD20`).
    pub immortal: u32,
    /// `+0x184`: `isInjury` (`0x42CDA0`).
    pub injury: u32,
    /// `+0x18C`: `isActionStop` (`0x42CE20`).
    pub action_stop: u32,
    /// `+0x190`: `getClassUpCount` (`0x42D070`).
    pub class_up_count: u32,
    /// `+0x58`: the 20-word block the loader copies (`0x47599F`, `0x50` bytes
    /// from `C+0x10`). The save writer (`0x475390`) stores each runtime item's
    /// id (`[element+0x1FC+4*i]` → `[element+0x58+4*i]`, `-1` for a null slot),
    /// so in the save grammar this block is the item-id array. The player-mode
    /// loader zeroes the *runtime* pointers (`0x475FDF..0x476005`, twenty
    /// words) and never resolves these ids, so the port keeps the ids as words
    /// and `getItem` answers the null pointers that load produced.
    pub item_ids: [u32; 20],
    /// `+0xC..+0x34`: the eleven parameter words the `0x483A10` loader reads
    /// into the record (`0x2C` bytes at tag `>= 0x418`, `0x28` below it). The
    /// class-0 constructor copies them to the element's `+0xC..+0x34`
    /// (`0x474E3C..0x474E7A`), and `getParamValue` (`0x42CAF0`) answers
    /// `+0xC + i*4` for `i <= 0xA`, in `ParamGroup`'s order (MHP, POW, MAG,
    /// SKI, SPD, DEF, LUK, MDF, MOV, WLV, BLD). Below tag `0x418` the record
    /// only carries ten words; the eleventh keeps `0` here because the native
    /// getter would read a word the loader never wrote.
    pub parameters: [u32; 11],
    /// The `0x9C6` list the loader reads into the element's `+0x144`, kept as
    /// its measured count.
    ///
    /// `IScriptUnit.getSkillReferenceList` (`0x42D2F0`) answers the object the
    /// class-0 constructor builds at `+0x1B4` (`0x4767C0`): a 0x248-byte
    /// `IScriptReferenceList` whose `+0x238` is this list and whose `+0x234` is
    /// the class-4 data list (skills, `[0x503270]+0x10`). Its `getTypeCount`
    /// (`0x428220`) counts this list's nodes, so the count is all the member
    /// chain needs before the element resolution; the ids themselves are priced
    /// by the walk and not retained.
    pub skill_reference_count: u32,
    /// `+0x134`: the custom-data script text.
    ///
    /// The class-0 constructor `0x4767C0` passes this text to
    /// `sys_getObjectFromString` (`0x46F8C0`) at `0x476964..0x47696D` and
    /// stores the returned object at `+0x1E8` (`0x476975`). `IScriptUnit.custom`
    /// (`0x42D0B0`) answers that cache, AddRef'd. The helper short-circuits a
    /// null or empty text (`lstrcmpW(text, L"")` at `0x46F913`) onto the same
    /// parse of an empty string, so an empty text answers an empty object. The
    /// port does not evaluate record text (see `script_js::session_unit`), so
    /// this copy's place units keep the raw text for the refusal to name.
    pub custom_script: String,
}

/// One class-`0x192` record of the map's `+0x250` list: an
/// `IScriptReinforcementPos` (typelib type 62).
///
/// The loader `0x482730` reads `+0xC`/`+0x10` and a class-`0x193` list at
/// `+0x14`. The wrapper's page count (`0x43F620`) counts this list's nodes and
/// its getters (`0x43F5A0`'s `0x430EC0`/`0x431860`) answer `+0xC`/`+0x10`; the
/// cache builder `0x480370` stores the wrapper at `+0x18` and one page wrapper
/// per `0x193` node at `node+0x30`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReinforcementPos {
    /// `+8`: the list index the wrapper answers for, which the page getter
    /// uses to re-read the installed record.
    pub index: u32,
    /// `+0xC`: `IScriptReinforcementPos.getX`.
    pub x: u32,
    /// `+0x10`: `getY`.
    pub y: u32,
    /// The `0x193` pages at `+0x14`.
    pub pages: Vec<ReinforcementPage>,
}

/// One class-`0x193` page of a [`ReinforcementPos`]: the
/// `IScriptReinforcementPage` fields (`0x4827A0`'s reads and the vtable
/// `0x4DFD90` getters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReinforcementPage {
    /// `+0xC`: `getSourceUnit`'s unit id (`0x436200` resolves it in the map's
    /// `+0x254` unit list).
    pub source_unit_id: u32,
    /// `+0x10`: `getDirectionType` (`0x436190`, `4` when the cell is `4`).
    pub direction: u32,
    /// `+0x14`: `getStartTurn` (`0x431880`).
    pub start_turn: u32,
    /// `+0x18`: `getEndTurn` (`0x4318A0`).
    pub end_turn: u32,
    /// `+0x1C`: `getTurnType` (`0x435680`).
    pub turn_type: u32,
    /// `+0x20` at tag `>= 0x446`, else `0`: `isForce` tests it (`0x436270`).
    pub force: u32,
    /// `+0x24`: `isRelativeTurn` tests it (`0x430EE0`).
    pub relative_turn: u32,
    /// `+0x28`: the gate `isCondition` (`0x4361C0`) evaluates through
    /// `0x4127C0`; the `0x48A800` block behind it is priced but not retained
    /// (the evaluator is the event layer's debt).
    pub condition: u32,
}

/// One class-`0x197` element of the map's `+0x27C` list: an
/// `IScriptForceSortie` (typelib type 64).
///
/// The loader `0x47D3C0` reads `+0xC`/`+0x10`; the cache builder `0x480770`
/// stores the wrapper at `+0x14`, and `0x436290`/`0x4362A0` answer `GetUnit`
/// (the `+0xC` id resolved in the session's player list) and `getNumber`
/// (`+0x10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForceSortie {
    /// `+0xC`: the unit id `getUnit` resolves.
    pub unit_id: u32,
    /// `+0x10`: `getNumber`.
    pub number: u32,
}

/// One class-`0xCE` element of the map's `+0x260` list: the
/// `IScriptSwitchTable` records (`0x482690`, vtable `0x4DE614`).
///
/// The getters read `node+8` (id), `+0x10`/`+0x14` (the picture pair),
/// `+0x18`/`+0x1C` (name/description) and `+0x20` (the switch state, the only
/// cell `setSwitch` writes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSwitch {
    /// `+8`: `getSwitchId`.
    pub index: u32,
    /// `+0x10`/`+0x14`: `getSwitchResourceHandle`'s pair.
    pub icon: (u32, u32),
    /// `+0x18`: `getSwitchName`.
    pub name: String,
    /// `+0x1C`: `getSwitchDescription`.
    pub description: String,
    /// `+0x20` at load: the state `isSwitchOn` reads and `setSwitch` rewrites.
    pub on: u32,
}

/// One class-`0xD6` element of the map's `+0x288` list, wrapped by the generic
/// data list `getShopDataList` answers.
///
/// The loader `0x47DAF0` reads one word `+0xC` and, at tag `>= 0x462`, a
/// `0x195` list; the cache builder `0x480370` stores a shop-data wrapper at
/// `node+0x1C` (`0x4DE030`), whose `getId` is `node+8` and whose other members
/// resolve the project shop table `+0x6D4` (not decoded,
/// `base data lists`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShopData {
    /// `+8`: the list index `getId` answers.
    pub index: u32,
    /// `+0xC`: the shop layout id the name lookup keys on.
    pub layout_id: u32,
    /// The `0x195` list at `+0x10` (count only).
    pub command_count: u32,
}

/// One class-`0x385` record of project `+0xAC`: the map-colour table
/// `getMapColorIndex` (`0x43EF40`) searches.
///
/// The loader `0x480F90` reads `+0x10` (one word), two bytes at `+0x14` and a
/// text at `+0xC`; the getter compares the node's list index (`+8`) with the
/// map record's `+0x1E0` and answers the byte at `+0x15`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapColorRecord {
    /// `+8`: the list index the map record's `+0x1E0` matches.
    pub index: u32,
    /// `+0x10`: the record's one word.
    pub value: u32,
    /// `+0x14`: the first byte of the pair.
    pub flag: u8,
    /// `+0x15`: the colour index `getMapColorIndex` answers.
    pub color_index: u8,
    /// `+0xC`: the record's text.
    pub name: String,
}

/// One class-`0x1F4` element of a map record's tail event lists, as the
/// `IScriptEvent` wrapper (vtable `0x4DD930`) reads it.
///
/// The measured surface is the set `EventChecker.enterEventChecker` reads on
/// the battle-setup path (`utility\utility-event.js`): `getExecutedMark` /
/// `setExecutedMark` (the mark registry the map install `0x418D80` seeds with
/// `+0xC = 0` per element, keyed by `+0x10 = element+8`), `isEvent` (the
/// `+0x5C` enable word and the `+0x4C` page list through `0x416200`),
/// `useCachedEventPage` (`+0x60`) and `startEvent` (the selected page's
/// command list). `getAssociateRecollectionEvent` reads `+0x50`/`+0x54`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEvent {
    /// `+8`: the list index `0x48F120` writes, which the mark registry and
    /// the recollection lookup key on.
    pub id: u32,
    /// `+0x20`: the event type word (`EventType`).
    pub kind: u32,
    /// `+0x5C`: the word `isEvent` tests first; a zero disables the event.
    pub enabled: u32,
    /// `+0x50`: the associate-recollection gate.
    pub recollection_gate: u32,
    /// `+0x54`: the associate-recollection id.
    pub recollection_id: u32,
    /// The `0x1F5` pages at `+0x4C`.
    pub pages: Vec<MapEventPage>,
}

/// One `0x1F5` page of a [`MapEvent`]: the condition word `0x48A760` reads and
/// the `0x1F6` command records.
/// Decoded fields of a `0x48A800` page-condition block (`0x4127C0` evaluator).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageCondition {
    pub flags: u32,
    pub self_switch_enabled: u32,
    pub self_switch_mode: u32,
    pub self_switch_ids: Vec<u32>,
    pub global_switches: Vec<(u32, u32)>,
    pub local_switches: Vec<(u32, u32)>,
    pub rest_switches: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEventPage {
    /// The list index `0x48F120` writes to the page's `+8`.
    pub index: u32,
    /// The condition word. Non-zero selects the `0x48A800` condition block.
    pub condition: u32,
    /// Decoded `0x48A800` condition data when `condition != 0`.
    pub condition_data: Option<PageCondition>,
    /// The `0x1F6` command records in stored order.
    pub commands: Vec<MapEventCommand>,
    /// Offset of the page's first byte inside the section.
    pub offset: usize,
}

/// One `0x1F6` command record of a page: the list index, the type word the
/// command factory (`0x4857E0`) keys the class by, and, for the classes whose
/// scalar body this port decodes, the class's own words.
///
/// The body words are what the command class's `load` writes (`+0xC`, `+0x10`,
/// `+0x14` for the `0x486B80` body the `VICTORYMAP` command `0x579` shares);
/// they are the cells `startEvent` hands the command machine. A class whose
/// body is only priced (texts, nested lists) keeps `words: None`, so a caller
/// cannot mistake a priced extent for decoded parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEventCommand {
    /// The list index `loadDataList` writes to the record's `+8`.
    pub index: u32,
    /// The command type word at `+0xC`.
    pub type_id: u32,
    /// The class's own words in read order when the body is decoded.
    pub words: Option<Vec<u32>>,
    /// Offset of the record's first byte inside the section.
    pub offset: usize,
}

/// The seven `(first, reference)` music-handle slots at map record `+0x1E8..+0x220`.
/// Order matches `IScriptMapInfo` vtable slots 20..=26:
/// PlayerTurn, EnemyTurn, AllyTurn, PlayerBattle, EnemyBattle, AllyBattle, BattleSetup.
pub const DEFAULT_MUSIC_HANDLES: [(u32, u32); 7] = [(0, crate::sound::UNSET_REFERENCE); 7];

/// One decoded map record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRecord {
    /// The list index the loader stores at `+8` (`0x48F191`).
    pub index: u32,
    /// `+0x20`.
    pub width: u32,
    /// `+0x24`.
    pub height: u32,
    /// `+0x28`: the count of the `+0x30` sortie positions; the script
    /// interface answers it as `getSortieMaxCount` (`0x42DB60`).
    pub sortie_max: u32,
    /// The `+0x30` pairs, `sortie_max` of them (`x`, `y`); `getSortiePosX`/
    /// `getSortiePosY` (`0x43EEA0`/`0x43EEF0`) answer `[+0x30 + i*8]` and its
    /// second word, `-1` for an index outside `0..sortie_max`.
    pub sortie_positions: Vec<(u32, u32)>,
    /// `+0x2C`; `getChapterNumber` (`0x42F6F0`).
    pub chapter: u32,
    /// `+0x1E0`: the map-colour id `getMapColorIndex` (`0x43EF40`) matches
    /// against the project `+0xAC` list's node index.
    pub color_id: u32,
    /// `+0x1C0`; `isBattleSetupScreenDisplayable` (`0x43F820`) answers
    /// `+0x1C0 != 0`.
    pub battle_setup_displayable: u32,
    /// `+0x1C4`; `getMapType` (`0x43F800`).
    pub map_type: u32,
    /// `+0x1C8`; `isMapScroll` (`0x43F840`) answers `+0x1C8 != 0`.
    pub map_scroll: u32,
    /// `+0x1D8`/`+0x1DC`: the graphics pair `getFixedBackgroundImage`
    /// (`0x43EFA0`) turns into a picture; `(0, 0x20000)` is the native null.
    pub fixed_background: (u32, u32),
    /// The first `width*height*4` array (`+0x220`). The loader copies the bytes
    /// straight into a fresh array (`0x47FC32..0x47FCBE`), so this is the
    /// stream's own `width*height` `u32`s in row-major order. **The per-cell
    /// encoding is not decoded**: on this copy record 64 (`0x4587AC`) carries
    /// `0` in most cells and values such as `0x2002020E`/`0x10000000` elsewhere,
    /// and record 63 (the `OP` start map) carries a distinct ascending value in
    /// every cell — a low-half id with high-half flags is one reading, not a
    /// measured one, so the draw path does not interpret these words yet.
    pub cells: Vec<u32>,
    /// The second `width*height*4` array (`+0x224`), the same shape read again.
    pub cells_second: Vec<u32>,
    /// `+0x28C`: the tile text (`tile_text_probe` on record 2); the script interface
    /// answers it as `getMapName` (`0x43ECF0`, the localization-on branch).
    pub tile_text: String,
    /// `+0x290`: the custom-data script text.
    ///
    /// This is the cell `custom` answers from: the wrapper builder `0x480260`
    /// passes this text to `sys_getObjectFromString` (`0x46F8C0`, an
    /// `IActiveScript::ParseScriptText` of the text) and caches the resulting
    /// object at `+0x310`; the interface body `0x43FBC0` answers that cache,
    /// building an empty script `Object` when the cell is null and throwing
    /// `"Address of invalid map data."` when the record is gone. Record 63 of
    /// this copy's list (`+8` index 1, the `OP` start map, at `0x44A0FA`, end
    /// `0x4587AC`) carries this text at `0x44AF7A` with a **zero** length word,
    /// so the start map's custom object is empty (see `script_js::map_info_get`).
    pub custom_script: String,
    /// `+0x10`.
    pub kind: u32,
    /// `+0x14`.
    pub style: u32,
    /// `+0x18`, read after the two `+0x10`/`+0x14` words.
    pub name: String,
    /// `+0x1C`.
    pub description: String,
    /// The six sub-list counts, in loader order (`0x47FD05..0x47FD74`): two
    /// class-`0x196` event lists, one class-`0xCE` place list, then three
    /// class-0 object lists. The object lists are the ones the session's unit
    /// members answer — `+0x228` (index 3) is the enemy list, `+0x230` (4) the
    /// ally list and `+0x294` (5) the guest list — because `0x418A50` copies
    /// `+0x228`/`+0x230` into the map object's `+0x3C`/`+0x40`
    /// (`[0x502FB4]+0x28C`/`+0x290`, what `0x43D3A0`/`0x43D3D0` read) and
    /// `0x43D400` reads `[+0x264]+0x294` for the guest list.
    pub sub_lists: [u32; 6],
    /// The elements of that list's three class-0 sub-lists, in `sub_lists`
    /// order: enemy (`+0x228`), ally (`+0x230`), guest (`+0x294`).
    pub place_units: [Vec<PlaceUnit>; 3],
    /// The six event-list counts at `+0x238`..`+0x24C`
    /// (`0x47FF3C..0x47FF9E`, class `0x1F4`), in stream order. The six
    /// members slots 11..16 of `IScriptGameSession` answer them in the same
    /// order: `getPlaceEventList` (`0x43D430`), `getAutoEventList`
    /// (`0x43D470`), `getTalkEventList` (`0x43D4B0`), `getOpeningEventList`
    /// (`0x43D4F0`), `getEndingEventList` (`0x43D530`) and
    /// `getCommunicationEventList` (`0x43D570`).
    pub tail_events: [u32; 6],
    /// The elements of the six event lists, in `tail_events` order. Every list
    /// is retained cell by cell: the six `IScriptGameSession` members answer
    /// their `getData(i)` from here, and the battle-setup entry's
    /// `EventChecker` walks the opening list (`+0x244`, index 3).
    pub events: [Vec<MapEvent>; 6],
    /// The class-`0xCE` elements of `+0x260`: the `getLocalSwitchTable`
    /// records (`IScriptSwitchTable`, vtable `0x4DE614`).
    pub local_switches: Vec<LocalSwitch>,
    /// The class-`0x192` elements of `+0x250`: the reinforcement positions
    /// `getReinforcementPosCount`/`getReinforcementPos` answer.
    pub reinforcements: Vec<ReinforcementPos>,
    /// The class-`0x197` elements of `+0x27C`: the forced-sortie records
    /// `getForceSortieCount`/`getForceSortie` answer.
    pub force_sorties: Vec<ForceSortie>,
    /// The class-`0x9C6` ids of `+0x2A0`: the objects
    /// `getSortieAggregation().getObjectCount()` counts.
    pub sortie_aggregation: Vec<u32>,
    /// The class-`0x196` texts of `+0x280`: `getVictoryCondition`.
    pub victory_conditions: Vec<String>,
    /// The class-`0x196` texts of `+0x284`: `getDefeatCondition`.
    pub defeat_conditions: Vec<String>,
    /// The class-`0xD6` elements of `+0x288`: the `getShopDataList` records.
    pub shop_data: Vec<ShopData>,
    /// The four class-0 unit lists outside `sub_lists`, in `getListFromUnitGroup`
    /// order: `+0x22C` (2), `+0x234` (4), `+0x298` (7) and `+0x254` (5).
    pub tail_units: [Vec<PlaceUnit>; 4],
    /// The seven `(first, reference)` music handles at `+0x1E8..+0x220`
    /// (`PlayerTurn`, `EnemyTurn`, `AllyTurn`, `PlayerBattle`, `EnemyBattle`,
    /// `AllyBattle`, `BattleSetup`).
    pub music_handles: [(u32, u32); 7],
    /// The offset the record ends at (the next record's `u32` index).
    pub end: usize,
}

impl MapRecord {
    /// The element count of the list one `IScriptGameSession` member answers.
    ///
    /// `None` for `getMapCommonEventList`: its native answer is the project
    /// block's `+0xB0` list, not a record cell — `0x43D5B0` reads
    /// `session+0x56F88`'s `[+0] -> +0x1C` slot of the array `0x45A960` builds
    /// from `[0x503270]+0xB0` (see `script_js::session_map_common_event_list`),
    /// and that project table is not decoded. The record offsets below are the
    /// ones the loader writes (`0x47FD05..0x47FF9E`) and the ones each getter
    /// reads, so the answer is the engine's own count, not a guess.
    pub fn script_list_count(&self, member: &str) -> Option<(&'static str, u32)> {
        let (offset, count) = match member {
            "getEnemyList" => ("+0x228", self.sub_lists[3]),
            "getAllyList" => ("+0x230", self.sub_lists[4]),
            "getGuestList" => ("+0x294", self.sub_lists[5]),
            "getPlaceEventList" => ("+0x238", self.tail_events[0]),
            "getAutoEventList" => ("+0x23C", self.tail_events[1]),
            "getTalkEventList" => ("+0x240", self.tail_events[2]),
            "getOpeningEventList" => ("+0x244", self.tail_events[3]),
            "getEndingEventList" => ("+0x248", self.tail_events[4]),
            "getCommunicationEventList" => ("+0x24C", self.tail_events[5]),
            _ => return None,
        };
        Some((offset, count))
    }

    /// The elements of the list one `IScriptGameSession` member answers, for the
    /// three class-0 unit lists.
    ///
    /// `None` for the event lists ([`Self::script_list_events`]).
    pub fn script_list_units(&self, member: &str) -> Option<&[PlaceUnit]> {
        let slot = match member {
            "getEnemyList" => 0,
            "getAllyList" => 1,
            "getGuestList" => 2,
            _ => return None,
        };
        Some(&self.place_units[slot])
    }

    /// The elements of the six event lists (`+0x238`..`+0x24C`), in the member
    /// order [`Self::script_list_count`] records.
    ///
    /// `getOpeningEventList` (`0x43D4F0`) is the member the battle-setup
    /// entry's `EventChecker.enterEventChecker` walks
    /// (`utility\utility-event.js`); the other five answer the same shape so a
    /// later scene can walk them without a fabricated list.
    pub fn script_list_events(&self, member: &str) -> Option<&[MapEvent]> {
        let slot = match member {
            "getPlaceEventList" => 0,
            "getAutoEventList" => 1,
            "getTalkEventList" => 2,
            "getOpeningEventList" => 3,
            "getEndingEventList" => 4,
            "getCommunicationEventList" => 5,
            _ => return None,
        };
        Some(&self.events[slot])
    }

    /// The class-0 unit list `getListFromUnitGroup` answers for `group`
    /// (`0x43FA70`'s switch).
    ///
    /// Groups `1..=7` are record cells; group `0` and every group above `8`
    /// answer `None` because their source is the base-data unit list
    /// `[0x503270]+0x1F8`, which this record does not own. Group `8` reads the
    /// session's own `+0x22C` list and is also outside the record.
    pub fn unit_group(&self, group: u32) -> Option<&[PlaceUnit]> {
        match group {
            1 => Some(&self.place_units[0]),
            2 => Some(&self.tail_units[0]),
            3 => Some(&self.place_units[1]),
            4 => Some(&self.tail_units[1]),
            5 => Some(&self.tail_units[3]),
            6 => Some(&self.place_units[2]),
            7 => Some(&self.tail_units[2]),
            _ => None,
        }
    }

    /// The map-colour index `getMapColorIndex` (`0x43EF40`) answers from the
    /// project `+0xAC` list: the record whose list index is `+0x1E0`, its byte
    /// `+0x15`; `0` when no record matches (the native out-parameter's initial
    /// value).
    pub fn map_color_index(&self, colors: &[MapColorRecord]) -> u32 {
        colors
            .iter()
            .find(|record| record.index == self.color_id)
            .map_or(0, |record| u32::from(record.color_index))
    }

    /// One cell of the `+0x220` array as the layer blitter reads it
    /// (`0x406680`), or `None` outside the map.
    pub fn cell(&self, x: u32, y: u32) -> Option<MapCell> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = usize::try_from(y * self.width + x).ok()?;
        let word = *self.cells.get(index)?;
        // `0x40672A..0x406740`: `ecx = word >> 16`, `chip = ecx & 0xFFF`,
        // `selector = (ecx >> 12) & 0xF`. The low 16 bits are not read on this
        // path; the start map's ascending low half is a terrain-like id, not the
        // chip picture (erratum 2026-12-11 to the earlier "low half is the chip
        // id" note, which the blitter's own reads contradict).
        Some(MapCell {
            terrain: (word & 0xFFFF) as u16,
            chip: ((word >> 16) & 0x0FFF) as u16,
            selector: ((word >> 28) & 0x000F) as u8,
        })
    }
}

/// One map cell word, decoded the way the layer blitter reads it.
///
/// `0x406700..0x4067D0`: the cell word's bits 16..27 are the chip graphics
/// id and its bits 28..31 select one of the two session graphics-set lists and
/// a flag the blitter's second pass tests. The six measured selectors map to
/// (`session` list, flag) pairs — `0`/`1` the `+0x4D0` list, `2`/`3` the
/// `+0x490` list, `4`/`5` no list at all (the blitter skips the cell). The
/// odd selectors set the flag that makes the `+0x224` pass skip the cell. A
/// selector above `5` leaves the blitter's own defaults, which are not
/// modelled here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapCell {
    /// Bits 0..16. Not read by the blitter; kept as the word's own value.
    pub terrain: u16,
    /// Bits 16..28: the chip graphics id the node list is searched by.
    pub chip: u16,
    /// Bits 28..32: the graphics-set and flag selector.
    pub selector: u8,
}

impl MapCell {
    /// The session graphics-set list the selector routes this cell to:
    /// `session+0x4D0` for `0`/`1`, `session+0x490` for `2`/`3`, and `None`
    /// for `4`/`5`, which the blitter draws nothing for.
    pub fn graphics_set(&self) -> Option<ChipGraphicsSet> {
        match self.selector {
            0 | 1 => Some(ChipGraphicsSet::At4D0),
            2 | 3 => Some(ChipGraphicsSet::At490),
            _ => None,
        }
    }

    /// The flag the blitter's `+0x224` pass tests: a set cell is skipped there
    /// (`0x40677E..0x406781`) and only drawn in the `+0x220` pass.
    pub fn second_array_skip(&self) -> bool {
        self.selector % 2 == 1
    }
}

/// The two session graphics-set lists the map blitter searches (`0x4067A4`,
/// `0x406793`). Both are filled from the project's map-chip data, which the
/// port does not decode yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipGraphicsSet {
    /// `[session+0x490]`: selectors `2`/`3`.
    At490,
    /// `[session+0x4D0]`: selectors `0`/`1`.
    At4D0,
}

/// One decoded map list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapList {
    /// Offset of the declared count (`DataSection::cursor()`).
    pub at: usize,
    /// The declared record count.
    pub count: u32,
    /// The records whose header, six sub-lists and tail the walk finished.
    pub records: Vec<MapRecord>,
    /// Why the walk stopped before [`Self::count`], when it did.
    pub stop: Option<String>,
    /// The offset the walk stopped at.
    pub stop_at: usize,
}

impl MapList {
    /// Offset after the last record the walk finished (or where it stopped),
    /// i.e. where the loader's cursor next reads.
    pub fn end(&self) -> usize {
        self.records
            .last()
            .map_or(self.stop_at, |record| record.end)
    }
    /// Whether the walk reached every declared record.
    pub fn complete(&self) -> bool {
        self.stop.is_none() && self.records.len() == self.count as usize
    }

    /// The record whose `+8` index is `id`, among the ones the walk finished.
    ///
    /// `0x45A730` walks project `+0xA0` comparing `record+8`; a caller only gets
    /// an answer for a record the walk measured.
    pub fn record_with_index(&self, id: u32) -> Option<&MapRecord> {
        self.records.iter().find(|record| record.index == id)
    }
}

/// Walk one class-`0` list at `at` and answer the offset it ends at.
///
/// The base-data block's class-`0` unit list is the left anchor of the class
/// list `getClass` resolves through (`0x494160` reads class `0` then class `1`),
/// so [`crate::class_list`] scans for that pair. The elements are walked with
/// the same `0x475940` record the map sub-lists use; their cells are dropped
/// because only the end of the list is consumed here.
pub(crate) fn walk_place_list(bytes: &[u8], at: usize, tag: u32) -> Result<usize> {
    let mut cursor = Reader { bytes, at, tag };
    cursor.place_list(0, "base-data unit list")?;
    Ok(cursor.at)
}

/// Decode the map list at the section's hand-off cursor.
///
/// The count is always reported; the walk keeps only the records it finished
/// and names why it stopped, so a caller never answers records it did not
/// measure.
pub fn decode(section: &DataSection, tag: u32) -> Result<MapList> {
    let mut cursor = Reader {
        bytes: section.bytes(),
        at: section.cursor(),
        tag,
    };
    let at = cursor.at;
    let count = cursor.word("map list count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio map: the list at {at:#x} declares {count} records (limit {MAX_RECORDS})"
        );
    }
    let mut records = Vec::new();
    let mut stop = None;
    let mut stop_at = cursor.at;
    for ordinal in 0..count {
        let start = cursor.at;
        match record(&mut cursor, start) {
            Ok(record) => {
                records.push(record);
                stop_at = cursor.at;
            }
            Err(error) => {
                // The whole chain: the record's position, then every context the
                // walk added, then the byte-level reason.
                stop = Some(format!(
                    "map record {} of {count} at {start:#x}: {error:#}",
                    ordinal + 1
                ));
                stop_at = cursor.at;
                break;
            }
        }
    }
    Ok(MapList {
        at,
        count,
        records,
        stop,
        stop_at,
    })
}

/// One element of the project block's map-common-event list (`project+0xB0`,
/// class `0x1F4`), as the project loader's cursor reaches it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonEvent {
    /// The list index `0x48F120` writes to the record's `+8`.
    pub index: u32,
    /// The record's type word (`+0x20`, the first `u32` the loader reads).
    pub kind: u32,
    /// The seven-word type-9 block at `+0x44` for a map-common event: word 0
    /// is `getCommonEventInfo().getEventType()` and word 1 `isFirst()`.
    pub info: Option<[u32; 7]>,
    /// The full decoded `IScriptEvent` cells so map-common events answer
    /// `getExecutedMark`, `setExecutedMark`, `isEvent`, and `startEvent`.
    pub event: MapEvent,
}

/// The project block's map-common-event list (`project+0xB0`, class `0x1F4`).
///
/// The list is not the map block's: the project sub-loader `0x494CE0` reads it
/// after the map list and three name lists, in cursor order
/// (`0x494CF8..0x494D67`):
///
/// ```text
/// [0x494D04] 0x384 list  → project +0xA4
/// [0x494D13] 0x384 list  → project +0xA8
/// [0x494D38] 0x385 list  → project +0xAC   (tag >= 0x4FE)
/// [0x494D5D] 0x1F4 list  → project +0xB0   (tag >= 0x3F9)
/// ```
///
/// `[0x503270]+0xB0` is the list `0x45A960` wraps at slot `+0x1C` of the
/// `0x274`-byte array (`0x45AA4C..0x45AA5D`), which
/// `session.getMapCommonEventList` answers (`[[session+0x56F88]+0]+0x1C`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEvents {
    /// Where the map list ends and the three prefix lists begin.
    pub start: usize,
    /// Record counts of the two class-`0x384` lists, in loader order.
    pub prefix_384: [u32; 2],
    /// The class-`0x385` list's record count; `None` below the `0x4FE` gate,
    /// where the native builds an empty container and reads nothing.
    pub prefix_385: Option<u32>,
    /// The class-`0x385` records themselves: the map-colour table
    /// `getMapColorIndex` (`0x43EF40`) searches.
    pub colors: Vec<MapColorRecord>,
    /// Offset of the map-common-event list's count word (`0x494D5D`).
    pub at: usize,
    /// The declared record count.
    pub count: u32,
    /// The elements whose walk finished.
    pub records: Vec<CommonEvent>,
    /// Why the walk stopped before [`Self::count`], when it did.
    pub stop: Option<String>,
    /// The offset the walk stopped at.
    pub stop_at: usize,
}

impl ProjectEvents {
    /// The element at `index`, among the ones the walk finished.
    pub fn record_at(&self, index: usize) -> Option<&CommonEvent> {
        self.records.get(index)
    }

    /// Whether the walk reached every declared record.
    pub fn complete(&self) -> bool {
        self.stop.is_none() && self.records.len() == self.count as usize
    }
}

/// Walk the project block from the map list's end to its map-common-event
/// list (`0x494CE0`, `0x494D04..0x494D67`), keeping each element's head.
///
/// The project loader reads the section in one cursor order, so the list is
/// addressed the same way: the map list walk must finish, then the three prefix
/// lists are walked with their own grammars ([`list_384`], [`list_385`]) before
/// the count word. A copy below the `0x3F9` gate builds the empty container
/// (`0x45D7C0(0x1F4)`) and reads no count, which is the native empty list, not
/// a fabricated one.
pub fn decode_project_events(section: &DataSection, tag: u32) -> Result<ProjectEvents> {
    let maps = decode(section, tag)?;
    if !maps.complete() {
        bail!(
            "the project block's map-common-event list sits after the {} map records, but the \
             map list walk stops at {:#x}: {}",
            maps.count,
            maps.stop_at,
            maps.stop.as_deref().unwrap_or("the walk finished fewer records")
        );
    }
    let start = maps.end();
    let mut cursor = Reader {
        bytes: section.bytes(),
        at: start,
        tag,
    };
    let first = list_384(&mut cursor, "project +0xA4 0x384 list")?;
    let second = list_384(&mut cursor, "project +0xA8 0x384 list")?;
    let colors = if tag >= 0x4FE {
        color_list(&mut cursor, "project +0xAC 0x385 list")?
    } else {
        Vec::new()
    };
    let third = (tag >= 0x4FE).then(|| colors.len() as u32);
    if tag < 0x3F9 {
        // `0x494D71..0x494D7B`: the closed gate builds the empty container and
        // reads nothing, so the count is 0 by the loader's own construction.
        return Ok(ProjectEvents {
            start,
            prefix_384: [first, second],
            prefix_385: third,
            colors,
            at: cursor.at,
            count: 0,
            records: Vec::new(),
            stop: None,
            stop_at: cursor.at,
        });
    }
    let at = cursor.at;
    let count = cursor.word("project map-common-event list count")?;
    if count > MAX_RECORDS {
        bail!("the map-common-event list at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut records = Vec::new();
    let mut stop = None;
    let mut stop_at = cursor.at;
    for ordinal in 0..count {
        let record_start = cursor.at;
        match common_event(&mut cursor) {
            Ok(record) => {
                records.push(record);
                stop_at = cursor.at;
            }
            Err(error) => {
                stop = Some(format!(
                    "map-common event {} of {count} at {record_start:#x}: {error:#}",
                    ordinal + 1
                ));
                stop_at = cursor.at;
                break;
            }
        }
    }
    Ok(ProjectEvents {
        start,
        prefix_384: [first, second],
        prefix_385: third,
        colors,
        at,
        count,
        records,
        stop,
        stop_at,
    })
}

/// One record of the map-common-event list, after its list index.
fn common_event(cursor: &mut Reader) -> Result<CommonEvent> {
    let index = cursor.word("list record index")?;
    let head = event(cursor, 0)?;
    Ok(CommonEvent {
        index,
        kind: head.kind,
        info: head.map_common,
        event: MapEvent {
            id: index,
            kind: head.kind,
            enabled: head.enabled,
            recollection_gate: head.recollection_gate,
            recollection_id: head.recollection_id,
            pages: head.pages,
        },
    })
}

/// One class-`0x384` list: the record is four words, the `0x180`-byte block
/// copied to `+0x20`, then one text (`0x480EE0`, vtable `0x4E21A0` slot 2).
fn list_384(cursor: &mut Reader, what: &str) -> Result<u32> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    for ordinal in 0..count {
        cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        for _ in 0..4 {
            cursor.word("0x384 record word")?;
        }
        cursor.take(0x180, "0x384 record block +0x20")?;
        cursor.text("0x384 record text +0xC")?;
    }
    Ok(count)
}

/// One class-`0x385` list: the record is one word, two bytes and one text
/// (`0x480F90`, vtable `0x4E1EA4` slot 2).
///
/// The list is the project's `+0xAC` map-colour table: `getMapColorIndex`
/// (`0x43EF40`) matches the map record's `+0x1E0` against each node's list
/// index and answers the node's `+0x15` byte.
fn color_list(cursor: &mut Reader, what: &str) -> Result<Vec<MapColorRecord>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut colors = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let value = cursor.word("0x385 record word +0x10")?;
        let flag = cursor.byte("0x385 record byte +0x14")?;
        let color_index = cursor.byte("0x385 record byte +0x15")?;
        let name = cursor.text("0x385 record text +0xC")?;
        colors.push(MapColorRecord {
            index,
            value,
            flag,
            color_index,
            name,
        });
    }
    Ok(colors)
}

/// One class-`0x196` list: the record is one text (`0x47DD70`), the two map
/// condition lists at the record's `+0x280`/`+0x284`.
fn text_list(cursor: &mut Reader, what: &str) -> Result<Vec<String>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut texts = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let text = cursor.text("0x196 map condition text").with_context(|| {
            format!(
                "the {what} at {at:#x} record {} of {count} (index {index})",
                ordinal + 1
            )
        })?;
        texts.push(text);
    }
    Ok(texts)
}

/// One class-`0xCE` list: the local-switch table at the map record's `+0x260`
/// (`0x482690`, vtable `0x4DE614`).
fn switch_list(cursor: &mut Reader, what: &str) -> Result<Vec<LocalSwitch>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut switches = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let icon = (
            cursor.word("switch word +0x10")?,
            cursor.word("switch word +0x14")?,
        );
        let name = cursor.text("switch text +0x18")?;
        let description = cursor.text("switch text +0x1C")?;
        let on = cursor.word("switch word +0x20")?;
        switches.push(LocalSwitch {
            index,
            icon,
            name,
            description,
            on,
        });
    }
    Ok(switches)
}

/// One class-`0x192` list: the reinforcement positions at the map record's
/// `+0x250` (`0x482730`).
fn reinforcement_list(
    cursor: &mut Reader,
    depth: usize,
    what: &str,
) -> Result<Vec<ReinforcementPos>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut positions = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let x = cursor.word("reinforcement word +0x10")?;
        let y = cursor.word("reinforcement word +0x14")?;
        let pages = reinforcement_pages(cursor, depth + 1).with_context(|| {
            format!(
                "the {what} at {at:#x} record {} of {count} (index {index})",
                ordinal + 1
            )
        })?;
        positions.push(ReinforcementPos {
            index,
            x,
            y,
            pages,
        });
    }
    Ok(positions)
}

/// The class-`0x193` page list of one [`ReinforcementPos`] (`0x4827A0`).
fn reinforcement_pages(cursor: &mut Reader, depth: usize) -> Result<Vec<ReinforcementPage>> {
    let at = cursor.at;
    let count = cursor.word("reinforcement page list count")?;
    if count > MAX_RECORDS {
        bail!(
            "the reinforcement page list at {at:#x} declares {count} records (limit {MAX_RECORDS})"
        );
    }
    let mut pages = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        cursor.word("list record index").with_context(|| {
            format!(
                "the reinforcement page list at {at:#x} record {} of {count}",
                ordinal + 1
            )
        })?;
        let source_unit_id = cursor.word("page word +0x10")?;
        let direction = cursor.word("page word +0x14")?;
        let start_turn = cursor.word("page word +0x18")?;
        let end_turn = cursor.word("page word +0x1C")?;
        let turn_type = cursor.word("page word +0x20")?;
        let force = if cursor.tag >= 0x446 {
            cursor.word("page word +0x24")?
        } else {
            0
        };
        let relative_turn = cursor.word("page word +0x28")?;
        let condition = cursor.word("page gate word +0x2C")?;
        if condition != 0 {
            self::condition(cursor, depth)?;
        }
        pages.push(ReinforcementPage {
            source_unit_id,
            direction,
            start_turn,
            end_turn,
            turn_type,
            force,
            relative_turn,
            condition,
        });
    }
    Ok(pages)
}

/// One class-`0x197` list: the forced-sortie records at the map record's
/// `+0x27C` (`0x47D3C0`).
fn force_sortie_list(cursor: &mut Reader, what: &str) -> Result<Vec<ForceSortie>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut sorties = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let unit_id = cursor.word("force sortie word +0x10")?;
        let number = cursor.word("force sortie word +0x14")?;
        sorties.push(ForceSortie { unit_id, number });
    }
    Ok(sorties)
}

/// One class-`0xD6` list: the shop-data records at the map record's `+0x288`
/// (`0x47DAF0`).
fn shop_list(cursor: &mut Reader, depth: usize, what: &str) -> Result<Vec<ShopData>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut shops = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let layout_id = cursor.word("shop word +0xC")?;
        let command_count = if cursor.tag >= 0x462 {
            cursor.list(R_195, depth + 1, "shop 0x195 list")?
        } else {
            0
        };
        shops.push(ShopData {
            index,
            layout_id,
            command_count,
        });
    }
    Ok(shops)
}

/// One class-`0x9C6` list: the sortie-aggregation objects at `+0x2A0`
/// (`0x47DDF0` stores one word per element).
fn sortie_aggregation_list(cursor: &mut Reader, what: &str) -> Result<Vec<u32>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let mut objects = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let word = cursor.word("0x9C6 record word")?;
        objects.push(word);
    }
    Ok(objects)
}

/// Decode one map record: the loader `0x47FA80`, the six sub-lists and the tail
/// `0x47FEDC`.
fn record(cursor: &mut Reader, start: usize) -> Result<MapRecord> {
    cursor.at = start;
    let index = cursor.word("record index")?;
    let width = cursor.word("map width")?;
    let height = cursor.word("map height")?;
    let sortie_max = cursor.word("map sortie position count +0x28")?;
    if width == 0 || height == 0 {
        bail!("record {index} declares a {width}x{height} map");
    }
    if sortie_max > MAX_REGIONS {
        bail!(
            "record {index} declares {sortie_max} sortie positions; the loader copies count*8 \
             bytes into +0x30 and the next fixed field is +0x1E0, so at most {MAX_REGIONS} fit"
        );
    }
    let mut sortie_positions = Vec::with_capacity(sortie_max as usize);
    for slot in 0..sortie_max {
        let x = cursor.word(&format!("sortie position {slot} x +0x30"))?;
        let y = cursor.word(&format!("sortie position {slot} y +0x34"))?;
        sortie_positions.push((x, y));
    }
    let cells = width
        .checked_mul(height)
        .filter(|cells| *cells <= MAX_CELLS)
        .ok_or_else(|| {
            anyhow::anyhow!("record {index} declares {width}x{height} cells (limit {MAX_CELLS})")
        })?;
    // `+0x2C`, `+0x1E0`, `+0x1C0`, `+0x1C4`; the last one's advance is the
    // `0x47FB21..0x47FB2A` block, so the run is exactly 16 bytes.
    let chapter = cursor.word("record word +0x2C")?;
    let color_id = cursor.word("record word +0x1E0")?;
    let battle_setup_displayable = cursor.word("record word +0x1C0")?;
    let map_type = cursor.word("record word +0x1C4")?;
    if cursor.tag < MAP_EDITOR_TAG {
        bail!(
            "record {index} is read at container tag {:#x}; below {MAP_EDITOR_TAG:#x} the loader \
             reads the editor block through 0x47DA60, which this port does not model",
            cursor.tag
        );
    }
    let mut map_scroll = 0u32;
    if cursor.tag >= MAP_FLAG_TAG {
        map_scroll = cursor.word("record word +0x1C8")?;
    }
    if cursor.tag >= MAP_PAIR_TAG {
        cursor.word("record word +0x1CC")?;
        cursor.word("record word +0x1D0")?;
    }
    let fixed_background = (
        cursor.word("record word +0x1D8")?,
        cursor.word("record word +0x1DC")?,
    );
    // `+0x1E8..+0x220` (`0x38` bytes = 7 `(first, reference)` music handles).
    let mut music_handles = DEFAULT_MUSIC_HANDLES;
    for slot in &mut music_handles {
        let first = cursor.word("map music handle first word")?;
        let reference = cursor.word("map music handle reference")?;
        *slot = (first, reference);
    }
    // The two `width*height*4` cell arrays (`0x47FC32..0x47FCBE`). The loader
    // copies each array's bytes into a fresh `+0x220`/`+0x224` block, so the
    // walk keeps the words in stream order.
    let first_cells = cursor.words(cells as usize, "map cell array +0x220")?;
    let second_cells = cursor.words(cells as usize, "map cell array +0x224")?;
    let tile_text = cursor.text("map text +0x28C")?;
    let custom_script = cursor.text("map custom script text +0x290")?;
    let kind = cursor.word("map word +0x10")?;
    let style = cursor.word("map word +0x14")?;
    let name = cursor.text("map name")?;
    let description = cursor.text("map description")?;
    if cursor.tag < MAP_SIXTH_TAG {
        bail!(
            "record {index} is read at container tag {:#x}; below {MAP_SIXTH_TAG:#x} the sixth \
             sub-list is not in the stream",
            cursor.tag
        );
    }
    // The six sub-lists are interleaved: one `0x48F120` call each, so the stream
    // is `count, records` six times (`0x47FD05..0x47FD74`). Their classes are
    // `0x196` -> `+0x280`, `0x196` -> `+0x284`, `0xCE` -> `+0x260`, then the
    // three class-0 unit lists `+0x228`/`+0x230`/`+0x294`.
    let mut sub_lists = [0u32; 6];
    let mut victory_conditions = Vec::new();
    let mut defeat_conditions = Vec::new();
    let mut local_switches = Vec::new();
    let mut place_units: [Vec<PlaceUnit>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut unit_slot = 0;
    for (slot, class) in SUB_LIST_CLASSES.iter().copied().enumerate() {
        let list = match (slot, class) {
            (0, _) => {
                victory_conditions = text_list(&mut *cursor, "map victory-condition sub-list")?;
                sub_lists[slot] = victory_conditions.len() as u32;
                None
            }
            (1, _) => {
                defeat_conditions = text_list(&mut *cursor, "map defeat-condition sub-list")?;
                sub_lists[slot] = defeat_conditions.len() as u32;
                None
            }
            (2, _) => {
                local_switches = switch_list(&mut *cursor, "map local-switch sub-list")?;
                sub_lists[slot] = local_switches.len() as u32;
                None
            }
            (_, MAP_OBJECT_CLASS) => {
                // The three unit lists are kept element by element: their
                // class-0 records are the objects `getEnemyList`/`getAllyList`/
                // `getGuestList` hand the script, and every unit getter reads
                // one of their cells.
                let units = cursor.place_list(0, "map unit sub-list")?;
                sub_lists[slot] = units.len() as u32;
                place_units[unit_slot] = units;
                unit_slot += 1;
                None
            }
            (_, other) => Some(cursor.list(other, 0, "map sub-list")?),
        };
        if let Some(count) = list {
            sub_lists[slot] = count;
        }
    }
    // The tail `0x47FEDC`, player path: three class-0 lists (`+0x22C`,
    // `+0x234`, `+0x298`), the six event lists (`+0x238`..`+0x24C`), the
    // `0x192` reinforcement list (`+0x250`), the class-0 `+0x254` list, one
    // inline word (`+0x258`), the `0x191` list (`+0x25C`), the inline
    // `0x4834B0` block (`+0x264`), the `0x197` forced-sortie list (`+0x27C`),
    // the `0xD6` shop list (`+0x288`) and the `0x9C6` aggregation list
    // (`+0x2A0`).
    let mut tail_units: [Vec<PlaceUnit>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for slot in 0..3 {
        tail_units[slot] = cursor.place_list(0, "map tail unit list")?;
    }
    // `0x47FF3C..0x47FF9E`: six class-`0x1F4` lists written to `+0x238`,
    // `+0x23C`, `+0x240`, `+0x244`, `+0x248`, `+0x24C` in this order, which is
    // the order the six event members of `IScriptGameSession` read them in.
    let mut tail_events = [0u32; 6];
    let mut events: [Vec<MapEvent>; 6] = Default::default();
    for (slot, count) in tail_events.iter_mut().enumerate() {
        events[slot] = event_list(&mut *cursor, 0, &format!("map tail event list {slot}"))?;
        *count = events[slot].len() as u32;
    }
    let reinforcements = reinforcement_list(&mut *cursor, 0, "map tail +0x250")?;
    tail_units[3] = cursor.place_list(0, "map tail +0x254")?;
    cursor.word("map tail word +0x258")?;
    cursor.list(R_191, 0, "map tail +0x25C")?;
    // `0x4834B0`: four words, the `0x43D` word, then a `0x195` list.
    cursor.take(TAIL_BLOCK, "map tail 0x4834B0")?;
    cursor.list(R_195, 0, "map tail +0x278")?;
    let force_sorties = force_sortie_list(&mut *cursor, "map tail +0x27C")?;
    let shop_data = if cursor.tag >= MAP_EDITOR_TAG {
        shop_list(&mut *cursor, 0, "map tail +0x288")?
    } else {
        Vec::new()
    };
    // Entry 17's count word is also the field source: its low `u16` is `+0x29C`
    // and its high `u16` gates the `0x483F60` block at `+0x2A4`.
    let mut gated = 0u32;
    if cursor.tag >= 0x48A {
        gated = cursor.word("map tail count word +0x29C")?;
    }
    if cursor.tag >= CONDITION_COUNT_TAG && (gated >> 16) != 0 {
        condition_block(cursor)?;
    }
    let sortie_aggregation = if cursor.tag >= 0x48A {
        sortie_aggregation_list(&mut *cursor, "map tail +0x2A0")?
    } else {
        Vec::new()
    };
    Ok(MapRecord {
        index,
        width,
        height,
        sortie_max,
        sortie_positions,
        chapter,
        color_id,
        battle_setup_displayable,
        map_type,
        map_scroll,
        fixed_background,
        cells: first_cells,
        cells_second: second_cells,
        tile_text: tile_text.trim_end_matches('\0').to_string(),
        custom_script: custom_script.trim_end_matches('\0').to_string(),
        kind,
        style,
        name: name.trim_end_matches('\0').to_string(),
        description: description.trim_end_matches('\0').to_string(),
        sub_lists,
        place_units,
        tail_events,
        events,
        local_switches,
        reinforcements,
        force_sorties,
        sortie_aggregation,
        victory_conditions,
        defeat_conditions,
        shop_data,
        tail_units,
        music_handles,
        end: cursor.at,
    })
}

// The record classes the tables name, as constants so the dispatch and the
// error text cannot drift apart.
const R_D3: u32 = 0xD3;
const R_D6: u32 = 0xD6;
const R_191: u32 = 0x191;
const R_192: u32 = 0x192;
const R_193: u32 = 0x193;
const R_194: u32 = 0x194;
const R_195: u32 = 0x195;
const R_197: u32 = 0x197;
const R_9C6: u32 = 0x9C6;
const R_9CC: u32 = 0x9CC;
const R_9CE: u32 = 0x9CE;
const R_9D2: u32 = 0x9D2;
const R_D8: u32 = 0xD8;
const R_1F4: u32 = 0x1F4;
const R_1F5: u32 = 0x1F5;
const R_1F6: u32 = 0x1F6;
const R_1F7: u32 = 0x1F7;
const R_1FA: u32 = 0x1FA;
const R_1FB: u32 = 0x1FB;
const R_1FE: u32 = 0x1FE;
const R_1F9: u32 = 0x1F9;
const R_1FC: u32 = 0x1FC;
const R_1F8: u32 = 0x1F8;
const R_1FD: u32 = 0x1FD;
const R_1FF: u32 = 0x1FF;
const R_D5: u32 = 0xD5;
/// The map event class, used by the tail's six event lists.
const EVENT_CLASS: u32 = 0x1F4;

/// One class's `load`, keyed by the factory's list-element class.
fn class(cursor: &mut Reader, class: u32, depth: usize, index: u32) -> Result<()> {
    if depth > MAX_DEPTH {
        bail!("the record classes nest past {MAX_DEPTH} levels at {:#x}", cursor.at);
    }
    match class {
        MAP_EVENT_CLASS => {
            cursor.text("map event text")?;
        }
        MAP_PLACE_CLASS => {
            cursor.word("place word +0x10")?;
            cursor.word("place word +0x14")?;
            cursor.text("place text +0x18")?;
            cursor.text("place text +0x1C")?;
            cursor.word("place word +0x20")?;
        }
        R_9C6 | R_1FB => {
            // One load (`0x47DDF0`) for both list elements: `0x9C6` (vtable
            // `0x4E18FC`) and the `0x1FB` element the `0x515` command reads
            // (vtable `0x4E2050`, `0x48DDF4..0x48DE1F`).
            cursor.word("0x9C6/0x1FB word")?;
        }
        R_9CC | R_9CE => {
            cursor.word("0x9CC word +0x10")?;
            cursor.word("0x9CC word +0x14")?;
        }
        R_9D2 => {
            for _ in 0..3 {
                cursor.list(R_9CC, depth + 1, "0x9D2 list")?;
            }
        }
        R_D8 => {
            cursor.word("0xD8 word")?;
            cursor.word("0xD8 word")?;
            if cursor.tag >= 0x41F {
                cursor.word("0xD8 word +0x18")?;
                cursor.word("0xD8 word +0x1C")?;
            }
        }
        R_D3 => {
            cursor.word("0xD3 word")?;
            // `0x483E60`: six words, then the tag `>= 0x4EC` word, contiguous.
            cursor.take(28, "0xD3 0x483E60 block")?;
            cursor.list(R_9C6, depth + 1, "0xD3 0x9C6 list")?;
            if cursor.tag >= 0x4CE {
                cursor.list(R_1FE, depth + 1, "0xD3 0x1FE list")?;
            }
        }
        R_D6 => {
            cursor.word("0xD6 word")?;
            if cursor.tag >= 0x462 {
                cursor.list(R_195, depth + 1, "0xD6 0x195 list")?;
            }
        }
        R_195 => {
            cursor.word("0x195 word +0x10")?;
            cursor.word("0x195 word +0x14")?;
            if cursor.tag >= 0x43D {
                cursor.word("0x195 word +0x18")?;
                cursor.list(R_9C6, depth + 1, "0x195 0x9C6 list")?;
            }
            if cursor.tag >= 0x4F3 {
                cursor.list(R_1FE, depth + 1, "0x195 0x1FE list")?;
            }
        }
        R_197 | R_1F7 => {
            // Two classes, one load: `0x1F7` is a list-element class in the
            // general factory (`vtable 0x4E1560`, `load 0x47D3C0`), the same
            // two words `0x197` reads. Only the *command* type `0x1F7`
            // (`0x487660`, vtable `0x4E2140`, the `command` arm) reads three
            // `0x1F7` lists, and those lists hold these two-word elements.
            cursor.word("0x197/0x1F7 word +0x10")?;
            cursor.word("0x197/0x1F7 word +0x14")?;
        }
        R_191 => {
            cursor.list(MAP_OBJECT_CLASS, depth + 1, "0x191 class-0 list")?;
        }
        R_192 => {
            cursor.word("0x192 word +0x10")?;
            cursor.word("0x192 word +0x14")?;
            cursor.list(R_193, depth + 1, "0x192 0x193 list")?;
        }
        R_193 => {
            // `0x4827A0`: five words, tag `>= 0x446` one word, one word, the
            // gate word, then the `0x48A800` object when the gate is set. Each
            // block's `add 4` is its predecessor's advance, so there is no
            // skipped word between them.
            for _ in 0..5 {
                cursor.word("0x193 word")?;
            }
            if cursor.tag >= 0x446 {
                cursor.word("0x193 word +0x20")?;
            }
            cursor.word("0x193 word +0x24")?;
            let gate = cursor.word("0x193 gate word +0x28")?;
            if gate != 0 {
                condition(cursor, depth)?;
            }
        }
        R_194 => {
            let kind = cursor.word("0x194 word +0xC")?;
            let gate = cursor.word("0x194 word +0x10")?;
            if gate != 0 {
                condition(cursor, depth)?;
            }
            match kind {
                0 | 1 => {
                    cursor.word("0x194 type word")?;
                }
                2 => {
                    cursor.take(0x10, "0x194 type-2 block")?;
                    if cursor.tag >= 0x3F1 {
                        cursor.word("0x194 type-2 word")?;
                    }
                }
                0x64 => {
                    cursor.text("0x194 type-0x64 text")?;
                }
                other => bail!(
                    "the 0x194 record at {:#x} carries type {other:#x}, whose sub-record this port \
                     does not price",
                    cursor.at
                ),
            }
            cursor.word("0x194 word +0x30")?;
            cursor.list(R_9C6, depth + 1, "0x194 0x9C6 list")?;
            cursor.word("0x194 word +0x34")?;
            if cursor.tag >= 0x424 {
                let gated = cursor.word("0x194 word +0x38")?;
                cursor.list(R_9C6, depth + 1, "0x194 0x9C6 list")?;
                if (gated >> 16) != 0 {
                    condition_block(cursor)?;
                }
            }
            if cursor.tag >= 0x40D {
                cursor.word("0x194 word +0x44")?;
                cursor.list(R_9CE, depth + 1, "0x194 0x9CE list")?;
            }
        }
        R_1F4 => {
            event(cursor, depth)?;
        }
        R_1F5 => {
            let condition_word = cursor.word("0x1F5 condition word")?;
            if condition_word != 0 {
                condition(cursor, depth)?;
            }
            cursor.list(R_1F6, depth + 1, "0x1F5 command list")?;
        }
        R_1F6 => {
            let kind = cursor.word("command type")?;
            let word = cursor.word("command word +0x10")?;
            if (word >> 16) == 1 {
                cursor.text("command text")?;
            }
            let flags = cursor.word("command word +0x14")?;
            if flags != 0 {
                condition(cursor, depth)?;
            }
            cursor.word("command object word +8")?;
            command(cursor, kind, &mut None)?;
        }
        R_1FA => {
            for _ in 0..5 {
                cursor.word("0x1FA word")?;
            }
            if cursor.tag >= 0x488 {
                cursor.word("0x1FA word +0x20")?;
            }
            cursor.word("0x1FA word +0x24")?;
            condition_block(cursor)?;
            for _ in 0..4 {
                cursor.word("0x1FA word")?;
            }
            let count_word = cursor.word("0x1FA count word")?;
            cursor.list(R_9C6, depth + 1, "0x1FA 0x9C6 list")?;
            if cursor.tag >= CONDITION_COUNT_TAG && (count_word >> 16) != 0 {
                condition_block(cursor)?;
            }
            if cursor.tag >= 0x442 {
                cursor.word("0x1FA word +0x108")?;
                cursor.word("0x1FA word +0x10C")?;
            }
        }
        R_1FE => {
            // Thirteen words, plus one at tag >= 0x4D5.
            cursor.take(0x34, "0x1FE block")?;
            if cursor.tag >= 0x4D5 {
                cursor.word("0x1FE word +0x38")?;
            }
        }
        MAP_OBJECT_CLASS => {
            place(cursor, depth, index)?;
        }
        R_1F8 => {
            // General factory case `0x48DEA7`, vtable `0x4E1CC4`, load
            // `0x47D3C0` — the same two words `0x197` reads.
            cursor.word("0x1F8 word +0x10")?;
            cursor.word("0x1F8 word +0x14")?;
        }
        R_1F9 => {
            // General factory case `0x48DD6E`, vtable `0x4E16C8`, load
            // `0x482990` — four words.
            for _ in 0..4 {
                cursor.word("0x1F9 word")?;
            }
        }
        R_1FC | R_1FD | R_1FF => {
            // General factory cases `0x48DDC4` (`0x4DB7CC`), `0x48DE24`
            // (`0x4E2080`) and `0x4860C5`'s list element (`0x4E1ED0`); every
            // load is `0x47D3C0`, the two words `0x197` reads.
            cursor.word("0x1F7-family word +0x10")?;
            cursor.word("0x1F7-family word +0x14")?;
        }
        R_D5 => {
            // General factory case `0x48D230`, vtable `0x4E1698`, load
            // `0x47D850`: one text, one word, two words, then tag `>= 0x432`
            // the `+0x20` word and, when it is set, the `0x48A800` object.
            cursor.text("0xD5 text +0xC")?;
            cursor.word("0xD5 word +0x10")?;
            cursor.word("0xD5 word +0x18")?;
            cursor.word("0xD5 word +0x1C")?;
            if cursor.tag >= 0x432 {
                let gate = cursor.word("0xD5 word +0x20")?;
                if gate != 0 {
                    condition(cursor, depth)?;
                }
            }
        }
        other => bail!(
            "the list record at {:#x} carries class {other:#x}, which this port has no measured \
             end for",
            cursor.at
        ),
    }
    Ok(())
}

/// One list: the count, then its records (`0x48F120`).
fn list(cursor: &mut Reader, class: u32, depth: usize, what: &str) -> Result<u32> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!(
            "the {what} at {at:#x} declares {count} class-{class:#x} records (limit {MAX_RECORDS})"
        );
    }
    for ordinal in 0..count {
        // `0x48F191`: the record's `u32` list index, then the class's `load`.
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        class_one(cursor, class, depth, index).with_context(|| {
            format!("the {what} at {at:#x} record {} of {count} (index {index})", ordinal + 1)
        })?;
    }
    Ok(count)
}

/// One record of `class`, after its list index.
fn class_one(cursor: &mut Reader, class_id: u32, depth: usize, index: u32) -> Result<()> {
    class(cursor, class_id, depth, index)
}

/// The head cells of one `0x1F4` record: the type word `+0x20`, the enable
/// word `+0x5C`, the recollection pair `+0x50`/`+0x54`, the page list `+0x4C`
/// and, for a map-common event, its type-9 block `+0x44`.
struct EventHead {
    /// The type word `+0x20` the loader reads first.
    kind: u32,
    /// `+0x5C`: the word `IScriptEvent.isEvent`'s body tests before the page
    /// list (`0x41620C`). Loader-written, read by no other measured member.
    enabled: u32,
    /// `+0x50`: `getAssociateRecollectionEvent` (`0x443B5F`) answers null when
    /// it is zero.
    recollection_gate: u32,
    /// `+0x54`: the id the same member resolves in `[0x503270]+0x440` when
    /// the gate is set.
    recollection_id: u32,
    /// The `0x1F5` pages at `+0x4C`, with each page's condition word and its
    /// command type words.
    pages: Vec<MapEventPage>,
    /// The seven-word type-9 block, when the `0x455` gate read it.
    map_common: Option<[u32; 7]>,
}

/// The `0x1F4` event: the type word, `+0x5C`, the type body, two words, the
/// page list, a text, two words, the name and the description (`0x489A20`).
///
/// Answers the type-9 block (`+0x44`, seven words, `0x489EF3..0x489F25`) when
/// the record is a map-common event, whose script wrapper's
/// `getCommonEventInfo()` reads that block ([`decode_project_events`]).
fn event(cursor: &mut Reader, depth: usize) -> Result<EventHead> {
    let kind = cursor.word("event type")?;
    let enabled = cursor.word("event word +0x5C")?;
    let mut map_common = None;
    match kind {
        0 => {
            // `0x489B61..0x489BA3`: three words, then the `0x14`-byte block
            // read by `0x489B90`; the embedded `0xD6` at `+0x38` then loads
            // its own word and `0x195` list. There is no skipped word: each
            // block's `add 4` is its predecessor's advance.
            for _ in 0..3 {
                cursor.word("event type-0 word")?;
            }
            cursor.take(0x14, "event type-0 block +0x0C")?;
            // The embedded `0xD6` at `+0x38` loading its `0x195` list.
            cursor.word("event type-0 0xD6 word")?;
            if cursor.tag >= 0x462 {
                cursor.list(R_195, depth + 1, "event type-0 0x195 list")?;
            }
            cursor.word("event type-0 word +0x20")?;
            cursor.word("event type-0 word +0x24")?;
            cursor.word("event type-0 word +0x28")?;
            let length = cursor.word("event type-0 blob length")?;
            if length > MAX_BLOB {
                bail!(
                    "the 0x1F4 type-0 blob at {:#x} declares {length} bytes (limit {MAX_BLOB})",
                    cursor.at
                );
            }
            cursor.take(length as usize, "event type-0 blob")?;
            if cursor.tag >= 0x3F7 {
                cursor.word("event type-0 word +0x30")?;
                cursor.word("event type-0 word +0x34")?;
            }
            if cursor.tag >= 0x4D2 {
                cursor.word("event type-0 word +0x58")?;
                cursor.word("event type-0 word +0x5C")?;
                cursor.word("event type-0 word +0x60")?;
            }
        }
        1 | 4 | 5 => {}
        2 => {
            cursor.word("event type-2 word")?;
            cursor.word("event type-2 word")?;
            if cursor.tag >= 0x3F7 {
                cursor.word("event type-2 word +0x8")?;
            }
            if cursor.tag >= 0x42D {
                cursor.word("event type-2 word +0xC")?;
            }
        }
        3 => {
            // Erratum: two words, not three.
            cursor.word("event type-3 word")?;
            cursor.word("event type-3 word")?;
            if cursor.tag >= 0x3F6 {
                cursor.text("event type-3 text +0x8")?;
            }
            if cursor.tag >= 0x469 {
                cursor.text("event type-3 text +0xC")?;
            }
        }
        6 => {
            cursor.word("event type-6 word")?;
        }
        7 => {
            if cursor.tag >= 0x406 {
                cursor.take(0x20, "event type-7 block")?;
            }
        }
        9 => {
            if cursor.tag >= 0x455 {
                // `0x489EF3..0x489F25`: 16 + 8 + 4 bytes into the `+0x44`
                // block; word 0 is `getCommonEventInfo().getEventType()`
                // (`0x4317C0` reads `[block+0]`) and word 1 `isFirst()`
                // (`0x435A10` tests `[block+4]`). Below the gate the block is
                // the uninitialised allocation, so no words are claimed.
                let mut block = [0u32; 7];
                for word in &mut block {
                    *word = cursor.word("event type-9 block word")?;
                }
                map_common = Some(block);
            }
        }
        12 => {
            let which = cursor.word("event type-12 selector")?;
            if which != u32::MAX {
                cursor.take(0x18, "event type-12 block")?;
            }
        }
        other => bail!(
            "the 0x1F4 event at {:#x} carries type {other:#x}, whose body this port does not price",
            cursor.at
        ),
    }
    let recollection_gate = cursor.word("event word +0x50")?;
    let recollection_id = cursor.word("event word +0x54")?;
    let pages = event_pages(cursor, depth)?;
    cursor.text("event text +0x58")?;
    cursor.word("event word +0x10")?;
    cursor.word("event word +0x14")?;
    cursor.text("event name")?;
    cursor.text("event description")?;
    Ok(EventHead {
        kind,
        enabled,
        recollection_gate,
        recollection_id,
        pages,
        map_common,
    })
}

/// The `0x1F5` page list at an event's `+0x4C`, keeping each page's condition
/// word and command type words.
///
/// The walk is the generic `0x48F120` list plus the two `class` arms the pages
/// use (`0x1F5` at `0x48A760`, `0x1F6` at `0x4856D0`), so the stream is priced
/// exactly as [`list`] prices it; the difference is that the pages are kept.
fn event_pages(cursor: &mut Reader, depth: usize) -> Result<Vec<MapEventPage>> {
    let at = cursor.at;
    let count = cursor.word("event page list count")?;
    if count > MAX_RECORDS {
        bail!(
            "the event page list at {at:#x} declares {count} class-{R_1F5:#x} records (limit \
             {MAX_RECORDS})"
        );
    }
    let mut pages = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let page_at = cursor.at;
        let index = cursor.word("event page index")?;
        let condition_word = cursor.word("0x1F5 condition word")?;
        let condition_data = if condition_word != 0 {
            Some(condition(cursor, depth)?)
        } else {
            None
        };
        let commands = event_command_list(cursor, depth + 1)?;
        pages.push(MapEventPage {
            index,
            condition: condition_word,
            condition_data,
            commands,
            offset: page_at,
        });
    }
    Ok(pages)
}

/// One `0x1F6` command list inside a page, keeping each record's type word and
/// the class words the walk decodes.
fn event_command_list(cursor: &mut Reader, depth: usize) -> Result<Vec<MapEventCommand>> {
    let at = cursor.at;
    let count = cursor.word("0x1F5 command list count")?;
    if count > MAX_RECORDS {
        bail!(
            "the command list at {at:#x} declares {count} class-{R_1F6:#x} records (limit \
             {MAX_RECORDS})"
        );
    }
    let mut commands = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let record_at = cursor.at;
        let index = cursor.word("command record index")?;
        let kind = cursor.word("command type")?;
        let word = cursor.word("command word +0x10")?;
        if (word >> 16) == 1 {
            cursor.text("command text")?;
        }
        let flags = cursor.word("command word +0x14")?;
        if flags != 0 {
            condition(cursor, depth)?;
        }
        cursor.word("command object word +8")?;
        let mut capture = None;
        command(cursor, kind, &mut capture).with_context(|| {
            format!(
                "the command list at {at:#x} record {} of {count} (index {index})",
                ordinal + 1
            )
        })?;
        commands.push(MapEventCommand {
            index,
            type_id: kind,
            words: capture,
            offset: record_at,
        });
    }
    Ok(commands)
}

/// One tail event list (`0x47FF3C..0x47FF9E`), keeping each element's measured
/// cells.
///
/// The elements are class-`0x1F4` records; [`event`] prices the body and this
/// function stores the cells the `IScriptEvent` wrapper reads on the
/// battle-setup path (`0x4DD930` slots 12..20). A record the body walk cannot
/// price stops the list by name, the same way [`list`] does.
fn event_list(cursor: &mut Reader, depth: usize, what: &str) -> Result<Vec<MapEvent>> {
    let at = cursor.at;
    let count = cursor.word(what)?;
    if count > MAX_RECORDS {
        bail!(
            "the {what} at {at:#x} declares {count} class-{EVENT_CLASS:#x} records (limit \
             {MAX_RECORDS})"
        );
    }
    let mut events = Vec::with_capacity(count as usize);
    for ordinal in 0..count {
        let index = cursor.word("list record index").with_context(|| {
            format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
        })?;
        let head = event(cursor, depth).with_context(|| {
            format!(
                "the {what} at {at:#x} record {} of {count} (index {index})",
                ordinal + 1
            )
        })?;
        events.push(MapEvent {
            id: index,
            kind: head.kind,
            enabled: head.enabled,
            recollection_gate: head.recollection_gate,
            recollection_id: head.recollection_id,
            pages: head.pages,
        });
    }
    Ok(events)
}

/// The `0x475940` placement record on the player path: the prefix, then
/// `0x4760C0`'s tables and the three lists at `0x475E2C..0x475E50`.
///
/// The returned [`PlaceUnit`] keeps the cells the `IScriptUnit` getters read;
/// `+0x54` is the one loader word kept without a member.
fn place(cursor: &mut Reader, depth: usize, index: u32) -> Result<PlaceUnit> {
    // `C+0x00..+0x0C`: `+0x48`, `+0x4C`, `+0x50`, `+0x54`.
    let map_x = cursor.word("place word +0x48")?;
    let map_y = cursor.word("place word +0x4C")?;
    let level = cursor.word("place word +0x50")?;
    let word_54 = cursor.word("place word +0x54")?;
    // `C+0x10`: the `0x50`-byte `+0x58` block, the save grammar's 20 item ids
    // (`0x47599F`; the save writer `0x475390` writes them back).
    let mut item_ids = [0u32; PLACE_BLOCK / 4];
    for word in &mut item_ids {
        *word = cursor.word("place item id +0x58")?;
    }
    cursor.take(0x28, "place block +0x10C")?;
    cursor.word("place word +0x104")?;
    cursor.word("place word +0x108")?;
    let unit_type = cursor.word("place word +0xA8")?;
    let importance = cursor.word("place word +0xAC")?;
    let import_src_id = cursor.word("place word +0xDC")?;
    let original_motion_color = cursor.word("place word +0xE4")?;
    // `+0xE8` is a `u16`: the stream leaves the four-byte grid from `C+0xA0` on.
    if cursor.tag >= 0x429 {
        cursor.half("place word +0xE8")?;
    }
    if cursor.tag >= 0x46B {
        cursor.word("place word +0xEC")?;
    }
    cursor.word("place word +0xE0")?;
    cursor.word("place word +0xF0")?;
    cursor.word("place word +0xF4")?;
    cursor.word("place word +0xF8")?;
    cursor.word("place word +0xFC")?;
    cursor.word("place word +0x100")?;
    cursor.word("place word +0x38")?;
    cursor.word("place word +0x3C")?;
    let name = cursor.text("place text +0x40")?;
    let description = cursor.text("place text +0x44")?;
    // Ten words `+0x168`..`+0x190`, in the order `0x475B79..0x475C31` stores
    // them: hp, exp, wait, invisible, immortal, injury, action stop, sortie
    // state, alive state, class-up count.
    let hp = cursor.word("place word +0x168")?;
    let exp = cursor.word("place word +0x16C")?;
    let wait = cursor.word("place word +0x178")?;
    let invisible = cursor.word("place word +0x17C")?;
    let immortal = cursor.word("place word +0x180")?;
    let injury = cursor.word("place word +0x184")?;
    let action_stop = cursor.word("place word +0x18C")?;
    let sortie_state = cursor.word("place word +0x170")?;
    let alive_state = cursor.word("place word +0x174")?;
    let class_up_count = cursor.word("place word +0x190")?;
    // `0x483A10` at `+0xC`: eleven parameter words at tag `>= 0x418`, ten
    // below it (`0x2C` bytes against `0x28`; the constructor copies all eleven
    // cells, so an older copy leaves the eleventh word unwritten).
    let mut parameters = [0u32; 11];
    let parameter_words = if cursor.tag >= 0x418 { 11 } else { 10 };
    for word in parameters.iter_mut().take(parameter_words) {
        *word = cursor.word("place parameter word +0xC")?;
    }
    // `0x483B50`: the flag word, then eleven words only when it is zero.
    let flag = cursor.word("place 0x483B50 flag")?;
    if flag == 0 {
        cursor.take(0x2C, "place 0x483B50 block")?;
    }
    let custom_script = cursor.text("place script +0x134")?;
    let skill_reference_count = cursor.list(R_9C6, depth + 1, "place 0x9C6 list +0x144")?;
    // `0x4760C0`, player path.
    if cursor.tag >= 0x3EF {
        cursor.list(R_D3, depth + 1, "place 0xD3 list +0x148")?;
    }
    if cursor.tag >= 0x3F1 {
        cursor.list(R_9CC, depth + 1, "place 0x9CC list +0x150")?;
    }
    if cursor.tag >= 0x446 {
        cursor.list(R_9C6, depth + 1, "place 0x9C6 list +0x154")?;
    }
    if cursor.tag >= 0x491 {
        cursor.list(R_9D2, depth + 1, "place 0x9D2 list +0x158")?;
    }
    if cursor.tag >= 0x406 {
        cursor.list(R_D8, depth + 1, "place 0xD8 list +0x14C")?;
    }
    if cursor.tag >= 0x43F {
        for _ in 0..3 {
            cursor.list(R_9CC, depth + 1, "place 0x9CC list +0x15C")?;
        }
    }
    if cursor.tag >= 0x4A4 {
        cursor.word("place word +0x198")?;
        cursor.text("place text +0x19C")?;
    }
    if cursor.tag >= 0x4A5 {
        cursor.word("place word +0x1A4")?;
    }
    // `0x475E1A` and `0x475E2C..0x475E50`.
    cursor.list(R_1F4, depth + 1, "place 0x1F4 list +0x144 tail")?;
    cursor.list(R_194, depth + 1, "place 0x194 list +0x138")?;
    cursor.list(R_9C6, depth + 1, "place 0x9C6 list +0x140")?;
    Ok(PlaceUnit {
        index,
        name: name.trim_end_matches('\0').to_string(),
        description: description.trim_end_matches('\0').to_string(),
        map_x,
        map_y,
        level,
        word_54,
        unit_type,
        importance,
        import_src_id,
        original_motion_color,
        hp,
        exp,
        sortie_state,
        alive_state,
        wait,
        invisible,
        immortal,
        injury,
        action_stop,
        class_up_count,
        item_ids,
        parameters,
        skill_reference_count,
        custom_script: custom_script.trim_end_matches('\0').to_string(),
    })
}

/// A command object's own `load`, keyed by the `0x1F6` type word (`0x4857E0`).
///
/// Every arm is a measured body: the type word, then the words the class reads.
/// A type this port has no body for stops the walk by name.
fn command(cursor: &mut Reader, kind: u32, capture: &mut Option<Vec<u32>>) -> Result<()> {
    match kind {
        0 | 0x64 => {
            for _ in 0..4 {
                cursor.word("command word +0x10")?;
            }
            cursor.text("command text +0xC")?;
        }
        1 | 0x579 | 0x57C | 0x191 | 0x44C | 0x640 => {
            // `0x486B80`: three words. Five factory cases share it. The words
            // are kept when the caller asks: `0x579` is the `VICTORYMAP`
            // command, whose driver arm (`0x40F1A9`) stores exactly these
            // three cells (`+0xC`/`+0x10`/`+0x14`).
            let mut words = Vec::with_capacity(3);
            for _ in 0..3 {
                words.push(cursor.word("command word")?);
            }
            if capture.is_none() {
                *capture = Some(words);
            }
        }
        2 => {
            // `0x486BC0` (vtable `0x4E11E8`): `+0x10`, `+0x14`, then at tag
            // `>= 0x40F` three words (`+0x1C`, `+0x20`, `+0x18`), then the text
            // `+0xC`. Reading two gated words puts the next record's index on
            // this text's length word.
            cursor.word("command word +0x10")?;
            cursor.word("command word +0x14")?;
            if cursor.tag >= 0x40F {
                cursor.word("command word +0x1C")?;
                cursor.word("command word +0x20")?;
                cursor.word("command word +0x18")?;
            }
            cursor.text("command text +0xC")?;
        }
        3 => {
            cursor.word("command word +0x10")?;
            cursor.word("command word +0x14")?;
            if cursor.tag >= 0x40F {
                cursor.word("command word +0x18")?;
            }
            cursor.text("command text +0xC")?;
        }
        0x66 => {
            // `0x486D20`, the class of vtable `0x4E1530` the factory builds at
            // `0x4859EA`: one word `+0xC`, a text `+0x10`, three words
            // `+0x14`..`+0x1C`, then a `0x10`-byte block at `+0x20`.
            cursor.word("command 0x66 word +0xC")?;
            cursor.text("command 0x66 text +0x10")?;
            for _ in 0..3 {
                cursor.word("command 0x66 word")?;
            }
            cursor.take(0x10, "command 0x66 block +0x20")?;
        }
        0x57A => {
            // `0x4890D0`, the class of vtable `0x4E12A8` the factory builds at
            // `0x4864FF`: `+0xC`..`+0x1C`, five words, no text.
            for _ in 0..5 {
                cursor.word("command 0x57A word")?;
            }
        }
        0x65 => {
            // `0x486AF0` (`MessageTitle`): text `+0xC`, three words `+0x18`/`+0x10`/`+0x14`,
            // then the `0x10`-byte block `+0x20`.
            cursor.text("command 0x65 text +0xC")?;
            for _ in 0..3 {
                cursor.word("command 0x65 word")?;
            }
            cursor.take(0x10, "command 0x65 block +0x20")?;
        }
        0x12C => {
            // `0x4871F0`: two words, then one more (`add [edi+4], 8` then 4).
            cursor.word("command 0x12C word")?;
            cursor.word("command 0x12C word")?;
            cursor.word("command 0x12C word +0x18")?;
        }
        0x12D | 0x12F => {
            cursor.word("command word")?;
            cursor.word("command word")?;
        }
        0x12E => {
            for _ in 0..4 {
                cursor.word("command 0x12E word")?;
            }
        }
        0x130 => {
            cursor.word("command word")?;
            cursor.word("command word")?;
            if cursor.tag >= 0x45E {
                cursor.word("command 0x130 word +0x18")?;
            }
        }
        0x1F8 => {
            // `0x4876F0`, the class of vtable `0x4E1B74` the factory builds at
            // `0x485EC1`: `+0xC`, `+0x10`, `0xC` bytes at `+0x14`, then tag
            // `>= 0x4D5` the word `+0x20`.
            cursor.word("command 0x1F8 word +0xC")?;
            cursor.word("command 0x1F8 word +0x10")?;
            cursor.take(0xC, "command 0x1F8 block +0x14")?;
            if cursor.tag >= 0x4D5 {
                cursor.word("command 0x1F8 word +0x20")?;
            }
        }
        0x1F7 => {
            // The 0x24-byte command object of vtable 0x4E2140 holds three
            // `0x1F7` lists, whose elements are the `0x197` grammar.
            for _ in 0..3 {
                cursor.list(R_1F7, 0, "command 0x1F7 list")?;
            }
        }
        0x3E8 | 0x3E9 => {
            // Seven words, the seventh gated at tag >= 0x461.
            for _ in 0..6 {
                cursor.word("command 0x3E8 word")?;
            }
            if cursor.tag >= 0x461 {
                cursor.word("command 0x3E8 word +0x20")?;
            }
        }
        0x3EA => {
            // `0x488A70`: five words, an `n*4` blob (`n` = `+0x1C`), three
            // words, a `0x431`-gated run, a `0x3E8` body when `+0x44` is `1`, a
            // `0x3E9` body when the following word is set, and a `0x503` word.
            for _ in 0..4 {
                cursor.word("command 0x3EA word")?;
            }
            let length = cursor.word("command 0x3EA blob length")?;
            if length > MAX_BLOB {
                bail!(
                    "the 0x3EA blob at {:#x} declares {length} elements (limit {MAX_BLOB})",
                    cursor.at
                );
            }
            cursor.take(length as usize * 4, "command 0x3EA blob")?;
            cursor.word("command 0x3EA word +0x2C")?;
            cursor.word("command 0x3EA word +0x24")?;
            if cursor.tag >= 0x47F {
                cursor.word("command 0x3EA word +0x28")?;
            }
            cursor.word("command 0x3EA word +0x30")?;
            cursor.word("command 0x3EA word +0x40")?;
            let selector = cursor.word("command 0x3EA word +0x44")?;
            if cursor.tag >= 0x431 {
                cursor.word("command 0x3EA word +0x48")?;
                cursor.word("command 0x3EA word +0x4C")?;
                cursor.take(0x10, "command 0x3EA block +0x50")?;
            }
            if selector == 1 {
                // The nested 0x3E8 object of vtable 0x4E1578.
                for _ in 0..6 {
                    cursor.word("command 0x3EA nested 0x3E8 word")?;
                }
                if cursor.tag >= 0x461 {
                    cursor.word("command 0x3EA nested 0x3E8 word +0x20")?;
                }
            }
            let gate = cursor.word("command 0x3EA gate word")?;
            if gate != 0 {
                // The nested 0x3E9 object of vtable 0x4E2350.
                for _ in 0..6 {
                    cursor.word("command 0x3EA nested 0x3E9 word")?;
                }
                if cursor.tag >= 0x461 {
                    cursor.word("command 0x3EA nested 0x3E9 word +0x20")?;
                }
            }
            if cursor.tag >= 0x503 {
                cursor.word("command 0x3EA word +0x60")?;
            }
        }
        0x515 => {
            // `0x488F40`, the class of vtable `0x4E1A40` the factory builds at
            // `0x48646B`: `+0xC`, `+0x10`, `+0x14`, `+0x18`, `+0x20` (five
            // words), a `0x1FB` list at `+0x24`, a second at `+0x28`, then tag
            // `>= 0x418` the word `+0x2C`.
            for _ in 0..5 {
                cursor.word("command 0x515 word")?;
            }
            cursor.list(R_1FB, 0, "command 0x515 0x1FB list +0x24")?;
            cursor.list(R_1FB, 0, "command 0x515 0x1FB list +0x28")?;
            if cursor.tag >= 0x418 {
                cursor.word("command 0x515 word +0x2C")?;
            }
        }
        0xC8 => {
            // `0x487440`: four words, a `0x10`-byte block, two words.
            for _ in 0..4 {
                cursor.word("command 0xC8 word")?;
            }
            cursor.take(0x10, "command 0xC8 block")?;
            cursor.word("command 0xC8 word +0x30")?;
            cursor.word("command 0xC8 word +0x34")?;
        }
        0x1F6 => {
            // The factory's `0x1F6` case is the `0x10`-byte object of vtable
            // `0x4E19E0`; its load `0x47DDF0` reads one word.
            cursor.word("command 0x1F6 word")?;
        }
        0x644 => {
            cursor.word("command 0x644 word")?;
            cursor.take(0xC, "command 0x644 block")?;
            cursor.word("command 0x644 word")?;
            cursor.word("command 0x644 word")?;
        }
        0x44D => {
            // `0x488CE0`: six words.
            for _ in 0..6 {
                cursor.word("command 0x44D word")?;
            }
        }
        0x44E => {
            // `0x488D60`: one word, the `0x483B50` block, one word.
            cursor.word("command 0x44E word +0xC")?;
            block_483b50(cursor)?;
            cursor.word("command 0x44E word +0x3C")?;
        }
        0x44F | 0xCC => {
            // `0x482990`: four words.
            for _ in 0..4 {
                cursor.word("command word")?;
            }
        }
        0x4B0 => {
            // `0x488DA0`: one word, `0xC` bytes, one word, two words.
            cursor.word("command 0x4B0 word +0xC")?;
            cursor.take(0xC, "command 0x4B0 block +0x10")?;
            cursor.word("command 0x4B0 word +0x1C")?;
            cursor.word("command 0x4B0 word +0x20")?;
            cursor.word("command 0x4B0 word +0x24")?;
        }
        0x4B1 => {
            // `0x489020`: one word, two words, one word, two words, then tag
            // `>= 0x488` one word.
            cursor.word("command 0x4B1 word +0xC")?;
            cursor.word("command 0x4B1 word +0x10")?;
            cursor.word("command 0x4B1 word +0x14")?;
            cursor.word("command 0x4B1 word +0x18")?;
            cursor.word("command 0x4B1 word +0x20")?;
            cursor.word("command 0x4B1 word +0x24")?;
            if cursor.tag >= 0x488 {
                cursor.word("command 0x4B1 word +0x28")?;
            }
        }
        0x4B2 => {
            // `0x488E10`: three words, tag `>= 0x3F1` two words.
            for _ in 0..3 {
                cursor.word("command 0x4B2 word")?;
            }
            if cursor.tag >= 0x3F1 {
                cursor.word("command 0x4B2 word +0x18")?;
                cursor.word("command 0x4B2 word +0x1C")?;
            }
        }
        0x4B3 | 0x708 => {
            // `0x4882D0`: three words; the factory builds both cases from it.
            for _ in 0..3 {
                cursor.word("command word")?;
            }
        }
        0x514 => {
            // `0x4897B0`: five words, one word, tag `>= 0x3F7` one word.
            for _ in 0..6 {
                cursor.word("command 0x514 word")?;
            }
            if cursor.tag >= 0x3F7 {
                cursor.word("command 0x514 word +0x24")?;
            }
        }
        0x578 => {
            // `0x489860`: one word, two texts.
            cursor.word("command 0x578 word +0xC")?;
            cursor.text("command 0x578 text +0x10")?;
            cursor.text("command 0x578 text +0x14")?;
        }
        0x57B => {
            // `0x488ED0`: one count word, then `count*0x10` bytes.
            let count = cursor.word("command 0x57B count")?;
            if count > MAX_BLOB {
                bail!(
                    "the 0x57B command at {:#x} declares {count} records (limit {MAX_BLOB})",
                    cursor.at
                );
            }
            cursor.take(count as usize * 0x10, "command 0x57B block")?;
        }
        0x5DC => {
            // `0x487990`: three `0x1F8` (element) lists, then tag `>= 0x3F9` a
            // fourth.
            for _ in 0..3 {
                cursor.list(R_1F8, 0, "command 0x5DC 0x1F8 list")?;
            }
            if cursor.tag >= 0x3F9 {
                cursor.list(R_1F8, 0, "command 0x5DC 0x1F8 list +0x18")?;
            }
        }
        0x5DD => {
            // `0x489180`: ten words (`+0xC`..`+0x2C`), then the `0x9C6` list
            // (tag `>= 0x446`), a `0x9CC` list (tag `>= 0x436`), three more
            // (tag `>= 0x43F`) and two texts.
            if cursor.tag < 0x446 {
                bail!(
                    "the 0x5DD command at {:#x} is read at container tag {:#x}; below 0x446 its \
                     disabled element path is a different read this port does not model",
                    cursor.at,
                    cursor.tag
                );
            }
            for _ in 0..10 {
                cursor.word("command 0x5DD word")?;
            }
            cursor.list(R_9C6, 0, "command 0x5DD 0x9C6 list")?;
            if cursor.tag >= 0x436 {
                cursor.list(R_9CC, 0, "command 0x5DD 0x9CC list +0x40")?;
            }
            if cursor.tag >= 0x43F {
                for _ in 0..3 {
                    cursor.list(R_9CC, 0, "command 0x5DD 0x9CC list +0x48")?;
                }
            }
            cursor.text("command 0x5DD text +0x38")?;
            cursor.text("command 0x5DD text +0x3C")?;
        }
        0x5DE => {
            // `0x489430`: nine words (`+0xC`..`+0x2C`), then tag `>= 0x400`
            // one word and tag `>= 0x432` one word.
            for _ in 0..9 {
                cursor.word("command 0x5DE word")?;
            }
            if cursor.tag >= 0x400 {
                cursor.word("command 0x5DE word +0x30")?;
            }
            if cursor.tag >= 0x432 {
                cursor.word("command 0x5DE word +0x34")?;
            }
        }
        0x5DF => {
            // `0x489550`: one word, `0x38` bytes, two words, two words, one
            // text, then the `0x197`, `0x196` and `0x196` lists.
            cursor.word("command 0x5DF word +0xC")?;
            cursor.take(0x38, "command 0x5DF block +0x10")?;
            cursor.word("command 0x5DF word +0x48")?;
            cursor.word("command 0x5DF word +0x4C")?;
            cursor.word("command 0x5DF word +0x50")?;
            cursor.word("command 0x5DF word +0x54")?;
            cursor.text("command 0x5DF text +0x58")?;
            cursor.list(R_197, 0, "command 0x5DF 0x197 list")?;
            cursor.list(MAP_EVENT_CLASS, 0, "command 0x5DF 0x196 list +0x60")?;
            cursor.list(MAP_EVENT_CLASS, 0, "command 0x5DF 0x196 list +0x64")?;
        }
        0x5E0 => {
            // `0x489780`: one word, then `0x489680`'s block (at tag `>= 0x48D`
            // a `0x24`-byte run).
            cursor.word("command 0x5E0 word +0xC")?;
            if cursor.tag < 0x48D {
                bail!(
                    "the 0x5E0 command at {:#x} is read at container tag {:#x}; below 0x48D \
                     0x489680 reads a different framing",
                    cursor.at,
                    cursor.tag
                );
            }
            cursor.take(0x24, "command 0x5E0 block +0x10")?;
        }
        0x641 => {
            // `0x487A70`: three words, then `0x14` bytes.
            for _ in 0..3 {
                cursor.word("command 0x641 word")?;
            }
            cursor.take(0x14, "command 0x641 block +0x14")?;
        }
        0x642 | 0x1F4 | 0x1F9 | 0x1FA | 0xCA => {
            // `0x47DDF0`: one word.
            cursor.word("command word")?;
        }
        0x643 => {
            // `0x487AE0`: tag `>= 0x436` one word, four words, tag `>= 0x42F`
            // one word.
            if cursor.tag >= 0x436 {
                cursor.word("command 0x643 word +0xC")?;
            }
            for _ in 0..4 {
                cursor.word("command 0x643 word")?;
            }
            if cursor.tag >= 0x42F {
                cursor.word("command 0x643 word +0x20")?;
            }
        }
        0x645 => {
            // `0x487E00`: three words, then tag `>= 0x418` two `0x58` blocks,
            // then two words.
            for _ in 0..3 {
                cursor.word("command 0x645 word")?;
            }
            if cursor.tag < 0x418 {
                bail!(
                    "the 0x645 command at {:#x} is read at container tag {:#x}; below 0x418 \
                     the body is read as two `0x28` blocks and a different tail \
                     (`0x487E8A`), which this port does not model",
                    cursor.at,
                    cursor.tag
                );
            }
            cursor.take(0x58, "command 0x645 block +0x18")?;
            cursor.take(0x58, "command 0x645 block +0x70")?;
            cursor.word("command 0x645 word +0xC8")?;
            cursor.word("command 0x645 word +0xCC")?;
        }
        0x646 => {
            // `0x488180`: five words.
            for _ in 0..5 {
                cursor.word("command 0x646 word")?;
            }
        }
        0x647 => {
            // `0x4881F0`: six words.
            for _ in 0..6 {
                cursor.word("command 0x647 word")?;
            }
        }
        0x648 => {
            // `0x488270`: four words.
            for _ in 0..4 {
                cursor.word("command 0x648 word")?;
            }
        }
        0x649 => {
            // `0x488370`: four words, one nested type word, a gate word, the
            // `0x9C6` list (its high half gates `0x483F60`), and tag `>=
            // 0x4E8` `0x1C` bytes.
            for _ in 0..4 {
                cursor.word("command 0x649 word")?;
            }
            let nested = cursor.word("command 0x649 nested type +0x1C")?;
            if nested != u32::MAX {
                command(cursor, nested, &mut None)?;
            }
            let gate = cursor.word("command 0x649 gate word")?;
            cursor.list(R_9C6, 0, "command 0x649 0x9C6 list")?;
            if cursor.tag >= CONDITION_COUNT_TAG && (gate >> 16) != 0 {
                condition_block(cursor)?;
            }
            if cursor.tag < 0x4E8 {
                bail!(
                    "the 0x649 command at {:#x} is read at container tag {:#x}; below 0x4E8 its \
                     tail is `0x18`/`0` bytes instead of `0x1C`",
                    cursor.at,
                    cursor.tag
                );
            }
            cursor.take(0x1C, "command 0x649 block +0x90")?;
        }
        0x6A4 => {
            // `0x4885E0`: tag `>= 0x4E8` `0x1C` bytes, nine words, a gate
            // word, the `0x9C6` list (its high half gates `0x483F60`), two
            // words and a second `0x9C6` list.
            if cursor.tag < 0x4E8 {
                bail!(
                    "the 0x6A4 command at {:#x} is read at container tag {:#x}; below 0x4E8 it \
                     reads an `0x18`-byte split instead",
                    cursor.at,
                    cursor.tag
                );
            }
            cursor.take(0x1C, "command 0x6A4 block +0xC")?;
            for _ in 0..9 {
                cursor.word("command 0x6A4 word")?;
            }
            let gate = cursor.word("command 0x6A4 gate word")?;
            cursor.list(R_9C6, 0, "command 0x6A4 0x9C6 list +0x50")?;
            if cursor.tag >= CONDITION_COUNT_TAG && (gate >> 16) != 0 {
                condition_block(cursor)?;
            }
            cursor.word("command 0x6A4 word +0xB8")?;
            cursor.word("command 0x6A4 word +0xBC")?;
            cursor.list(R_9C6, 0, "command 0x6A4 0x9C6 list +0xC0")?;
        }
        0x6A5 => {
            // `0x4887C0`: five words, two words, two words.
            for _ in 0..9 {
                cursor.word("command 0x6A5 word")?;
            }
        }
        0x67 => {
            // `0x486DC0`: tag `>= 0x401` a `0xD5` list, then one word. Below
            // that tag the load reads nothing.
            if cursor.tag >= 0x401 {
                cursor.list(R_D5, 0, "command 0x67 0xD5 list")?;
                cursor.word("command 0x67 word +0x10")?;
            }
        }
        0x190 => {
            // `0x487030`: six words, `0x10` bytes, two words, two words, then
            // tag `>= 0x434` one word.
            for _ in 0..6 {
                cursor.word("command 0x190 word")?;
            }
            cursor.take(0x10, "command 0x190 block +0x20")?;
            for _ in 0..2 {
                cursor.word("command 0x190 word")?;
            }
            cursor.word("command 0x190 word +0x40")?;
            cursor.word("command 0x190 word +0x44")?;
            if cursor.tag >= 0x434 {
                cursor.word("command 0x190 word +0x48")?;
            }
        }
        0x192 => {
            // `0x487140`: eight words, then `0x10` bytes.
            for _ in 0..8 {
                cursor.word("command 0x192 word")?;
            }
            cursor.take(0x10, "command 0x192 block +0x30")?;
        }
        0x193 | 0x195 | 0x1FF => {
            // `0x47D3C0`: two words.
            cursor.word("command word +0x10")?;
            cursor.word("command word +0x14")?;
        }
        0x194 => {
            // `0x487280`: seven words, `0x10` bytes, then a `0x1FD` list.
            for _ in 0..7 {
                cursor.word("command 0x194 word")?;
            }
            cursor.take(0x10, "command 0x194 block +0x28")?;
            cursor.list(R_1FD, 0, "command 0x194 0x1FD list")?;
        }
        0x1F5 => {
            // `0x488870`: one word, two texts, then at tag `>= 0x49F` the
            // `0x47C2F0` block, and one more word when the `+0xC` word's high
            // half is `1`.
            let first = cursor.word("command 0x1F5 word +0xC")?;
            cursor.text("command 0x1F5 text +0x10")?;
            cursor.text("command 0x1F5 text +0x14")?;
            if cursor.tag >= 0x49F {
                block_47c2f0(cursor)?;
            }
            if (first >> 16) == 1 {
                cursor.word("command 0x1F5 word +0xD0")?;
            }
        }
        0x1FB => {
            // `0x487780`: one word (its cursor advance follows it), then tag
            // `>= 0x463` `0x1C` bytes.
            cursor.word("command 0x1FB word +0xC")?;
            if cursor.tag >= 0x463 {
                cursor.take(0x1C, "command 0x1FB block +0x10")?;
            }
        }
        0x1FC => {
            // `0x487800`: three `0x9C6` lists, one word.
            for _ in 0..3 {
                cursor.list(R_9C6, 0, "command 0x1FC 0x9C6 list")?;
            }
            cursor.word("command 0x1FC word +0x18")?;
        }
        0x1FD => {
            // `0x4878A0`: two words, one text, one word.
            cursor.word("command 0x1FD word +0xC")?;
            cursor.word("command 0x1FD word +0x10")?;
            cursor.text("command 0x1FD text +0x14")?;
            cursor.word("command 0x1FD word +0x18")?;
        }
        0x1FE => {
            // `0x487920`: six words.
            for _ in 0..6 {
                cursor.word("command 0x1FE word")?;
            }
        }
        0x3EB => {
            // `0x488E90`: two words.
            cursor.word("command 0x3EB word +0xC")?;
            cursor.word("command 0x3EB word +0x10")?;
        }
        0xC9 => {
            // `0x4873C0`: `0x14` bytes, one word; tag `>= 0x418` reads nothing
            // more.
            for _ in 0..6 {
                cursor.word("command 0xC9 word")?;
            }
        }
        0xCB => {
            // `0x4874C0`: seven words, then tag `>= 0x4E1` the selector word,
            // `0x10` bytes for selector `2`/`3`, and tag `>= 0x4ED` one more
            // word when the selector is set.
            for _ in 0..7 {
                cursor.word("command 0xCB word")?;
            }
            let mut selector = 0;
            if cursor.tag >= 0x4E1 {
                selector = cursor.word("command 0xCB selector +0x2C")?;
                if selector == 2 || selector == 3 {
                    cursor.take(0x10, "command 0xCB selector block +0x30")?;
                }
            }
            if cursor.tag >= 0x4ED && selector != 0 {
                cursor.word("command 0xCB word +0x40")?;
            }
        }
        other => bail!(
            "the 0x1F6 command at {:#x} carries type {other:#x}, whose body this port has no \
             measured end for",
            cursor.at
        ),
    }
    Ok(())
}

/// The `0x483B50` block: one flag word, then eleven words when it is zero
/// (`0x483B8C`..`0x483BDD`).
fn block_483b50(cursor: &mut Reader) -> Result<()> {
    let flag = cursor.word("0x483B50 flag")?;
    if flag == 0 {
        cursor.take(0x2C, "0x483B50 block")?;
    }
    Ok(())
}

/// The `0x47C2F0` block: fourteen words (the fourteenth is a gate word), a
/// `0x9C6` list, the gate's `0x483F60` block at tag `>= 0x4FD`, and a
/// length-prefixed blob (`0x47C3DB`..`0x47C423`).
fn block_47c2f0(cursor: &mut Reader) -> Result<()> {
    for _ in 0..13 {
        cursor.word("0x47C2F0 word")?;
    }
    let gate = cursor.word("0x47C2F0 gate word")?;
    cursor.list(R_9C6, 0, "0x47C2F0 0x9C6 list")?;
    if cursor.tag >= CONDITION_COUNT_TAG && (gate >> 16) != 0 {
        condition_block(cursor)?;
    }
    let length = cursor.word("0x47C2F0 blob length")?;
    if length > MAX_BLOB {
        bail!(
            "the 0x47C2F0 blob at {:#x} declares {length} bytes (limit {MAX_BLOB})",
            cursor.at
        );
    }
    cursor.take(length as usize, "0x47C2F0 blob")?;
    Ok(())
}

/// The `0x48A800` condition object: one flags word, then only the bits set read
/// anything (`0x48A81B..0x48AEAC`, bit order ascending).
fn condition(cursor: &mut Reader, depth: usize) -> Result<PageCondition> {
    let at = cursor.at;
    let flags = cursor.word("condition flags")?;
    if cursor.tag < CONDITION_TAG {
        bail!(
            "the condition object at {at:#x} is read at container tag {:#x}; below \
             {CONDITION_TAG:#x} 0x48B1D0 reads a different framing that this port does not model",
            cursor.tag
        );
    }
    let mut parsed = PageCondition {
        flags,
        ..PageCondition::default()
    };
    if flags & 0x1 != 0 {
        parsed.self_switch_enabled = cursor.word("condition bit-1 word")?;
        parsed.self_switch_mode = cursor.word("condition bit-1 word")?;
        parsed.self_switch_ids = cursor.list_9c6_words("condition bit-1 0x9C6 list")?;
    }
    if flags & 0x2 != 0 {
        parsed.global_switches = cursor.list_1f7_pairs("condition bit-2 global 0x1F7 list")?;
        parsed.local_switches = cursor.list_1f7_pairs("condition bit-2 local 0x1F7 list")?;
        parsed.rest_switches = cursor.list_1f7_pairs("condition bit-2 rest 0x1F7 list")?;
    }
    if flags & 0x4 != 0 && cursor.tag >= 0x4CE {
        cursor.list(R_1FE, depth + 1, "condition bit-4 0x1FE list")?;
    }
    if flags & 0x8 != 0 {
        cursor.word("condition bit-8 word")?;
        cursor.word("condition bit-8 word")?;
    }
    if flags & 0x10 != 0 {
        cursor.take(0x14, "condition bit-0x10 block")?;
    }
    if flags & 0x20 != 0 {
        cursor.take(0x14, "condition bit-0x20 block")?;
    }
    if flags & 0x40 != 0 {
        cursor.take(0xC, "condition bit-0x40 block")?;
    }
    if flags & 0x80 != 0 {
        cursor.list(R_1F9, depth + 1, "condition bit-0x80 0x1F9 list")?;
    }
    if flags & 0x100 != 0 {
        cursor.list(R_1FA, depth + 1, "condition bit-0x100 0x1FA list")?;
    }
    if flags & 0x200 != 0 {
        cursor.take(0x14, "condition bit-0x200 block")?;
        cursor.list(R_1FC, depth + 1, "condition bit-0x200 0x1FC list")?;
        cursor.list(R_1FC, depth + 1, "condition bit-0x200 0x1FC list")?;
        if cursor.tag >= 0x442 {
            condition_pair(cursor)?;
        }
    }
    if flags & 0x400 != 0 {
        cursor.take(0xC, "condition bit-0x400 block")?;
        cursor.list(R_9C6, depth + 1, "condition bit-0x400 0x9C6 list")?;
        cursor.word("condition bit-0x400 word")?;
        cursor.word("condition bit-0x400 word")?;
        cursor.list(R_9C6, depth + 1, "condition bit-0x400 0x9C6 list")?;
        condition_pair(cursor)?;
        if cursor.tag >= 0x4FE {
            cursor.word("condition bit-0x400 word +0x??")?;
        }
    }
    if flags & 0x800 != 0 {
        cursor.take(0x14, "condition bit-0x800 block")?;
        cursor.list(R_9C6, depth + 1, "condition bit-0x800 0x9C6 list")?;
        if cursor.tag >= 0x487 {
            condition_pair(cursor)?;
        }
    }
    if flags & 0x1000 != 0 {
        cursor.take(0x10, "condition bit-0x1000 block")?;
    }
    if flags & 0x2000 != 0 {
        cursor.take(0x4C, "condition bit-0x2000 block")?;
    }
    if flags & 0x4000 != 0 {
        cursor.take(0xC, "condition bit-0x4000 block")?;
    }
    if flags & 0x8000 != 0 {
        cursor.word("condition bit-0x8000 word")?;
        cursor.word("condition bit-0x8000 word")?;
    }
    if flags & 0x10000 != 0 {
        cursor.word("condition bit-0x10000 word")?;
        cursor.word("condition bit-0x10000 word")?;
    }
    if flags & 0x20000 != 0 {
        cursor.word("condition bit-0x20000 word")?;
        cursor.list(R_9C6, depth + 1, "condition bit-0x20000 0x9C6 list")?;
    }
    if flags & 0x40000 != 0 {
        cursor.word("condition bit-0x40000 word")?;
        cursor.text("condition bit-0x40000 text")?;
    }
    if flags & 0x80000 != 0 {
        cursor.word("condition bit-0x80000 word")?;
        cursor.word("condition bit-0x80000 word")?;
        cursor.list(R_9C6, depth + 1, "condition bit-0x80000 0x9C6 list")?;
    }
    if flags & 0x100000 != 0 {
        cursor.take(0x10, "condition bit-0x100000 block")?;
        condition_pair(cursor)?;
    }
    Ok(parsed)
}

/// `0x483F60`: `0x30` bytes at tag `>= 0x418`, `0x30` more through `0x4747C0` at
/// tag `>= 0x4F9`, then one word at tag `>= 0x41B`.
fn condition_block(cursor: &mut Reader) -> Result<()> {
    if cursor.tag >= 0x418 {
        cursor.take(0x30, "0x483F60 block")?;
    }
    if cursor.tag >= 0x4F9 {
        cursor.take(0x30, "0x483F60 second block")?;
    }
    if cursor.tag >= 0x41B {
        cursor.word("0x483F60 word")?;
    }
    Ok(())
}

/// `0x484050`: one word (its low `u16` is a count, its high half gates
/// `0x483F60` at tag `>= 0x4FD`), then a `0x9C6` list.
fn condition_pair(cursor: &mut Reader) -> Result<()> {
    let word = cursor.word("0x484050 word")?;
    cursor.list(R_9C6, 0, "0x484050 0x9C6 list")?;
    if cursor.tag >= 0x4FD && (word >> 16) != 0 {
        condition_block(cursor)?;
    }
    Ok(())
}

/// The byte extent of one tagged command record's class body.
///
/// `offset` is the first byte the command class's `load` reads, i.e. just past
/// the record's list index; the walk is the same [`command`] arm the map
/// reader uses for a `0x1F6` record, so a command's end is priced exactly where
/// the container prices it. The event layer reads its typed classes itself and
/// uses this for the classes whose field order its own table does not carry,
/// so every record of a page is priced by one measured grammar.
pub fn command_extent(
    section: &[u8],
    offset: usize,
    type_id: u32,
    tag: u32,
) -> Result<usize> {
    let mut cursor = Reader {
        bytes: section,
        at: offset,
        tag,
    };
    command(&mut cursor, type_id, &mut None)?;
    Ok(cursor.at)
}

/// A byte cursor over the section, carrying the container tag.
///
/// Every read names itself, so a corrupt stream fails at a named field and
/// offset instead of reading past the section.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    tag: u32,
}

impl Reader<'_> {
    /// The `u32` at the cursor, and two bytes past it.
    fn word(&mut self, what: &str) -> Result<u32> {
        let at = self.at;
        let slice = self.bytes.get(at..at + 4).with_context(|| {
            format!("srpgstudio map: the section ends before {what} at {at:#x}")
        })?;
        self.at = at + 4;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    /// The `u16` at the cursor, and two bytes past it (`0x475AAF`).
    fn half(&mut self, what: &str) -> Result<u16> {
        let at = self.at;
        let slice = self.bytes.get(at..at + 2).with_context(|| {
            format!("srpgstudio map: the section ends before {what} at {at:#x}")
        })?;
        self.at = at + 2;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    /// The `u8` at the cursor, and one byte past it (`0x480F90`'s `+0x14`
    /// pair).
    fn byte(&mut self, what: &str) -> Result<u8> {
        let at = self.at;
        let byte = *self.bytes.get(at).with_context(|| {
            format!("srpgstudio map: the section ends before {what} at {at:#x}")
        })?;
        self.at = at + 1;
        Ok(byte)
    }

    /// `length` bytes the loader copies without interpreting (`0x49F770`).
    fn take(&mut self, length: usize, what: &str) -> Result<()> {
        let at = self.at;
        self.at = at
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .with_context(|| {
                format!(
                    "srpgstudio map: {what} at {at:#x} needs {length} bytes, past the {}-byte \
                     section",
                    self.bytes.len()
                )
            })?;
        Ok(())
    }

    /// `count` words the loader copies without interpreting.
    fn words(&mut self, count: usize, what: &str) -> Result<Vec<u32>> {
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(self.word(what)?);
        }
        Ok(values)
    }

    /// One list at the cursor: its count, then its records (`0x48F120`).
    fn list(&mut self, class: u32, depth: usize, what: &str) -> Result<u32> {
        list(self, class, depth, what)
    }

    fn list_9c6_words(&mut self, what: &str) -> Result<Vec<u32>> {
        let at = self.at;
        let count = self.word(what)?;
        if count > MAX_RECORDS {
            bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
        }
        let mut out = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let _index = self.word("0x9C6 index")?;
            out.push(self.word("0x9C6 word")?);
        }
        Ok(out)
    }

    fn list_1f7_pairs(&mut self, what: &str) -> Result<Vec<(u32, u32)>> {
        let at = self.at;
        let count = self.word(what)?;
        if count > MAX_RECORDS {
            bail!("the {what} at {at:#x} declares {count} records (limit {MAX_RECORDS})");
        }
        let mut out = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let _index = self.word("0x1F7 index")?;
            let id = self.word("0x1F7 switch id")?;
            let expected = self.word("0x1F7 expected state")?;
            out.push((id, expected));
        }
        Ok(out)
    }

    /// One class-`0` list whose elements are kept: the count, then each record's
    /// index and `0x475940` body (`0x48F120`).
    fn place_list(&mut self, depth: usize, what: &str) -> Result<Vec<PlaceUnit>> {
        let at = self.at;
        let count = self.word(what)?;
        if count > MAX_RECORDS {
            bail!(
                "the {what} at {at:#x} declares {count} class-0 records (limit {MAX_RECORDS})"
            );
        }
        // A class-0 list's smallest record is `MIN_PLACE_RECORD` bytes, so a
        // count the remaining bytes cannot hold is refused before any
        // allocation. This is the guard the structural class-list scan needs:
        // it probes this walk at every second byte of the section, and a random
        // word must not become a multi-megabyte reservation.
        let needed = (count as usize).saturating_mul(MIN_PLACE_RECORD);
        let remaining = self.bytes.len().saturating_sub(self.at);
        if needed > remaining {
            bail!(
                "the {what} at {at:#x} declares {count} class-0 records, which need at least \
                 {needed} bytes; {remaining} remain"
            );
        }
        let mut units = Vec::with_capacity(count as usize);
        for ordinal in 0..count {
            let index = self.word("list record index").with_context(|| {
                format!("the {what} at {at:#x} record {} of {count}", ordinal + 1)
            })?;
            units.push(place(self, depth, index).with_context(|| {
                format!(
                    "the {what} at {at:#x} record {} of {count} (index {index})",
                    ordinal + 1
                )
            })?);
        }
        Ok(units)
    }

    /// One text: `u32` byte length, then that many UTF-16LE bytes (`0x48EFD0`).
    fn text(&mut self, what: &str) -> Result<String> {
        let at = self.at;
        let length = self.word(what)?;
        if length > MAX_TEXT_BYTES {
            bail!(
                "srpgstudio map: {what} at {at:#x} declares {length} bytes (limit {MAX_TEXT_BYTES})"
            );
        }
        if length % 2 != 0 {
            bail!("srpgstudio map: {what} at {at:#x} declares an odd byte length {length}");
        }
        let start = self.at;
        self.take(length as usize, what)?;
        let slice = &self.bytes[start..self.at];
        let mut units = Vec::with_capacity(slice.len() / 2);
        for pair in slice.chunks_exact(2) {
            units.push(u16::from_le_bytes([pair[0], pair[1]]));
        }
        Ok(String::from_utf16_lossy(&units))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::KEY_LEN;

    const MATERIAL: [u8; KEY_LEN] = [0x5A; KEY_LEN];

    /// A section whose hand-off cursor (`0x14`) carries `body`.
    fn section(body: &[u8]) -> DataSection {
        let mut bytes = MATERIAL.to_vec();
        bytes.extend_from_slice(&0xEEu32.to_le_bytes());
        bytes.extend_from_slice(body);
        DataSection::open(bytes, &MATERIAL).expect("the fixture key copy matches")
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_le_bytes()).collect()
    }

    fn push_text(body: &mut Vec<u8>, text: &str) {
        // The length is the byte count of the UTF-16LE body (`0x48EFD0`), not
        // the UTF-8 length of the literal.
        let units: Vec<u16> = text.encode_utf16().collect();
        body.extend_from_slice(&((units.len() * 2) as u32).to_le_bytes());
        for unit in units {
            body.extend_from_slice(&unit.to_le_bytes());
        }
    }

    /// The class-`0` placement record's prefix, in the loader's field groups.
    ///
    /// `name` lands at `+0x40` and `script` at `+0x134`; the `u16` at `+0xE8`
    /// puts every later field off the four-byte grid, which is the arrangement
    /// the retail copy measures (`0xC0A`, `0xC1C`, `0xC96`, `0xCC6`).
    fn place_prefix(name: &str, script: &str, tail: &[u8]) -> Vec<u8> {
        place_prefix_values(name, "", [0; 4], [0; 10], script, tail)
    }

    /// The same prefix with the cells the `IScriptUnit` getters read.
    ///
    /// `words4` is the `+0x48`/`+0x4C`/`+0x50`/`+0x54` group and `block` the ten
    /// words `0x475B79..0x475C31` stores: hp, exp, wait, invisible, immortal,
    /// injury, action stop, sortie state, alive state, class-up count.
    fn place_prefix_values(
        name: &str,
        description: &str,
        words4: [u32; 4],
        block: [u32; 10],
        script: &str,
        tail: &[u8],
    ) -> Vec<u8> {
        let mut body = words(&words4); // +0x48, +0x4C, +0x50, +0x54
        body.extend_from_slice(&[0u8; PLACE_BLOCK]); // +0x58
        body.extend_from_slice(&[0u8; 0x28]); // +0x10C
        body.extend_from_slice(&words(&[0, 1])); // +0x104, +0x108
        body.extend_from_slice(&words(&[0, 0, 0, 0])); // +0xA8, +0xAC, +0xDC, +0xE4
        body.extend_from_slice(&[0xFF, 0xFF]); // +0xE8: the u16
        body.extend_from_slice(&words(&[0])); // +0xEC
        body.extend_from_slice(&words(&[0, 0, 0, 0, 0, 0])); // +0xE0..+0x100
        body.extend_from_slice(&words(&[0, 0])); // +0x38, +0x3C
        push_text(&mut body, name); // +0x40
        push_text(&mut body, description); // +0x44
        body.extend_from_slice(&words(&block)); // the ten words +0x168..+0x190
        body.extend_from_slice(&[0u8; 0x2C]); // 0x483A10
        body.extend_from_slice(&words(&[0])); // 0x483B50 flag: zero
        body.extend_from_slice(&[0u8; 0x2C]); // its eleven words
        push_text(&mut body, script); // +0x134
        body.extend_from_slice(tail);
        body
    }

    /// The placement record's own lists after the script: `0x9C6`, `0xD3`,
    /// `0x9CC`, `0x9C6`, `0x9D2`, `0xD8`, the three `0x9CC`, the `0x198` word
    /// with its `0x19C` text, the `0x1A4` word, the `0x1F4` list, then the
    /// `0x194` and `0x9C6` lists.
    fn place_tail(events: &[u8]) -> Vec<u8> {
        let mut body = words(&[0; 9]);
        body.extend_from_slice(&words(&[0])); // +0x198
        push_text(&mut body, ""); // +0x19C
        body.extend_from_slice(&words(&[0])); // +0x1A4
        // The `0x1F4` list: its count, then the events.
        let count = (!events.is_empty()) as u32;
        body.extend_from_slice(&count.to_le_bytes());
        body.extend_from_slice(events);
        body.extend_from_slice(&words(&[0])); // the 0x194 list
        body.extend_from_slice(&words(&[0])); // the last 0x9C6 list
        body
    }

    /// One `0x1F4` event of type `4` (no body): one empty page with one command
    /// of type `0x579` (`0x486B80`: three words), an empty text, name and
    /// description.
    fn one_event() -> Vec<u8> {
        let mut body = words(&[0, 4, 1]); // index, type, +0x5C
        body.extend_from_slice(&words(&[0, 0])); // +0x50, +0x54
        body.extend_from_slice(&words(&[1])); // the 0x1F5 page list count
        body.extend_from_slice(&words(&[0, 0])); // page index, condition word
        body.extend_from_slice(&words(&[1])); // the 0x1F6 command list count
        body.extend_from_slice(&words(&[0, 0x579, 1])); // index, type, +0x10
        body.extend_from_slice(&words(&[0, 0])); // +0x14, the object's +8
        body.extend_from_slice(&words(&[0, 0, 0])); // the 0x579 body
        push_text(&mut body, ""); // +0x58
        body.extend_from_slice(&words(&[0, 0x20000])); // +0x10, +0x14
        push_text(&mut body, "event_new");
        push_text(&mut body, "");
        body
    }

    /// One `0x1F4` event whose page carries one command of type `0x1F7`.
    ///
    /// The command object (`0x487660`, vtable `0x4E2140`) reads three `0x1F7`
    /// lists; their elements are the two-word `0x197` grammar (`0x47D3C0`,
    /// vtable `0x4E1560`), not three more command objects.
    fn event_1f7() -> Vec<u8> {
        let mut body = words(&[0, 4, 1]); // index, type, +0x5C
        body.extend_from_slice(&words(&[0, 0])); // +0x50, +0x54
        body.extend_from_slice(&words(&[1])); // the 0x1F5 page list count
        body.extend_from_slice(&words(&[0, 0])); // page index, condition word
        body.extend_from_slice(&words(&[1])); // the 0x1F6 command list count
        body.extend_from_slice(&words(&[0, 0x1F7, 0])); // index, type, +0x10
        body.extend_from_slice(&words(&[0, 0])); // +0x14, the object's +8
        // The three lists: one element (index `0`, the two words the retail copy
        // carries at `0x32AE`/`0x32B2`), then two empty lists.
        body.extend_from_slice(&words(&[1, 0, 30, 0]));
        body.extend_from_slice(&words(&[0, 0]));
        push_text(&mut body, ""); // +0x58
        body.extend_from_slice(&words(&[0, 0x20000])); // +0x10, +0x14
        push_text(&mut body, "event_new");
        push_text(&mut body, "");
        body
    }

    /// One map record with `2x3` cells and the given sub-list counts. A non-zero
    /// class-`0` count appends one placement record carrying `events`.
    fn one_record(name: &str, sub_lists: [u32; 6], events: &[u8]) -> Vec<u8> {
        one_record_with(name, sub_lists, || {
            place_prefix("unit_type_a", "{ }", &place_tail(events))
        })
    }

    /// The same record with a caller-chosen class-`0` unit body, so a test can
    /// pin the cells the unit getters read.
    fn one_record_with(
        name: &str,
        sub_lists: [u32; 6],
        unit: impl Fn() -> Vec<u8>,
    ) -> Vec<u8> {
        one_record_with_tail(name, sub_lists, unit, &[])
    }

    /// The same record with one class-`0x1F4` element in the tail's opening
    /// list (`+0x244`, the fourth of the six lists).
    fn one_record_with_tail(
        name: &str,
        sub_lists: [u32; 6],
        unit: impl Fn() -> Vec<u8>,
        opening: &[u8],
    ) -> Vec<u8> {
        let mut body = words(&[1, 149, 2, 3, 5]); // count, index, width, height, sortie positions
        body.extend_from_slice(&[0u8; 5 * 8]); // +0x30
        body.extend_from_slice(&[0u8; 16]); // +0x2C, +0x1E0, +0x1C0, +0x1C4
        body.extend_from_slice(&words(&[0])); // +0x1C8
        body.extend_from_slice(&words(&[0, u32::MAX])); // +0x1CC, +0x1D0
        body.extend_from_slice(&words(&[0, 0])); // +0x1D8, +0x1DC
        body.extend_from_slice(&[0u8; TRANSFORM_BYTES]); // +0x1E8
        body.extend_from_slice(&[0u8; 2 * (2 * 3 * 4)]); // the two cell arrays
        push_text(&mut body, "tile_text_probe"); // +0x28C
        push_text(&mut body, ""); // +0x290
        body.extend_from_slice(&words(&[0, 0x20000])); // +0x10, +0x14
        push_text(&mut body, name);
        push_text(&mut body, "");
        // Each sub-list is one `0x48F120` call: its count, then its records.
        // Every record starts with its `u32` list index (`0x48F191`), whichever
        // class's load follows.
        for (slot, count) in sub_lists.iter().enumerate() {
            body.extend_from_slice(&count.to_le_bytes());
            for _ in 0..*count {
                body.extend_from_slice(&words(&[0]));
                match slot {
                    // `0x47DD70`: one text.
                    0 | 1 => push_text(&mut body, ""),
                    // `0x482690`: two words, two texts, one word.
                    2 => {
                        body.extend_from_slice(&words(&[0, 0]));
                        push_text(&mut body, "switch_new");
                        push_text(&mut body, "");
                        body.extend_from_slice(&words(&[2]));
                    }
                    // `0x475940`: the placement record.
                    _ => body.extend_from_slice(&unit()),
                }
            }
        }
        // The tail: three class-0 lists, six event lists, `0x192`, one class-0
        // list, the inline word, `0x191`, `0x4834B0`, `0x195`, `0x197`, `0xD6`,
        // the count word and the last `0x9C6` list — all empty, except the
        // opening list when the caller supplies one element.
        body.extend_from_slice(&words(&[0; 3]));
        for slot in 0..6 {
            body.extend_from_slice(&words(&[u32::from(slot == 3 && !opening.is_empty())]));
            if slot == 3 {
                body.extend_from_slice(opening);
            }
        }
        body.extend_from_slice(&words(&[0, 0, 0, 0])); // 0x192, class-0, inline word, 0x191
        body.extend_from_slice(&[0u8; TAIL_BLOCK]);
        body.extend_from_slice(&words(&[0; 4])); // 0x195, 0x197, 0xD6, count word
        body.extend_from_slice(&words(&[0])); // the last 0x9C6 list
        body
    }

    /// The leading word is `238` and the cursor follows it: the map list's count
    /// sits at `0x14`, the sample the retail copy measured.
    #[test]
    fn the_map_list_starts_at_the_handoff_cursor() {
        let section = section(&7u32.to_le_bytes());
        assert_eq!(section.lead(), 0xEE);
        assert_eq!(section.cursor(), 0x14);
    }

    /// A record with no placement records walks complete: the header, the six
    /// sub-lists and the tail are enough, and the record is counted.
    #[test]
    fn a_list_without_placement_records_walks_complete() {
        let section = section(&one_record("map_new", [1, 0, 1, 0, 0, 0], &[]));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert_eq!(list.at, 0x14);
        assert_eq!(list.count, 1);
        assert!(list.complete(), "{:?}", list.stop);
        let record = &list.records[0];
        assert_eq!(record.index, 149);
        assert_eq!((record.width, record.height), (2, 3));
        assert_eq!(record.tile_text, "tile_text_probe");
        assert_eq!(record.name, "map_new");
        assert_eq!(record.sub_lists, [1, 0, 1, 0, 0, 0]);
    }

    /// The placement record walks: its `0x40` text and its `0x134` script land
    /// where the retail copy measures them, so the `u16` at `+0xE8` is priced.
    #[test]
    fn a_placement_record_walks_through_its_prefix() {
        let section = section(&one_record("map", [0, 0, 0, 1, 0, 0], &[]));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.complete(), "{:?}", list.stop);
        assert_eq!(list.records.len(), 1);
        assert_eq!(list.records[0].sub_lists, [0, 0, 0, 1, 0, 0]);
    }

    /// The class-`0` element's cells reach [`PlaceUnit`] in the loader's own
    /// order, so the unit getters answer the record and not a guess.
    ///
    /// `+0x48`/`+0x4C` are `getMapX`/`getMapY` (`0x42BE70`/`0x42BED0`), `+0x50`
    /// is `getLv` (`0x42BD90`), and the ten-word block is
    /// `0x475B79..0x475C31`'s order: hp, exp, wait, invisible, immortal, injury,
    /// action stop, sortie state, alive state, class-up count.
    #[test]
    fn a_placement_record_keeps_the_cells_the_unit_getters_read() {
        let unit = || {
            place_prefix_values(
                "unit_name_probe",
                "test_desc",
                [10, 9, 1, 0],
                [21, 22, 0, 1, 1, 0, 1, 0, 0, 3],
                "{ }",
                &place_tail(&[]),
            )
        };
        let section = section(&one_record_with("map", [0, 0, 0, 1, 1, 0], unit));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.complete(), "{:?}", list.stop);
        let record = &list.records[0];
        assert_eq!(record.sub_lists, [0, 0, 0, 1, 1, 0]);
        let enemy = record
            .script_list_units("getEnemyList")
            .expect("the enemy list keeps its elements");
        assert_eq!(enemy.len(), 1);
        let unit = &enemy[0];
        assert_eq!(unit.name, "unit_name_probe");
        assert_eq!(unit.description, "test_desc");
        assert_eq!((unit.map_x, unit.map_y), (10, 9));
        assert_eq!(unit.level, 1);
        assert_eq!(unit.word_54, 0);
        assert_eq!(unit.hp, 21);
        assert_eq!(unit.exp, 22);
        assert_eq!((unit.wait, unit.invisible, unit.immortal), (0, 1, 1));
        assert_eq!((unit.injury, unit.action_stop), (0, 1));
        assert_eq!((unit.sortie_state, unit.alive_state), (0, 0));
        assert_eq!(unit.class_up_count, 3);
        // The ally list holds one element of its own, and the guest list none.
        assert_eq!(
            record
                .script_list_units("getAllyList")
                .expect("the ally list")
                .len(),
            1
        );
        assert_eq!(
            record
                .script_list_units("getGuestList")
                .expect("the guest list")
                .len(),
            0
        );
        // An event list keeps no elements: its class-`0x1F4` bodies are priced
        // and discarded, so a caller cannot walk a fabricated event.
        assert!(record.script_list_units("getPlaceEventList").is_none());
    }

    /// An event's page and its command walk: the `0x1F4` type-4 body is absent,
    /// the `0x1F5` page reads one command, and `0x579` is three words.
    #[test]
    fn an_event_and_its_command_walk() {
        let section = section(&one_record("map", [0, 0, 0, 1, 0, 0], &one_event()));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.complete(), "{:?}", list.stop);
        assert_eq!(list.records.len(), 1);
    }

    /// The opening list (`+0x244`) keeps its element cell by cell: the id
    /// `+8`, the type `+0x20`, the enable word `+0x5C`, the recollection pair
    /// `+0x50`/`+0x54` and the one condition-free page with the `0x579`
    /// command type — the cells the `IScriptEvent` wrapper (vtable `0x4DD930`)
    /// reads on the battle-setup path.
    #[test]
    fn the_opening_list_keeps_the_element_the_battle_setup_reads() {
        let section = section(&one_record_with_tail(
            "map",
            [0, 0, 0, 1, 0, 0],
            || place_prefix("unit_type_a", "{ }", &place_tail(&[])),
            &one_event(),
        ));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.complete(), "{:?}", list.stop);
        let record = &list.records[0];
        assert_eq!(record.tail_events[3], 1);
        let events = record
            .script_list_events("getOpeningEventList")
            .expect("the opening list keeps its element");
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.id, 0);
        assert_eq!(event.kind, 4);
        assert_eq!(event.enabled, 1);
        assert_eq!((event.recollection_gate, event.recollection_id), (0, 0));
        assert_eq!(event.pages.len(), 1);
        assert_eq!((event.pages[0].index, event.pages[0].condition), (0, 0));
        assert_eq!(event.pages[0].commands.len(), 1);
        let command = &event.pages[0].commands[0];
        assert_eq!((command.index, command.type_id), (0, 0x579));
        // The `0x486B80` body's three words are kept: the cells the
        // `VICTORYMAP` driver arm stores.
        assert_eq!(command.words.as_deref(), Some(&[0, 0, 0][..]));
        // The other five lists keep their elements too (empty here); unknown names return None.
        assert_eq!(record.script_list_events("getPlaceEventList"), Some(&[][..]));
        assert!(record.script_list_events("getUnknownEventList").is_none());
    }

    /// An unpriced event type stops the walk by name.
    #[test]
    fn an_unpriced_event_type_stops_by_name() {
        // Type `0xC8` is not in `0x489A20`'s arms.
        let mut event = words(&[0, 0xC8, 1]); // index, type, +0x5C
        event.extend_from_slice(&words(&[0, 0, 0, 0, 0, 0, 0]));
        let section = section(&one_record("map", [0, 0, 0, 1, 0, 0], &event));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        let text = list.stop.expect("0xC8 is not priced");
        assert!(text.contains("0x1F4"), "{text}");
        assert!(text.contains("0xc8"), "{text}");
        assert!(list.records.is_empty(), "the record did not finish");
    }

    /// The `0x1F7` command walks: its three lists hold the two-word `0x1F7`
    /// *element*, so the record finishes. Reading the element as the command
    /// object recurses into three more lists per element and cannot finish.
    #[test]
    fn a_0x1f7_command_reads_two_word_elements() {
        let section = section(&one_record("map", [0, 0, 0, 1, 0, 0], &event_1f7()));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.complete(), "{:?}", list.stop);
        assert_eq!(list.records.len(), 1);
    }

    /// An unpriced command type stops the walk by name.
    #[test]
    fn an_unpriced_command_type_stops_by_name() {
        let mut event = one_event();
        // The command type word sits after the record index, the event's type
        // and `+0x5C`, `+0x50`/`+0x54`, the page list count, the page's index and
        // condition, and the command list count and index.
        let at = 4 + 4 + 4 + 8 + 4 + 4 + 4 + 4 + 4;
        event[at..at + 4].copy_from_slice(&0x2710u32.to_le_bytes());
        let section = section(&one_record("map", [0, 0, 0, 1, 0, 0], &event));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        let text = list.stop.expect("0x2710 is not a command body");
        assert!(text.contains("command"), "{text}");
        assert!(text.contains("0x2710"), "{text}");
    }

    /// A class the tables do not name is refused with its number. The map walk's
    /// own classes are fixed by `SUB_LIST_CLASSES`, so the dispatch is exercised
    /// directly.
    #[test]
    fn an_unpriced_record_class_stops_by_name() {
        let body = 0x2710u32.to_le_bytes();
        let section = section(&body);
        let mut cursor = Reader {
            bytes: section.bytes(),
            at: section.cursor(),
            tag: 0x524,
        };
        let error = class(&mut cursor, 0x2710, 0, 0).expect_err("0x2710 is not priced");
        let text = format!("{error:#}");
        assert!(text.contains("0x2710"), "{text}");
    }

    /// A truncated section fails by name instead of reading past its end.
    #[test]
    fn a_short_section_fails_by_name() {
        let section = section(&1u32.to_le_bytes());
        let list = decode(&section, 0x524).expect("the count is measured");
        let text = list.stop.expect("the record is truncated");
        assert!(text.contains("before record index"), "{text}");
        assert!(text.contains("section ends"), "{text}");
    }

    /// A sortie-position count the fixed field cannot hold is refused, not
    /// truncated.
    #[test]
    fn an_oversized_sortie_count_fails_by_name() {
        let mut body = one_record("map", [0; 6], &[]);
        body[16..20].copy_from_slice(&(MAX_REGIONS + 1).to_le_bytes()); // the +0x28 count
        let section = section(&body);
        let list = decode(&section, 0x524).expect("the count is measured");
        let text = list.stop.expect("a count past the fixed field is refused");
        assert!(text.contains("sortie positions"), "{text}");
        assert!(text.contains(&format!("at most {MAX_REGIONS} fit")), "{text}");
    }

    /// A container tag below the editor gate is refused by name.
    #[test]
    fn an_editor_tag_is_refused_by_name() {
        let section = section(&one_record("map", [0; 6], &[]));
        let list = decode(&section, 0x400).expect("the count is measured");
        let text = list.stop.expect("the editor block is not modelled");
        assert!(text.contains("0x47DA60"), "{text}");
    }

    /// An odd text length is refused rather than decoded as garbage.
    #[test]
    fn an_odd_text_length_fails_by_name() {
        let mut body = one_record("map", [0; 6], &[]);
        // The tile text `+0x28C` sits right after the two cell arrays.
        let at = 4 + 4 + 12 + 40 + 16 + 4 + 8 + 8 + TRANSFORM_BYTES + 2 * (2 * 3 * 4);
        body[at..at + 4].copy_from_slice(&3u32.to_le_bytes());
        let section = section(&body);
        let list = decode(&section, 0x524).expect("the count is measured");
        let text = list.stop.expect("3 bytes is an odd text");
        assert!(text.contains("odd byte length"), "{text}");
    }

    /// The two condition lists, the switch table, the reinforcement pages and
    /// the tail class records keep the cells their getters read.
    #[test]
    fn the_condition_switch_and_tail_lists_keep_their_cells() {
        let mut conditions = words(&[2, 0]);
        push_text(&mut conditions, "勝利条件");
        conditions.extend_from_slice(&words(&[1]));
        push_text(&mut conditions, "敗北条件");
        let ds = section(&conditions);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let texts = text_list(&mut cursor, "test conditions").expect("the two texts walk");
        assert_eq!(texts, ["勝利条件", "敗北条件"]);

        let mut switches = words(&[1, 7, 0x10, 0x20]);
        push_text(&mut switches, "スイッチ");
        push_text(&mut switches, "説明");
        switches.extend_from_slice(&words(&[1]));
        let ds = section(&switches);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let table = switch_list(&mut cursor, "test switches").expect("the switch walks");
        assert_eq!(table.len(), 1);
        assert_eq!(table[0].index, 7);
        assert_eq!(table[0].icon, (0x10, 0x20));
        assert_eq!(table[0].name, "スイッチ");
        assert_eq!(table[0].description, "説明");
        assert_eq!(table[0].on, 1);

        // count 1, index 0, x 3, y 4; one page: index 0, source 5, direction
        // 1, start 2, end 3, turn 4, force 0, relative 0, gate 0.
        let reinforcements = words(&[1, 0, 3, 4, 1, 0, 5, 1, 2, 3, 4, 0, 0, 0]);
        let ds = section(&reinforcements);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let positions =
            reinforcement_list(&mut cursor, 0, "test reinforcements").expect("the position walks");
        assert_eq!(positions.len(), 1);
        assert_eq!((positions[0].x, positions[0].y), (3, 4));
        let page = &positions[0].pages[0];
        assert_eq!(page.source_unit_id, 5);
        assert_eq!(
            (
                page.direction,
                page.start_turn,
                page.end_turn,
                page.turn_type
            ),
            (1, 2, 3, 4)
        );
        assert_eq!((page.force, page.relative_turn, page.condition), (0, 0, 0));

        let sorties = words(&[1, 0, 9, 2]);
        let ds = section(&sorties);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let sorties = force_sortie_list(&mut cursor, "test sorties").expect("the sortie walks");
        assert_eq!((sorties[0].unit_id, sorties[0].number), (9, 2));

        // count 1, index 0, layout 0x33, then the empty 0x195 command list.
        let shops = words(&[1, 0, 0x33, 0]);
        let ds = section(&shops);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let shops = shop_list(&mut cursor, 0, "test shops").expect("the shop walks");
        assert_eq!((shops[0].index, shops[0].layout_id), (0, 0x33));
        assert_eq!(shops[0].command_count, 0);

        let aggregation = words(&[1, 0, 0x9C6]);
        let ds = section(&aggregation);
        let mut cursor = Reader {
            bytes: ds.bytes(),
            at: ds.cursor(),
            tag: 0x524,
        };
        let ids = sortie_aggregation_list(&mut cursor, "test aggregation")
            .expect("the aggregation walks");
        assert_eq!(ids, [0x9C6]);
    }

    /// A class-`0x385` record keeps the byte pair and the list index the
    /// project map-colour table matches.
    #[test]
    fn the_color_table_keeps_the_index_and_colour_byte() {
        let mut colors = words(&[1, 4, 0x99]);
        colors.extend_from_slice(&[0x11, 0x7]);
        push_text(&mut colors, "色");
        let section = section(&colors);
        let mut cursor = Reader {
            bytes: section.bytes(),
            at: section.cursor(),
            tag: 0x524,
        };
        let colors = color_list(&mut cursor, "test colors").expect("the colour record walks");
        assert_eq!(colors.len(), 1);
        assert_eq!(colors[0].index, 4);
        assert_eq!(colors[0].value, 0x99);
        assert_eq!((colors[0].flag, colors[0].color_index), (0x11, 0x7));
        assert_eq!(colors[0].name, "色");
    }

    /// `record_with_index` answers only records the walk finished.
    #[test]
    fn the_lookup_answers_only_walked_records() {
        let section = section(&one_record("map_new", [0; 6], &[]));
        let list = decode(&section, 0x524).expect("the fixture list decodes");
        assert!(list.record_with_index(149).is_some());
        assert!(list.record_with_index(1).is_none());
    }

}
