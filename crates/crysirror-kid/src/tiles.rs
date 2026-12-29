// SPDX-License-Identifier: MPL-2.0
//! Tile images of the PS2 and PSP releases, unpacked from a `BIP`; tools also call them
//! `R11`. Every picture of a file takes its tiles from one 512 pixels wide sheet.
//!
//! `u32` count of the words behind it, 5 or 10. The last three words are the offsets of
//! the palette and of the sheet, and the file size; pictures begin at the first ones. A
//! picture is `u16` record count, whether there is a palette, two unknown words, width
//! and height, then 8-byte records: length in words, first tile, and as bytes column,
//! row, columns, rows. Tiles go left to right in the sheet and in the picture.

use crate::bytes;
use anyhow::{Context, Result, bail, ensure};

const SHEET: usize = 512;
/// Tile sizes in the sheet and in the picture: PSP, PS2 *Ever17*, PS2 *Remember11*. The
/// file does not say which; the one that covers the picture exactly is taken.
const SIZES: [[usize; 2]; 3] = [[32, 30], [16, 16], [16, 14]];
const MAX_SIDE: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

struct Record {
    first: usize,
    at: [usize; 2],
    count: [usize; 2],
}

fn picture(data: &[u8], start: usize, palette: usize, sheet: usize) -> Result<Option<Picture>> {
    let mut head = [0; 6];
    for (i, value) in head.iter_mut().enumerate() {
        *value = usize::from(bytes::u16(data, start + i * 2)?);
    }
    let [count, indexed, a, b, width, height] = head;
    if count == 0 || a != 0 || b != 0 {
        return Ok(None);
    }
    ensure!(
        indexed < 2 && (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height),
        "tile image header {head:?}"
    );
    let mut records = Vec::new();
    for raw in bytes::slice(data, start + 12, count * 8)?.chunks_exact(8) {
        ensure!(raw[..2] == [2, 0], "tile record has another length");
        let [x, y, columns, rows] = [raw[4], raw[5], raw[6], raw[7]].map(usize::from);
        records.push(Record {
            first: bytes::u16(raw, 2)?.into(),
            at: [x, y],
            count: [columns, rows],
        });
    }
    let end = |axis: usize| {
        let ends = records
            .iter()
            .map(|record| record.at[axis] + record.count[axis]);
        ends.max().unwrap_or(0)
    };
    let covers = |tiles: usize, size: usize, side: usize| side.div_ceil(size) == tiles;
    let size = SIZES
        .iter()
        .find(|[_, size]| covers(end(0), *size, width) && covers(end(1), *size, height));
    let [cell, size] = *size.context("tiles do not cover their image")?;
    let border = (cell - size) / 2;
    let bytes_each = if indexed == 1 { 1 } else { 4 };
    let colors = bytes::slice(data, palette, if indexed == 1 { 1024 } else { 0 })?;
    let mut rgba = vec![0; width * height * 4];
    for record in &records {
        let tiles = (0..record.count[1]).flat_map(|y| (0..record.count[0]).map(move |x| [x, y]));
        for (i, [column, row]) in tiles.enumerate() {
            let tile = record.first + i;
            let per_row = SHEET / cell;
            let from = [
                tile % per_row * cell + border,
                tile / per_row * cell + border,
            ];
            let to = [(record.at[0] + column) * size, (record.at[1] + row) * size];
            let shown = size.min(width.saturating_sub(to[0]));
            for line in 0..size.min(height.saturating_sub(to[1])) {
                let at = sheet + ((from[1] + line) * SHEET + from[0]) * bytes_each;
                let pixels = bytes::slice(data, at, shown * bytes_each)?;
                let out = ((to[1] + line) * width + to[0]) * 4;
                let out = rgba[out..out + shown * 4].chunks_exact_mut(4);
                for (out, pixel) in out.zip(pixels.chunks_exact(bytes_each)) {
                    out.copy_from_slice(match pixel {
                        [index] => &colors[usize::from(*index) * 4..][..4],
                        pixel => pixel,
                    });
                }
            }
        }
    }
    if cell == 16 {
        // Full alpha is 128 on the PS2.
        let alpha = rgba.iter_mut().skip(3).step_by(4);
        alpha.for_each(|alpha| *alpha = alpha.saturating_mul(2));
    }
    Ok(Some(Picture {
        width,
        height,
        rgba,
    }))
}

/// The pictures of an unpacked file. Those whose header has unknown values are left out.
pub fn decode(data: &[u8]) -> Result<Vec<Picture>> {
    let words = bytes::u32(data, 0)? as usize;
    let count = match words {
        5 => 1,
        10 => 5,
        _ => bail!("not a tile image"),
    };
    let word = |at: usize| bytes::u32(data, at * 4).map(|value| value as usize);
    let (palette, sheet) = (word(words - 2)?, word(words - 1)?);
    ensure!(
        (words + 1) * 4 <= palette && palette <= sheet && sheet < data.len(),
        "tile image offsets"
    );
    let mut out = Vec::new();
    for i in 1..=count {
        let start = word(i)?;
        // An unused place points at the palette.
        if start != palette {
            ensure!(start < palette, "tile image offsets");
            out.extend(
                picture(data, start, palette, sheet).with_context(|| format!("picture {i}"))?,
            );
        }
    }
    ensure!(!out.is_empty(), "tile image has no picture");
    Ok(out)
}
