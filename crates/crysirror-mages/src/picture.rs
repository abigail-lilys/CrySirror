// SPDX-License-Identifier: MPL-2.0
//! Picture files: DDS, PNG and the like through the shared decoders, and the
//! consoles' plain format.
//!
//! Plain: `u16` width and height, `u32` mode, then pixels. Mode 8 has a palette of 256
//! BGRA colors before them, 32 is ARGB, and 0x10008 and 0x20008 hold opacity alone.

use crate::bytes::{slice, u16, u32};
use anyhow::{Context, Result, ensure};
use crysirror_image::{ImageSurface, decode_standard};

const PLAIN: [u32; 4] = [8, 32, 0x1_0008, 0x2_0008];
const HEADER: usize = 8;

/// The mode of a picture in the plain format whose size fits its header.
pub fn plain_mode(data: &[u8]) -> Option<u32> {
    let mode = u32(data, 4).ok().filter(|mode| PLAIN.contains(mode))?;
    let count = usize::from(u16(data, 0).ok()?) * usize::from(u16(data, 2).ok()?);
    let pixels = match mode {
        8 => 1024 + count,
        32 => 4 * count,
        _ => count,
    };
    (count > 0 && data.len() >= HEADER + pixels).then_some(mode)
}

/// Width and height without decoding the pixels where the header tells.
pub fn size(data: &[u8]) -> Result<[u32; 2]> {
    if data.starts_with(b"DDS ") {
        return Ok([u32(data, 16)?, u32(data, 12)?]);
    }
    if PLAIN.contains(&u32(data, 4)?) {
        return Ok([u16(data, 0)?.into(), u16(data, 2)?.into()]);
    }
    let image = decode(data)?;
    Ok([image.width, image.height])
}

pub fn decode(data: &[u8]) -> Result<ImageSurface> {
    let mode = u32(data, 4)?;
    if data.starts_with(b"DDS ") && u32(data, 84)? == 0 {
        return uncompressed_dds(data);
    }
    if data.starts_with(b"DDS ") || !PLAIN.contains(&mode) {
        return decode_standard(data).context("picture format");
    }
    let [width, height] = [u16(data, 0)?, u16(data, 2)?].map(u32::from);
    ensure!(width > 0 && height > 0, "picture without a size");
    let count = width as usize * height as usize;
    let rgba = match mode {
        8 => {
            let palette = slice(data, HEADER, 1024)?;
            let pixels = slice(data, HEADER + 1024, count)?;
            pixels
                .iter()
                .flat_map(|index| {
                    let color = &palette[4 * usize::from(*index)..][..4];
                    [color[2], color[1], color[0], color[3]]
                })
                .collect()
        }
        32 => slice(data, HEADER, 4 * count)?
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[1], pixel[2], pixel[3], pixel[0]])
            .collect(),
        _ => slice(data, HEADER, count)?
            .iter()
            .flat_map(|opacity| [255, 255, 255, *opacity])
            .collect(),
    };
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

/// A DDS file whose pixels are numbers with a bit mask per channel, of 24 bits too,
/// which the shared decoder leaves out.
fn uncompressed_dds(data: &[u8]) -> Result<ImageSurface> {
    let [height, width, stride] = [u32(data, 12)?, u32(data, 16)?, u32(data, 88)? / 8];
    ensure!((1..=4).contains(&stride), "DDS pixels of {stride} bytes");
    ensure!(
        (1..=8192).contains(&width) && (1..=8192).contains(&height),
        "DDS size"
    );
    let mut masks = [0; 4];
    for (index, mask) in masks.iter_mut().enumerate() {
        *mask = u32(data, 92 + 4 * index)?;
    }
    // The alpha mask only counts with its flag.
    if u32(data, 80)? & 1 == 0 {
        masks[3] = 0;
    }
    let count = width as usize * height as usize;
    let pixels = slice(data, 128, count * stride as usize)?;
    let mut rgba = Vec::with_capacity(4 * count);
    for pixel in pixels.chunks_exact(stride as usize) {
        let value = pixel
            .iter()
            .rev()
            .fold(0u32, |value, byte| value << 8 | u32::from(*byte));
        for (channel, mask) in masks.into_iter().enumerate() {
            rgba.push(if mask == 0 {
                if channel == 3 { 255 } else { 0 }
            } else {
                let shift = mask.trailing_zeros();
                let part = u64::from((value & mask) >> shift);
                (part * 255 / u64::from(mask >> shift)) as u8
            });
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

/// A mask as gray: its opacity, or its lightness when it is opaque throughout.
pub fn mask(mut image: ImageSurface) -> ImageSurface {
    let opaque = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 255);
    for pixel in image.rgba.as_chunks_mut::<4>().0 {
        let value = if opaque {
            let (low, high) = pixel[..3].iter().fold((255, 0), |(low, high), part| {
                (*part.min(&low), *part.max(&high))
            });
            (u16::from(low) + u16::from(high)).div_ceil(2) as u8
        } else {
            pixel[3]
        };
        pixel.copy_from_slice(&[value, value, value, 255]);
    }
    image
}
