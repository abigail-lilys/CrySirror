// SPDX-License-Identifier: MPL-2.0
//! `LNK` archives (`*.dat`) of the PC releases.
//!
//! `LNK\0`, a `u32` entry count and eight reserved bytes, then 0x20-byte entries:
//! `u32` offset, `u32` size × 2 with bit 0 marking `lnd` data, 24-byte name.
//! Offsets count from the end of the index.

use crate::{bytes, lnd};
use anyhow::{Context, Result, ensure};
use std::borrow::Cow;

/// Bytes that [`index_len`] needs.
pub const HEADER: usize = 0x10;
const ENTRY: usize = 0x20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Absolute offset in the archive.
    pub offset: usize,
    pub size: usize,
    pub packed: bool,
}

/// Length of the header and index together.
pub fn index_len(head: &[u8]) -> Result<usize> {
    ensure!(head.starts_with(b"LNK\0"), "not a KID LNK archive");
    (bytes::u32(head, 4)? as usize)
        .checked_mul(ENTRY)
        .and_then(|length| length.checked_add(HEADER))
        .context("LNK entry count overflows")
}

/// Reads the index. `head` needs to hold only the header and index;
/// `archive_len` is the length of the whole file.
pub fn index(head: &[u8], archive_len: u64) -> Result<Vec<Entry>> {
    let base = index_len(head)?;
    let table = bytes::slice(head, HEADER, base - HEADER).context("LNK index")?;
    table
        .chunks_exact(ENTRY)
        .map(|raw| {
            let size = bytes::u32(raw, 4)?;
            let entry = Entry {
                name: bytes::name(&raw[8..])?,
                offset: base + bytes::u32(raw, 0)? as usize,
                size: (size >> 1) as usize,
                packed: size & 1 != 0,
            };
            ensure!(
                entry.offset as u64 + entry.size as u64 <= archive_len,
                "LNK entry {} lies outside the archive",
                entry.name
            );
            Ok(entry)
        })
        .collect()
}

pub struct Archive<'a> {
    data: &'a [u8],
    pub entries: Vec<Entry>,
}

impl<'a> Archive<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        Ok(Self {
            data,
            entries: index(data, data.len() as u64)?,
        })
    }

    /// Finds an entry; names compare without ASCII case.
    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// The entry's contents, unpacked when needed.
    pub fn read(&self, entry: &Entry) -> Result<Cow<'a, [u8]>> {
        let raw = bytes::slice(self.data, entry.offset, entry.size)?;
        if entry.packed {
            let unpacked =
                lnd::unpack_file(raw).with_context(|| format!("LNK entry {}", entry.name))?;
            Ok(Cow::Owned(unpacked))
        } else {
            Ok(Cow::Borrowed(raw))
        }
    }
}
