// SPDX-License-Identifier: MPL-2.0
//! Bounds-checked little-endian reads.

use anyhow::{Context, Result};

/// Upper bound for one unpacked file.
pub const MAX_UNPACKED: usize = 256 * 1024 * 1024;

pub fn slice(data: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    at.checked_add(len)
        .and_then(|end| data.get(at..end))
        .with_context(|| format!("Leaf data ends before {at:#x}+{len:#x}"))
}

pub fn u16(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(slice(data, at, 2)?.try_into()?))
}

pub fn u32(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(slice(data, at, 4)?.try_into()?))
}

/// A NUL-padded name field in Shift-JIS. What follows the NUL is junk.
pub fn name(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    encoding_rs::SHIFT_JIS.decode(&field[..end]).0.into_owned()
}
