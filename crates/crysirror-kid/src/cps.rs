// SPDX-License-Identifier: MPL-2.0
//! `CPS` image wrappers of the PC releases: an encrypted, compressed `PRT`.
//!
//! Header: `CPS\0`, `u32` file size, `u16` version (0x66), `u16` method, `u32`
//! unpacked size, `bmp\0`. The last dword is 0x07534682 plus the offset of the key
//! dword. The cipher's key advances from the `bmp\0` field on.

use crate::{bytes, lnd};
use anyhow::{Result, ensure};

const DATA: usize = 0x14;
const CIPHER: usize = 0x10;
const TAIL_BIAS: u32 = 0x0753_4682;
const KEY_BIAS: u32 = 0x0378_6425;

fn decrypt(data: &[u8]) -> Result<Vec<u8>> {
    let end = data.len() - 4;
    let key_at = bytes::u32(data, end)?.wrapping_sub(TAIL_BIAS);
    let mut out = data[..end].to_vec();
    if key_at == 0 {
        return Ok(out);
    }
    let key_at = key_at as usize;
    ensure!(
        (CIPHER..end).contains(&key_at),
        "CPS key offset {key_at:#x} is outside the data"
    );
    let mut key = bytes::u32(data, key_at)?
        .wrapping_add(key_at as u32)
        .wrapping_add(KEY_BIAS);
    for at in (CIPHER..end).step_by(4) {
        if at != key_at {
            // The last word may reach into the trailer.
            let value = bytes::u32(data, at)?
                .wrapping_sub(key)
                .wrapping_sub(data.len() as u32);
            let len = (end - at).min(4);
            out[at..at + len].copy_from_slice(&value.to_le_bytes()[..len]);
        }
        key = key.wrapping_mul(0x41c6_4e6d).wrapping_add(0x9b06);
    }
    Ok(out)
}

/// Decrypts and unpacks a `CPS` file to the `PRT` inside.
pub fn unpack(data: &[u8]) -> Result<Vec<u8>> {
    ensure!(data.starts_with(b"CPS\0"), "not a CPS image");
    ensure!(data.len() >= DATA + 4, "truncated CPS image");
    ensure!(
        bytes::u32(data, 4)? as usize == data.len(),
        "CPS size field differs from the file"
    );
    let version = bytes::u16(data, 8)?;
    ensure!(version == 0x66, "unknown CPS version {version:#x}");
    let method = bytes::u16(data, 0xa)?;
    let size = bytes::u32(data, 0xc)? as usize;
    let plain = decrypt(data)?;
    let image = match method & 0xff {
        0 => bytes::slice(&plain, DATA, size)?.to_vec(),
        method if method & 1 != 0 => lnd::unpack(&plain[DATA..], size)?,
        method => anyhow::bail!("CPS compression method {method:#x} is not implemented"),
    };
    ensure!(
        image.starts_with(b"PRT\0"),
        "CPS image does not decrypt to a PRT image"
    );
    Ok(image)
}
