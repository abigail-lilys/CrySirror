// SPDX-License-Identifier: MPL-2.0
//! The map chip sheets the layer blitter draws from (`0x48E660` list 0 of the
//! session's `+0x490` block).
//!
//! # Where the sheets are
//!
//! The data section's project loader chain (`0x492220`) reads sixteen
//! class-`0x12C` lists into `[0x503270]+0x490` through `0x495250`; the retail
//! chain `0x45CCC0` instead rebuilds the same sixteen lists from the document's
//! own block table when the container header's flag word (`+0x10`, `0x3F` here)
//! says the block is "already present elsewhere". The rebuild is `0x45D200`:
//! it clears the sixteen lists at `[0x503270]+0x490` and calls the loader
//! `0x492D80`, which walks sixteen record groups (the group table's first
//! entry is `document+0x64`, addressed relative to the record base) and loads
//! every element through `0x47E900`. Each element is read with the
//! `runtime.rts` record grammar — a UTF-16LE name, the record's own id word
//! right after it, a flag word, a `u16` division count and the divisions —
//! which is the grammar [`crate::archive::srts`] parses.
//!
//! The first group of that block is group 0 of the runtime pool's set A
//! (`srts.rs::PoolSet::A` slot 0, the pool the census reads from
//! `runtime.rts`): this copy's slot 0 carries exactly the seven map-chip
//! sheets, measured from the pool bytes (read only):
//!
//! | Record | Id word | Size | Divisions |
//! | --- | ---: | --- | ---: |
//! | `sheet_outdoor` | `0` | 320x1408 | 1 |
//! | `sheet_indoor` | `30` | 288x832 | 1 |
//! | `sheet_props` | `60` | 288x512 | 1 |
//! | `sheet_sea` | `100` | 384x288 | 1 |
//! | `sheet_water` | `101` | 160x288 | 1 |
//! | `sheet_anim` | `102` | 96x96 | 1 |
//! | `sheet_beach` | `103` | 288x288 | 1 |
//!
//! The engine's runtime map-chip size is the fixed 32x32 (the official runtime
//! rule; the pool page default `[0x4FD460]`/`[0x4FD464]` = `0x20`), so the
//! 32-pixel grid divides every sheet.
//!
//! # The cell's picture
//!
//! `0x48E660` searches list 0 of `[0x503270]+0x490` for a node whose id word
//! (`[node+8]`, the record's own id) equals the cell word's chip id, and
//! answers the found node; a miss draws nothing. The found node's frame list
//! (`+0x1C`) is walked for the frame word the search writes (always `0` on the
//! map path), and the frame's picture is sliced at
//! `(column * 32, row * 32, 32, 32)` with the cell word's column in
//! `bits 0..8` and its row in `bits 8..16` (`0x4068B0`). The `!N#` names mark
//! animated chips: `0x47E900` stores the loop length at `+0x2C` and the `#`
//! flag at `+0x30`, and the blitter's animation-table branch (`0x4068E5`,
//! gated by `[session+0x270]`) is inactive while that table is absent.
//!
//! # What is measured and what stays open
//!
//! Measured: the record grammar and the element loader (`0x47E900`), the id
//! words of the seven slot-0 records (the table above, read from the pool
//! bytes), the sheet dimensions, the engine's 32-pixel chip size and the
//! source-cell arithmetic the blitter applies (`0x4068B0`). The cell words of
//! all 169 retail map records carry only the bases `0`/`30`/`60`/`100`/`103`
//! and the sub-family `0..=15`, i.e. the id names a sheet family and the low
//! half names the cell inside it.
//!
//! Open: the native search compares the chip id
//! for equality against a *per-chip* list (`0x48E660`), and this port has not
//! decoded where that list gets its per-chip nodes — the group this module
//! reads carries one node per sheet, so the port maps a chip id to the sheet
//! whose base id is the largest one not above it
//! ([`crate::draw::DrawState::chip_sheet_for`]). The map-chip size's project
//! override (`session+0xF08`/`+0xF0C` from project `+0x708`/`+0x70C`) is not
//! decoded either, so [`DEFAULT_CHIP_SIZE`] (the runtime 32x32) stands until
//! it is.
//!
//! # This copy
//!
//! The pool's set-A slot 0 decodes seven sheets; a pool without that slot
//! fails by name instead of presenting an empty map.

use anyhow::{Context, Result, bail};

use crate::archive::srts::{self, PoolSet};
use crate::draw::ChipSheet;

/// Gap: the per-chip list's source and the project's map-chip size.
pub const GAP_MAP_CHIP: &str = "map scene";

/// The map chip size the port draws with until project `+0x708`/`+0x70C` is
/// decoded: the engine's runtime map-chip size is the fixed `32x32` (the
/// runtime tree ignores the editor's larger sizes), and the pool page default
/// `[0x4FD460]`/`[0x4FD464]` is `0x20`. The project override stays open
/// (`GAP_MAP_CHIP`).
pub const DEFAULT_CHIP_SIZE: [u32; 2] = [32, 32];

/// Decode the map chip sheets from the `runtime.rts` bytes.
///
/// Set A slot 0 is the map chip sheet list (`0x48E660`'s `+0x490` list 0).
/// Every record must carry a PNG division; the first division is the sheet.
/// A pool without that slot fails by name instead of presenting an empty map.
pub fn decode(rts: &[u8]) -> Result<Vec<ChipSheet>> {
    let pool = srts::parse(rts).context("srpgstudio map chip: runtime.rts")?;
    let slot = pool
        .pools()
        .iter()
        .find(|entry| entry.set == PoolSet::A && entry.slot == 0)
        .context("srpgstudio map chip: the pool carries no set A slot 0")?;
    let records = &pool.records()[slot.records.start as usize..slot.records.end as usize];
    if records.is_empty() {
        bail!(
            "srpgstudio map chip: the pool's set A slot 0 declares no map chip sheet \
             ({GAP_MAP_CHIP})"
        );
    }
    let mut sheets = Vec::with_capacity(records.len());
    for record in records {
        let part = record.parts.first().with_context(|| {
            format!(
                "srpgstudio map chip: pool record {:?} carries no division",
                record.name
            )
        })?;
        if part.kind != crate::media::MediaKind::Png {
            bail!(
                "srpgstudio map chip: pool record {:?} division 0 is {}; the map chip sheets are \
                 PNG in this copy",
                record.name,
                part.kind.label()
            );
        }
        let bytes = pool.open_resource(part)?;
        let surface = crysirror_image::decode_standard(bytes).with_context(|| {
            format!(
                "srpgstudio map chip: pool record {:?} does not decode as a picture",
                record.name
            )
        })?;
        sheets.push(ChipSheet {
            id: record.id,
            name: record.name.clone(),
            width: surface.width,
            height: surface.height,
            rgba: surface.rgba,
        });
    }
    Ok(sheets)
}
