// SPDX-License-Identifier: MPL-2.0
//! `lnd` compression, used by packed `LNK` entries and by `CPS` images.
//!
//! The top two bits of a control byte select the operation:
//! - `00`: literal run of `(c & 0x1f) + 1`, plus `next << 5` when bit 5 is set
//! - `01`: a sequence of `(c & 0x3f) + 2` bytes written `next + 1` times
//! - `10`: copy `((c >> 2) & 0xf) + 2` bytes from `((c & 3) << 8 | next) + 1` back
//! - `11`: one byte repeated `(c & 0x1f) + 2` times, plus `next << 5` when bit 5 is set
//!
//! The last operation may describe more bytes than the output holds; the rest is
//! dropped.

use crate::bytes::{self, MAX_UNPACKED};
use anyhow::{Result, bail, ensure};

pub const MAGIC: &[u8; 4] = b"lnd\0";
const HEADER: usize = 0x10;

/// Unpacks a file with an `lnd` header (unpacked size at 8, data at 0x10).
pub fn unpack_file(data: &[u8]) -> Result<Vec<u8>> {
    ensure!(data.starts_with(MAGIC), "not an lnd file");
    let size = bytes::u32(data, 8)? as usize;
    unpack(
        bytes::slice(data, HEADER, data.len().saturating_sub(HEADER))?,
        size,
    )
}

/// Unpacks a bare stream to exactly `size` bytes.
pub fn unpack(input: &[u8], size: usize) -> Result<Vec<u8>> {
    ensure!(
        size <= MAX_UNPACKED,
        "lnd output of {size} bytes is too large"
    );
    let mut out = Vec::new();
    let mut at = 0;
    let mut next = |count: usize| -> Result<&[u8]> {
        let part = bytes::slice(input, at, count)?;
        at += count;
        Ok(part)
    };
    while out.len() < size {
        let control = usize::from(next(1)?[0]);
        let mut long = |base: usize| -> Result<usize> {
            Ok(if control & 0x20 != 0 {
                base + (usize::from(next(1)?[0]) << 5)
            } else {
                base
            })
        };
        match control >> 6 {
            0 => {
                let count = long((control & 0x1f) + 1)?.min(size - out.len());
                out.extend_from_slice(next(count)?);
            }
            1 => {
                let length = (control & 0x3f) + 2;
                let times = usize::from(next(1)?[0]) + 1;
                let sequence = next(length)?;
                let times = times.min((size - out.len()).div_ceil(length));
                for _ in 0..times {
                    out.extend_from_slice(sequence);
                }
            }
            2 => {
                let count = ((control >> 2) & 0xf) + 2;
                let distance = ((control & 3) << 8 | usize::from(next(1)?[0])) + 1;
                let Some(start) = out.len().checked_sub(distance) else {
                    bail!("lnd copy starts {distance} bytes back, before the output");
                };
                // The source may overlap the bytes being written.
                for i in start..start + count {
                    out.push(out[i]);
                }
            }
            _ => {
                let count = long((control & 0x1f) + 2)?;
                let value = next(1)?[0];
                out.resize(out.len() + count, value);
            }
        }
    }
    out.truncate(size);
    Ok(out)
}
