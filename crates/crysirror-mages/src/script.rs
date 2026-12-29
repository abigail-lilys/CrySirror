// SPDX-License-Identifier: MPL-2.0
//! Compiled scripts (`SC3\0`): code labels and strings by number.
//!
//! The header holds the offset of the string table at 4 and of the return table at 8;
//! the label table starts at 12. Tables are little-endian offsets into the file.

use crate::bytes::{self, u32};
use anyhow::{Context, Result, ensure};

const LABELS: usize = 12;

pub(crate) fn label_table_count(header: &[u8], len: u64) -> Result<usize> {
    let first = u32(header, LABELS)?;
    let strings = u32(header, 4)?;
    ensure!(
        first >= 16 && first.is_multiple_of(4) && first <= strings && u64::from(strings) <= len,
        "invalid SC3 label table ending at {first}"
    );
    Ok((first as usize - LABELS) / 4)
}

pub(crate) fn string_table_count(header: &[u8], len: u64) -> Result<usize> {
    ensure!(header.starts_with(b"SC3\0"), "expected an SC3 header");
    let start = u32(header, 4)?;
    let end = u32(header, 8)?;
    ensure!(
        start >= LABELS as u32
            && start <= end
            && u64::from(end) <= len
            && (end - start).is_multiple_of(4),
        "invalid SC3 string table {start}..{end} in {len} bytes"
    );
    Ok(((end - start) / 4) as usize)
}

#[derive(Clone, Debug, Default)]
pub struct Script {
    /// The number of its file.
    pub id: u32,
    pub data: Vec<u8>,
}

impl Script {
    pub fn new(id: u32, data: Vec<u8>) -> Result<Self> {
        ensure!(data.starts_with(b"SC3\0"), "script {id} is not SC3");
        ensure!(data.len() >= LABELS + 4, "script {id} is cut off");
        Ok(Self { id, data })
    }

    fn entry(&self, table: usize, index: usize) -> Result<usize> {
        let at = index.checked_mul(4).and_then(|at| at.checked_add(table));
        let at = at.context("script table index")?;
        Ok(u32(&self.data, at)? as usize)
    }

    pub fn label(&self, index: usize) -> Result<usize> {
        let count = self.label_count()?;
        ensure!(index < count, "label {index} of script {}", self.id);
        let address = self.entry(LABELS, index)?;
        ensure!(
            (LABELS + count * 4..self.data.len()).contains(&address),
            "label {index} of script {}",
            self.id
        );
        Ok(address)
    }

    pub fn label_count(&self) -> Result<usize> {
        label_table_count(&self.data, self.data.len() as u64)
    }

    fn strings(&self) -> Result<usize> {
        Ok(u32(&self.data, 4)? as usize)
    }

    pub fn string_count(&self) -> Result<usize> {
        string_table_count(&self.data, self.data.len() as u64)
    }

    pub fn string(&self, index: usize) -> Result<usize> {
        ensure!(
            index < self.string_count()?,
            "string {index} of script {}",
            self.id
        );
        let address = self.entry(self.strings()?, index)?;
        ensure!(
            address < self.data.len(),
            "string {index} of script {}",
            self.id
        );
        Ok(address)
    }

    pub fn u8(&self, at: usize) -> Result<u8> {
        bytes::u8(&self.data, at).with_context(|| format!("script {}", self.id))
    }

    pub fn u16(&self, at: usize) -> Result<u16> {
        bytes::u16(&self.data, at).with_context(|| format!("script {}", self.id))
    }

    pub fn i32(&self, at: usize) -> Result<i32> {
        bytes::i32(&self.data, at).with_context(|| format!("script {}", self.id))
    }
}
