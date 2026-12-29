// SPDX-License-Identifier: MPL-2.0
//! `KCAP` and `LAC` archives, which both end in `.pak`. Only the index is read here; a
//! caller reads the entry it wants and hands it to [`Entry::unpack`].

use crate::{
    bytes::{self, MAX_UNPACKED},
    lzss,
};
use anyhow::{Result, bail, ensure};

/// Bytes that tell which index follows, and how long it is.
pub const HEAD: usize = 16;
const KCAP: &[u8; 4] = b"KCAP";
const LAC: &[u8; 4] = b"LAC\0";
const MAX_ENTRIES: usize = 0x10_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Kcap,
    /// `KCAP` of the games with `LF` scripts: less in front, and shorter entries.
    OlderKcap,
    Lac,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub offset: u64,
    /// Stored size, with the eight bytes before packed data.
    pub size: usize,
    pub packed: bool,
    /// What the ring for unpacking starts with.
    pub fill: u8,
}

impl Entry {
    /// The contents, from the entry's bytes in the archive.
    pub fn unpack(&self, data: Vec<u8>) -> Result<Vec<u8>> {
        if !self.packed {
            return Ok(data);
        }
        // The packed size in front is wrong in the archives of the Chinese edition, so
        // the unpacked size alone says where the data ends.
        let size = bytes::u32(&data, 4)? as usize;
        ensure!(size <= MAX_UNPACKED, "{} is too large", self.name);
        lzss::unpack(&data[8..], size, self.fill)
    }
}

/// The kind of archive, its number of entries and where its index starts; nothing for
/// a file of another kind. `head` is the file's first [`HEAD`] bytes, or fewer.
pub fn head(head: &[u8]) -> Result<Option<(Kind, usize, usize)>> {
    let (kind, count, start) = if head.starts_with(KCAP) {
        // Where the newer archives have a number, the older ones are inside the first
        // name, which is no number that small.
        match bytes::u32(head, 12) {
            Ok(count) if count as usize <= MAX_ENTRIES => (Kind::Kcap, count, 16),
            Err(error) if head.len() > 8 => return Err(error),
            Ok(count) if bytes::u32(head, 4)? == 0 => bail!("Leaf archive of {count} entries"),
            _ => (Kind::OlderKcap, bytes::u32(head, 4)?, 8),
        }
    } else if head.starts_with(LAC) {
        (Kind::Lac, bytes::u32(head, 4)?, 8)
    } else {
        return Ok(None);
    };
    let count = count as usize;
    ensure!(count <= MAX_ENTRIES, "Leaf archive of {count} entries");
    Ok(Some((kind, count, start)))
}

impl Kind {
    pub fn entry_size(self) -> usize {
        match self {
            Kind::Kcap => 44,
            Kind::OlderKcap => 36,
            Kind::Lac => 40,
        }
    }

    /// Reads an index. Entries that are no files are left out.
    pub fn entries(self, index: &[u8]) -> Result<Vec<Entry>> {
        let mut entries = Vec::with_capacity(index.len() / self.entry_size());
        for record in index.chunks_exact(self.entry_size()) {
            let word = |at| bytes::u32(record, at);
            entries.push(match self {
                Kind::Kcap | Kind::OlderKcap => {
                    let flag = word(0)?;
                    // Other values mark folders and leftovers of the developers.
                    if flag > 1 {
                        continue;
                    }
                    let (at, fill) = match self {
                        Kind::OlderKcap => (28, b' '),
                        _ => (36, 0),
                    };
                    Entry {
                        name: bytes::name(&record[4..28]),
                        offset: word(at)?.into(),
                        size: word(at + 4)? as usize,
                        packed: flag == 1,
                        fill,
                    }
                }
                Kind::Lac => {
                    let name: Vec<_> = record[..32]
                        .iter()
                        .take_while(|byte| **byte != 0)
                        .map(|byte| !byte)
                        .collect();
                    Entry {
                        name: bytes::name(&name),
                        offset: word(36)?.into(),
                        size: word(32)? as usize,
                        packed: false,
                        fill: 0,
                    }
                }
            });
        }
        Ok(entries)
    }
}
