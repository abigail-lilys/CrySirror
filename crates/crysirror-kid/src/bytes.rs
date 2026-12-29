// SPDX-License-Identifier: MPL-2.0
//! Bounds-checked little-endian reads.

use anyhow::{Context, Result, ensure};

/// Upper bound for one unpacked file.
pub const MAX_UNPACKED: usize = 256 * 1024 * 1024;

pub fn slice(data: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    at.checked_add(len)
        .and_then(|end| data.get(at..end))
        .with_context(|| format!("KID data ends before {at:#x}+{len:#x}"))
}

pub fn u16(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(slice(data, at, 2)?.try_into()?))
}

pub fn u32(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(slice(data, at, 4)?.try_into()?))
}

/// A NUL-padded ASCII name field.
pub fn name(field: &[u8]) -> Result<String> {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    let raw = &field[..end];
    ensure!(
        !raw.is_empty() && raw.iter().all(|b| (0x20..0x7f).contains(b)),
        "invalid KID file name {raw:02x?}"
    );
    Ok(String::from_utf8(raw.to_vec())?)
}

/// Sequential reads.
#[derive(Clone)]
pub struct Cursor<'a> {
    data: &'a [u8],
    pub at: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    pub fn is_empty(&self) -> bool {
        self.at >= self.data.len()
    }

    pub fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let part = slice(self.data, self.at, len)?;
        self.at += len;
        Ok(part)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    /// Bytes up to a NUL, which is consumed.
    pub fn string(&mut self) -> Result<&'a [u8]> {
        let rest = self.data.get(self.at..).unwrap_or_default();
        let len = rest
            .iter()
            .position(|b| *b == 0)
            .context("unterminated KID string")?;
        self.at += len + 1;
        Ok(&rest[..len])
    }
}
