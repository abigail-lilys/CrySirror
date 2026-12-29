// SPDX-License-Identifier: MPL-2.0
//! Unpacked `BIP` files of the console releases: a list of chunks, which for images
//! are tile tables and one `EMUARC__` chunk of wrapped PNG files. The `CNT` files of the
//! PSP releases, which hold parts of the screens, are such lists too.
//!
//! `u32` count, `u32` offset per chunk. When the first offset is zero, offsets are
//! shifted and count from the end of the table, rounded up to 16 bytes.

use crate::bytes;
use anyhow::{Context, Result, ensure};

const TILES: usize = 12;
const TILE: usize = 28;
const ARCHIVE: &[u8; 8] = b"EMUARC__";

/// `shift` comes from [`crate::afs::Entry::bip_shift`].
pub fn chunks(data: &[u8], shift: u32) -> Result<Vec<&[u8]>> {
    let count = bytes::u32(data, 0)? as usize;
    let table = bytes::slice(
        data,
        4,
        count.checked_mul(4).context("BIP chunk count overflows")?,
    )?;
    let start = (4 + table.len()).next_multiple_of(16);
    let mut offsets = table
        .chunks_exact(4)
        .map(|raw| Ok(bytes::u32(raw, 0)? as usize))
        .collect::<Result<Vec<_>>>()?;
    if offsets.first() == Some(&0) {
        for offset in &mut offsets {
            *offset = offset
                .checked_mul(1 << shift)
                .context("BIP offset overflows")?
                + start;
        }
    }
    let ends = offsets.iter().skip(1).copied().chain([data.len()]);
    offsets
        .iter()
        .zip(ends)
        .map(|(start, end)| {
            let length = end
                .checked_sub(*start)
                .context("BIP offsets do not increase")?;
            bytes::slice(data, *start, length)
        })
        .collect()
}

/// A PNG file behind a 0x7c-byte `PNGFILE` header. Red and blue are swapped in the
/// images seen by the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Png<'a> {
    pub name: &'a [u8],
    pub data: &'a [u8],
}

impl<'a> Png<'a> {
    pub fn read(data: &'a [u8]) -> Result<Self> {
        ensure!(data.starts_with(b"PNGFILE"), "not a wrapped PNG image");
        let length = bytes::u32(data, 24)? as usize;
        let name = bytes::slice(data, 28, 64)?;
        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
        let data = bytes::slice(
            data,
            0x7c,
            length.checked_sub(0x7c).context("wrapped PNG length")?,
        )?;
        Ok(Self { name, data })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile<'a> {
    pub position: [u16; 2],
    pub size: [u16; 2],
    /// Size of the picture that the tile belongs to, before scaling.
    pub canvas: [u16; 2],
    pub png: Png<'a>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    /// Display size.
    pub size: [u16; 2],
    pub tiles: Vec<Tile<'a>>,
}

type Table = ([u16; 2], Vec<([u16; 8], usize)>);

/// A tile table, or nothing when the chunk is something else.
fn tiles(chunk: &[u8]) -> Result<Option<Table>> {
    let Ok(count) = bytes::u32(chunk, 0) else {
        return Ok(None);
    };
    let expected = (count as usize)
        .checked_mul(TILE)
        .and_then(|size| size.checked_add(TILES));
    if chunk.len() < TILES || expected != Some(chunk.len()) || bytes::u32(chunk, 4)? != 0 {
        return Ok(None);
    }
    let size = [bytes::u16(chunk, 8)?, bytes::u16(chunk, 10)?];
    let mut out = Vec::new();
    for raw in chunk[TILES..].chunks_exact(TILE) {
        ensure!(
            raw.starts_with(&[7, 0, 0, 0, 0, 0]),
            "BIP tile has an unknown start"
        );
        let mut values = [0; 8];
        for (i, value) in values.iter_mut().enumerate() {
            *value = bytes::u16(raw, 8 + i * 2)?;
        }
        ensure!(
            values[4..6] == size,
            "BIP tile belongs to another picture size"
        );
        out.push((values, bytes::u32(raw, 24)? as usize));
    }
    Ok(Some((size, out)))
}

/// The pictures of an image `BIP`. Each frame is drawn over the previous one.
pub fn frames<'a>(chunks: &[&'a [u8]]) -> Result<Vec<Frame<'a>>> {
    let archive = chunks.iter().find_map(|chunk| chunk.strip_prefix(ARCHIVE));
    let archive = archive.context("BIP has no image archive")?;
    let mut out = Vec::new();
    for chunk in chunks {
        let Some((size, table)) = tiles(chunk)? else {
            break;
        };
        let tiles = table.into_iter().map(|([x, y, w, h, _, _, cw, ch], at)| {
            let png = Png::read(
                archive
                    .get(at..)
                    .context("BIP tile lies outside the archive")?,
            )?;
            Ok(Tile {
                position: [x, y],
                size: [w, h],
                canvas: [cw, ch],
                png,
            })
        });
        out.push(Frame {
            size,
            tiles: tiles.collect::<Result<_>>()?,
        });
    }
    Ok(out)
}
