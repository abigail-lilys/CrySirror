// SPDX-License-Identifier: MPL-2.0
//! LZSS of the console releases' `BIP` files: `u32` unpacked size, then flag bytes
//! read from bit 0 (1 = literal) over a zeroed 4096-byte ring starting at 0xfee.

use crate::bytes::{self, MAX_UNPACKED};
use anyhow::{Result, ensure};

pub fn unpack(data: &[u8]) -> Result<Vec<u8>> {
    let size = bytes::u32(data, 0)? as usize;
    ensure!(
        size <= MAX_UNPACKED,
        "BIP output of {size} bytes is too large"
    );
    let mut ring = [0u8; 4096];
    let mut write = 0xfee;
    let mut out = Vec::new();
    let mut at = 4;
    let mut flags = 0u32;
    while out.len() < size {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = u32::from(bytes::slice(data, at, 1)?[0]) | 0xff00;
            at += 1;
        }
        if flags & 1 != 0 {
            let byte = bytes::slice(data, at, 1)?[0];
            out.push(byte);
            ring[write] = byte;
            write = (write + 1) & 0xfff;
            at += 1;
        } else {
            let pair = bytes::slice(data, at, 2)?;
            at += 2;
            let from = usize::from(pair[0]) | usize::from(pair[1] & 0xf0) << 4;
            let count = usize::from(pair[1] & 0xf) + 3;
            ensure!(out.len() + count <= size, "BIP copy exceeds the output");
            for i in 0..count {
                let byte = ring[(from + i) & 0xfff];
                out.push(byte);
                ring[write] = byte;
                write = (write + 1) & 0xfff;
            }
        }
    }
    Ok(out)
}
