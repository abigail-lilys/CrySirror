// SPDX-License-Identifier: MPL-2.0
//! `PRT` bitmaps: 8-bit palette or 24-bit BGR rows, bottom-up and padded to four
//! bytes, optionally followed by a top-down 8-bit alpha plane.

use crate::bytes::{self, MAX_UNPACKED};
use anyhow::{Result, bail, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Placement stored by version 0x66 images; `offset[0]` is the left edge inside an
    /// image of `base_width`.
    pub offset: [i32; 2],
    pub base_width: u32,
    pub has_alpha: bool,
    pub rgba: Vec<u8>,
}

pub fn decode(data: &[u8]) -> Result<Image> {
    ensure!(data.starts_with(b"PRT\0"), "not a PRT image");
    let version = bytes::u16(data, 4)?;
    ensure!(
        matches!(version, 0x65 | 0x66),
        "unknown PRT version {version:#x}"
    );
    let bits = bytes::u16(data, 6)?;
    let palette_at = usize::from(bytes::u16(data, 8)?);
    let pixels_at = usize::from(bytes::u16(data, 0xa)?);
    let mut width = u32::from(bytes::u16(data, 0xc)?);
    let mut height = u32::from(bytes::u16(data, 0xe)?);
    let base_width = width;
    let has_alpha = bytes::u32(data, 0x10)? != 0;
    let mut offset = [0; 2];
    if version == 0x66 {
        offset = [
            bytes::u32(data, 0x14)? as i32,
            bytes::u32(data, 0x18)? as i32,
        ];
        let wide = [bytes::u32(data, 0x1c)?, bytes::u32(data, 0x20)?];
        width = if wide[0] != 0 { wide[0] } else { width };
        height = if wide[1] != 0 { wide[1] } else { height };
    }
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_UNPACKED as u64 / 4,
        "invalid PRT size {width}x{height}"
    );
    let (w, h) = (width as usize, height as usize);
    let bytes_per_pixel = match bits {
        8 => 1,
        24 => 3,
        _ => bail!("PRT with {bits} bits per pixel is not implemented"),
    };
    let stride = (w * bytes_per_pixel).next_multiple_of(4);
    let color = bytes::slice(data, pixels_at, stride * h)?;
    let alpha = if has_alpha {
        Some(bytes::slice(data, pixels_at + stride * h, w * h)?)
    } else {
        None
    };
    let palette = if bits == 8 {
        Some(bytes::slice(data, palette_at, 0x400)?)
    } else {
        None
    };
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &color[(h - 1 - y) * stride..];
        let alpha_row = alpha.map(|plane| &plane[y * w..]);
        for x in 0..w {
            let bgr = match palette {
                Some(palette) => &palette[usize::from(row[x]) * 4..],
                None => &row[x * 3..],
            };
            rgba.extend([bgr[2], bgr[1], bgr[0], alpha_row.map_or(255, |row| row[x])]);
        }
    }
    Ok(Image {
        width,
        height,
        offset,
        base_width,
        has_alpha,
        rgba,
    })
}

/// What *Ever17*'s program reads from a `PRT` header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u16,
    pub bits: u16,
    pub palette_at: usize,
    pub pixels_at: usize,
    /// The surface's size.
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    /// Of version 0x66 pictures whose pixels cover only part of the surface: where
    /// they start and their size.
    pub placed: Option<([u32; 2], [u32; 2])>,
}

/// The header as `0x42c060` reads it: the alpha flag is the `u16` at 0x10, and the
/// pixels are placed when their offset is not 0 or a size of theirs that is not 0
/// differs from the surface's.
pub fn header(data: &[u8]) -> Result<Header> {
    ensure!(data.starts_with(b"PRT\0"), "not a PRT image");
    let version = bytes::u16(data, 4)?;
    let width = u32::from(bytes::u16(data, 0xc)?);
    let height = u32::from(bytes::u16(data, 0xe)?);
    let mut placed = None;
    if version >= 0x66 {
        let at = [bytes::u32(data, 0x14)?, bytes::u32(data, 0x18)?];
        let size = [bytes::u32(data, 0x1c)?, bytes::u32(data, 0x20)?];
        let differs = |own: u32, whole: u32| own != whole && own != 0;
        if at != [0, 0] || differs(size[0], width) || differs(size[1], height) {
            placed = Some((at, size));
        }
    }
    Ok(Header {
        version,
        bits: bytes::u16(data, 6)?,
        palette_at: usize::from(bytes::u16(data, 8)?),
        pixels_at: usize::from(bytes::u16(data, 0xa)?),
        width,
        height,
        has_alpha: bytes::u16(data, 0x10)? != 0,
        placed,
    })
}

/// A 32-bit surface, words `0xAARRGGBB` row by row from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

fn row_bytes(bits: u16, width: usize) -> Result<usize> {
    Ok(match bits {
        8 => width.next_multiple_of(4),
        24 => (3 * width).next_multiple_of(4),
        _ => bail!("PRT with {bits} bits per pixel is not read by the program"),
    })
}

/// A picture as `0x42c060` keeps it. Colour words have alpha 0 (`0x40ec30`, `0x40ec90`)
/// until the alpha plane, read from `0x24` (`0x424` with a palette) after the colour
/// rows, sets it. Placed pixels go to their place in a surface of the header's size,
/// which 24-bit pictures first fill with `0x0000ff00` when `green` is set (`0x42c060`
/// and `0x42c680` do, `0x42ce40` does not).
pub fn words(data: &[u8], green: bool) -> Result<Words> {
    let header = header(data)?;
    let (surface_w, surface_h) = (header.width as usize, header.height as usize);
    ensure!(
        surface_w > 0 && surface_h > 0 && surface_w * surface_h <= MAX_UNPACKED / 4,
        "invalid PRT size {surface_w}x{surface_h}"
    );
    let (at, [w, h], fill) = match header.placed {
        Some((at, size)) => {
            let fill = green && header.bits != 8;
            (at.map(|v| v as usize), size.map(|v| v as usize), fill)
        }
        None => ([0, 0], [surface_w, surface_h], false),
    };
    ensure!(
        at[0] + w <= surface_w && at[1] + h <= surface_h && w > 0 && h > 0,
        "PRT pixels at {at:?} of {w}x{h} leave the {surface_w}x{surface_h} surface"
    );
    let mut pixels = vec![if fill { 0x0000_ff00 } else { 0 }; surface_w * surface_h];
    let stride = row_bytes(header.bits, w)?;
    let color = bytes::slice(data, header.pixels_at, stride * h)?;
    let palette = if header.bits == 8 {
        Some(bytes::slice(data, header.palette_at, 0x400)?)
    } else {
        None
    };
    for y in 0..h {
        let row = &color[(h - 1 - y) * stride..];
        let out = &mut pixels[(at[1] + y) * surface_w + at[0]..][..w];
        for (x, out) in out.iter_mut().enumerate() {
            let bgr = match palette {
                Some(palette) => &palette[usize::from(row[x]) * 4..],
                None => &row[x * 3..],
            };
            *out = u32::from_le_bytes([bgr[0], bgr[1], bgr[2], 0]);
        }
    }
    if header.has_alpha {
        // Also for version 0x65 headers, whose colour rows start at 0x14: their alpha
        // is then read 16 pixels on, and the last 16 bytes come from the zeroed slack
        // of the unpacked file's buffer (`0x411940` allocates 16 bytes more).
        let start = 0x24 + if header.bits == 8 { 0x400 } else { 0 } + stride * h;
        let end = start + w * h;
        ensure!(
            end <= data.len() + 16,
            "PRT alpha plane ends at {end:#x}, past the {:#x} bytes",
            data.len()
        );
        let mut alpha = data.get(start..).unwrap_or_default().to_vec();
        alpha.resize(w * h, 0);
        for y in 0..h {
            let out = &mut pixels[(at[1] + y) * surface_w + at[0]..][..w];
            for (out, value) in out.iter_mut().zip(&alpha[y * w..][..w]) {
                *out = *out & 0xff_ffff | u32::from(*value) << 24;
            }
        }
    }
    Ok(Words {
        width: header.width,
        height: header.height,
        pixels,
    })
}

/// A picture as `0x42ccb0` keeps it for the mask surface: the header's size in an 8-bit
/// surface whose rows are the stored bytes, top row first, `stride` bytes apart. The
/// bit depth is not looked at.
pub fn plane(data: &[u8]) -> Result<(u32, u32, usize, Vec<u8>)> {
    let header = header(data)?;
    let (w, h) = (header.width as usize, header.height as usize);
    ensure!(
        w > 0 && h > 0 && w * h <= MAX_UNPACKED,
        "invalid PRT size {w}x{h}"
    );
    let stride = w.next_multiple_of(4);
    let stored = bytes::slice(data, header.pixels_at, stride * h)?;
    let mut bytes = Vec::with_capacity(stride * h);
    for y in (0..h).rev() {
        bytes.extend_from_slice(&stored[y * stride..][..stride]);
    }
    Ok((header.width, header.height, stride, bytes))
}
