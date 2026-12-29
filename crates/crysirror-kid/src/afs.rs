// SPDX-License-Identifier: MPL-2.0
//! `AFS` archives of the console releases (`MAC.AFS`, `BG.AFS`, `ETC.AFS`).

use crate::bytes;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// From the optional name table, else the entry's index.
    pub name: String,
    pub offset: usize,
    pub size: usize,
    /// The last 16 bytes of the name record.
    pub extra: [u8; 16],
}

impl Entry {
    /// How far a `BIP` file's relative offsets are shifted.
    pub fn bip_shift(&self) -> u32 {
        if self.extra[0] & 3 == 2 { 2 } else { 4 }
    }
}

/// `AFS\0`, `u32` count, then `u32` offset and size per file. One more pair, or the
/// pair just before the first file, points at 0x30-byte name records.
pub fn index(data: &[u8]) -> Result<Vec<Entry>> {
    ensure!(
        data.starts_with(b"AFS\0") || data.starts_with(b"AFS "),
        "not an AFS archive"
    );
    let count = bytes::u32(data, 4)? as usize;
    let table = bytes::slice(
        data,
        8,
        count.checked_mul(8).context("AFS entry count overflows")?,
    )?;
    let mut entries = Vec::new();
    for (i, raw) in table.chunks_exact(8).enumerate() {
        let (offset, size) = (bytes::u32(raw, 0)? as usize, bytes::u32(raw, 4)? as usize);
        bytes::slice(data, offset, size).with_context(|| format!("AFS entry {i}"))?;
        entries.push(Entry {
            name: format!("{i:05}"),
            offset,
            size,
            extra: [0; 16],
        });
    }
    let first = entries
        .iter()
        .filter(|e| e.size > 0)
        .map(|e| e.offset)
        .min()
        .unwrap_or(0);
    for at in [8 + count * 8, first.saturating_sub(8)] {
        if at < 8 + count * 8 || at + 8 > first {
            continue;
        }
        let (offset, size) = (
            bytes::u32(data, at)? as usize,
            bytes::u32(data, at + 4)? as usize,
        );
        if count == 0 || offset < first || size < count * 0x30 {
            continue;
        }
        let Ok(records) = bytes::slice(data, offset, count * 0x30) else {
            continue;
        };
        let names: Result<Vec<_>> = records
            .chunks_exact(0x30)
            .map(|raw| Ok((bytes::name(&raw[..0x20])?, raw[0x20..].try_into()?)))
            .collect();
        if let Ok(names) = names {
            entries
                .iter_mut()
                .zip(names)
                .for_each(|(entry, (name, extra))| (entry.name, entry.extra) = (name, extra));
            break;
        }
    }
    Ok(entries)
}
