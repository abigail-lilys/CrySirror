// SPDX-License-Identifier: MPL-2.0
//! `SC3\0` scenario files (`*.scr`) of the PC releases.
//!
//! `u32` offsets of the conversation and file name tables follow the magic, then the
//! event block table. Each table is a run of `u32` offsets; a table ends where the
//! first thing it points at begins. Names come last and are NUL-terminated.

use crate::bytes;
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, ops::Range};

const EVENTS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    data: Vec<u8>,
    /// Distinct word starts written by the VM, including unaligned writes.
    pub(crate) writes: BTreeSet<usize>,
    events: Vec<Range<usize>>,
    talks: Vec<Range<usize>>,
    files: Vec<Range<usize>>,
}

/// Reads the offset table at `at`. Without a known end it stops at its own first
/// entry; if that is not aligned, the last four bytes before it are not an offset.
fn table(data: &[u8], at: usize, end: Option<usize>) -> Result<Vec<usize>> {
    let limit = end.map_or_else(|| Ok(bytes::u32(data, at)? as usize), anyhow::Ok)?;
    let length = limit
        .checked_sub(at)
        .context("KID script table ends before its start")?;
    let count = if end.is_none() && length % 4 != 0 {
        (length / 4).saturating_sub(1)
    } else {
        length / 4
    };
    bytes::slice(data, at, count * 4)?
        .chunks_exact(4)
        .map(|raw| Ok(bytes::u32(raw, 0)? as usize))
        .collect()
}

fn ranges(offsets: &[usize], end: usize) -> Result<Vec<Range<usize>>> {
    offsets
        .iter()
        .zip(offsets.iter().skip(1).chain([&end]))
        .map(|(start, end)| {
            ensure!(start <= end, "KID script block {start:#x} ends at {end:#x}");
            Ok(*start..*end)
        })
        .collect()
}

impl Script {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        ensure!(data.starts_with(b"SC3\0"), "not a KID scenario file");
        let (talks_at, files_at) = (
            bytes::u32(&data, 4)? as usize,
            bytes::u32(&data, 8)? as usize,
        );
        ensure!(
            talks_at <= data.len() && files_at <= data.len(),
            "KID script table offset"
        );
        let events = ranges(&table(&data, EVENTS, None)?, talks_at)?;
        let (mut talks, mut files) = (Vec::new(), Vec::new());
        if talks_at != data.len() {
            let offsets = table(&data, talks_at, Some(files_at))?;
            if files_at != data.len() {
                files = table(&data, files_at, offsets.first().copied())?;
            }
            talks = ranges(&offsets, files.first().copied().unwrap_or(data.len()))?;
        }
        let files = ranges(&files, data.len())?;
        Ok(Self {
            data,
            writes: BTreeSet::new(),
            events,
            talks,
            files,
        })
    }

    fn part(&self, parts: &[Range<usize>], index: usize, kind: &str) -> Result<&[u8]> {
        let range = parts
            .get(index)
            .with_context(|| format!("KID script has no {kind} {index}"))?;
        bytes::slice(&self.data, range.start, range.len())
    }

    // Keep the original SC3 indices immutable. A store needs a complete
    // little-endian DWORD in the event/data area, before the talk table.
    pub(crate) fn write_number(&mut self, offset: usize, value: i32) -> Result<()> {
        let end = offset.checked_add(4).context("KID data offset")?;
        ensure!(
            self.events.first().is_some_and(|e| offset >= e.start)
                && self.events.last().is_some_and(|e| end <= e.end),
            "KID write outside script data at {offset:#x}"
        );
        self.data[offset..end].copy_from_slice(&value.to_le_bytes());
        self.writes.insert(offset);
        Ok(())
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn talk_count(&self) -> usize {
        self.talks.len()
    }

    /// Where an event block starts in the file.
    pub fn event_offset(&self, index: usize) -> Result<usize> {
        let block = self.events.get(index);
        Ok(block
            .with_context(|| format!("KID script has no event block {index}"))?
            .start)
    }

    /// The number at a file offset.
    pub fn number(&self, offset: usize) -> Result<i32> {
        Ok(bytes::u32(&self.data, offset)? as i32)
    }

    /// Bytecode, or data that instructions refer to.
    pub fn event(&self, index: usize) -> Result<&[u8]> {
        self.part(&self.events, index, "event block")
    }

    pub fn talk(&self, index: usize) -> Result<&[u8]> {
        self.part(&self.talks, index, "conversation")
    }

    /// An image name, without extension.
    pub fn file(&self, index: usize) -> Result<String> {
        bytes::name(self.part(&self.files, index, "file name")?)
    }
}
