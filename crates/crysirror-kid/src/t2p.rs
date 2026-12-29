// SPDX-License-Identifier: MPL-2.0
//! `T2P` images of the PS2/PSP releases: `TIM2` pictures, LZSS-packed in the archive.
//!
//! After a 16-byte file header comes one picture header of 48 bytes, then either
//! top-down RGBA rows whose alpha runs to 128, or a wrapped PNG.

use crate::{bip::Png, bytes};
use anyhow::{Result, ensure};

const PICTURE: usize = 0x10;
const PIXELS: usize = 0x40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picture<'a> {
    Rgba {
        width: u16,
        height: u16,
        data: Vec<u8>,
    },
    Png(Png<'a>),
}

/// Reads an unpacked `T2P` file.
pub fn decode(data: &[u8]) -> Result<Picture<'_>> {
    ensure!(data.starts_with(b"TIM2"), "not a T2P image");
    let body = bytes::slice(data, PIXELS, data.len().saturating_sub(PIXELS))?;
    if body.starts_with(b"PNGFILE") {
        return Ok(Picture::Png(Png::read(body)?));
    }
    let size = bytes::u32(data, PICTURE)? as usize;
    ensure!(
        size == data.len() - PICTURE,
        "T2P picture size differs from the file"
    );
    let (width, height) = (bytes::u16(data, 0x24)?, bytes::u16(data, 0x26)?);
    let expected = usize::from(width) * usize::from(height) * 4;
    ensure!(
        expected > 0 && body.len() == expected,
        "T2P image is not 32-bit {width}x{height}"
    );
    let mut data = body.to_vec();
    for pixel in data.chunks_exact_mut(4) {
        pixel[3] = pixel[3].saturating_mul(2);
    }
    Ok(Picture::Rgba {
        width,
        height,
        data,
    })
}
