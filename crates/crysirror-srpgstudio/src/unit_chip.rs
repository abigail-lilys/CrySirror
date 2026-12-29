// SPDX-License-Identifier: MPL-2.0
//! The unit char-chip sheets `drawUnitSet` slices (`0x404190` → `0x405FA0`).
//!
//! # The native chain
//!
//! `session.drawUnitSet(true, true, true, index, index2)` is the unit renderer
//! `0x43DF90` → `0x404190`. Per visible unit it computes the cell origin
//! `map_x * [session+0xF08]` / `map_y * [session+0xF0C]` and calls `0x405D70`,
//! which adds the unit's slide (`+0x29C`/`+0x2A0`) and subtracts the scroll
//! origin (`+0x258`/`+0x25C`). The sprite resolves as:
//!
//! 1. the element's class id (`0x401090`) is looked up in the base-data class
//!    list (`[0x503270]+0x1FC`, the decoded list in [`crate::class_list`]);
//! 2. the class record's `+0x10`/`+0x14` pair is passed through `0x405D10`,
//!    which substitutes the unit's `u16` `+0xE8` keyword into the low half of
//!    the first word when it is not `0xFFFF`; the first word's low byte pair is
//!    the 3×5 cell-block column/row inside the sheet and the second word packs
//!    the graphics set in its high half and the record id in its low half;
//! 3. `0x48E660` searches the set's list `1` for the node whose `+8` is that
//!    record id and asks the node's `+0x18` vtable slot for the frame at the
//!    unit-type colour index (player `0`/enemy `1`/ally `2`/guest or waiting
//!    `3`); the frame's `+4` picture is what `0x405FA0` blits;
//! 4. the source cell is the block's `(column + frame * 3, row + direction * 5)`
//!    cell of the 64×64 char-chip grid and the destination centres it on the
//!    32-pixel map cell: `x - (charW - 32) / 2`, `y - (charH - 32) / 2`.
//!
//! # Where the sheets come from in this copy
//!
//! The graphics set the class pair selects (`selector 0`) is the project's
//! **original** char-chip block. In this copy that block is a `data.dts`
//! bulk group: group `0` of the header's 35-group table, 161 records, every
//! record four divisions in stored order (one may be empty) and every
//! non-empty division a 192×320 PNG (the unit-type colour frames). Each
//! division carries its own keystream; see
//! [`crate::archive::sdts::read_group_parts`]. The record ids are the class
//! graphics ids: class `0` (`a monster class name`) carries `+0x14 = 0x1` and
//! group record id `1` is `unit_type_a`; class `3` (`class_probe`) carries `0x3` and
//! record `3` is `unit_type_b`. Every decoded class pairs with a group-0 record this
//! way (the highest measured id is `0x9E` < 161).
//!
//! The other set (`selector 1`, `[0x503270]+0x4D0`) never receives a loader in
//! this image: the project constructor `0x492020` clears both sixteen-list
//! arrays and no store instruction targets `+0x4D0` (only `+0x490` is filled,
//! by `0x45D200`/`0x492D80`). A unit whose class selects set `1` therefore has
//! no sheet here and the draw fails by name.
//!
//! The 3×5 grid is the engine's own block rule (`GraphicsFormat.CHARCHIP_WIDTH`
//! and `CHARCHIP_HEIGHT` are `64`; `UnitRenderer.drawCharChip` slices
//! `xSrc + frame * 64`, `ySrc + row * 64` from a `3 * 64` × `5 * 64` block) and
//! `0x405FA0` multiplies the same `3` and `5` into the source offset, so a
//! division whose size is not a whole 3×5 grid cannot be sliced and fails by
//! name.
//!
//! # What stays open
//!
//! Measured: the id/name correspondence above, the 3×5 grid, the per-division
//! keystream restart, the four divisions (one empty on some records) and the
//! `0x405FA0` slice arithmetic. Open: the
//! loader that places this bulk group into `[0x503270]+0x490` list `1` (the
//! raw `+0x64` table's offsets name the UI groups, so the in-memory table is
//! built elsewhere), the unit's per-frame direction cell `+0x1CC` (the
//! constructor `0x474E0C` writes the `NULL` direction `4` and the walk never
//! updates it here, so the port draws row `4`), the animation counter's phase
//! (the `UnitCounter` starts at frame `0`), and the `+0xE8` keyword override
//! (not retained by [`crate::map_list::PlaceUnit`]).

use std::io::{Read, Seek};

use anyhow::{Context, Result, bail};

use crate::archive::sdts::{Sdts, read_group, read_group_parts};
use crate::crypto::KeySchedule;
use crate::draw::UnitChipSheet;

/// Gap: the loader that fills the unit chip list and the per-unit cells
/// (`+0xE8` keyword, `+0x1CC` direction, animation phase).
pub const GAP_UNIT_CHIP: &str = "unit chip";

/// The original char-chip bulk group: the first of the data section's five
/// graphics groups (`0x1C`'s 35-group table), the category whose record ids the
/// class records' `+0x14` low half names.
pub const CHARCHIP_GROUP: usize = 0;

/// Decode the unit char-chip sheets from the data section's bulk group
/// [`CHARCHIP_GROUP`].
///
/// Every record must carry PNG divisions, every division must decode, and each
/// division's size must be a whole 3×5 char-chip grid. A group with no record,
/// a record with no non-empty division, a zero-sized grid or a duplicate id
/// fails by name instead of presenting a unit layer from nothing.
pub fn decode<R: Read + Seek>(
    reader: &mut R,
    header: &Sdts,
    schedule: &KeySchedule,
) -> Result<Vec<UnitChipSheet>> {
    let start = *header
        .groups
        .get(CHARCHIP_GROUP)
        .with_context(|| {
            format!(
                "srpgstudio unit chip: the container declares no group {CHARCHIP_GROUP} \
                 ({GAP_UNIT_CHIP})"
            )
        })?;
    let end = header
        .groups
        .get(CHARCHIP_GROUP + 1)
        .copied()
        .unwrap_or(header.payload_end);
    let group = read_group(reader, start, end).with_context(|| {
        format!("srpgstudio unit chip: bulk group {CHARCHIP_GROUP} at {start:#x}..{end:#x}")
    })?;
    if group.records.is_empty() {
        bail!(
            "srpgstudio unit chip: bulk group {CHARCHIP_GROUP} at {start:#x} declares no record \
             ({GAP_UNIT_CHIP})"
        );
    }
    let mut sheets = Vec::with_capacity(group.records.len());
    for record in &group.records {
        let payload = read_group_parts(reader, record, Some(schedule)).with_context(|| {
            format!(
                "srpgstudio unit chip: record {:?} ({}) decrypts",
                record.name, record.index
            )
        })?;
        let mut frames: Vec<Option<Vec<u8>>> = Vec::with_capacity(record.parts.len());
        let mut grid: Option<(u32, u32)> = None;
        for (index, part) in payload.iter().enumerate() {
            if part.is_empty() {
                frames.push(None);
                continue;
            }
            let surface = crysirror_image::decode_standard(part).with_context(|| {
                format!(
                    "srpgstudio unit chip: record {:?} division {index} does not decode as a \
                     picture",
                    record.name
                )
            })?;
            let size = (surface.width, surface.height);
            match grid {
                None => grid = Some(size),
                Some(expected) if expected != size => bail!(
                    "srpgstudio unit chip: record {:?} division {index} is {}x{}, the first \
                     division is {}x{} ({GAP_UNIT_CHIP})",
                    record.name,
                    size.0,
                    size.1,
                    expected.0,
                    expected.1
                ),
                Some(_) => {}
            }
            frames.push(Some(part.clone()));
        }
        let Some((width, height)) = grid else {
            bail!(
                "srpgstudio unit chip: record {:?} carries no non-empty division \
                 ({GAP_UNIT_CHIP})",
                record.name
            );
        };
        if width == 0 || height == 0 || width % 3 != 0 || height % 5 != 0 {
            bail!(
                "srpgstudio unit chip: record {:?} is {width}x{height}, not a whole 3x5 grid of \
                 char-chip cells ({GAP_UNIT_CHIP})",
                record.name
            );
        }
        if sheets
            .iter()
            .any(|sheet: &UnitChipSheet| sheet.id == record.index)
        {
            bail!(
                "srpgstudio unit chip: bulk group {CHARCHIP_GROUP} carries record id {} twice \
                 ({GAP_UNIT_CHIP})",
                record.index
            );
        }
        sheets.push(UnitChipSheet {
            id: record.index,
            name: record.name.clone(),
            width,
            height,
            frames,
        });
    }
    Ok(sheets)
}
