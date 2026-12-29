// SPDX-License-Identifier: MPL-2.0
//! Pictures (`TGA`, `BMP`), masks (`BMP`) and colour curves (`AMP`).

use crate::bytes::{self, slice};
use anyhow::{Context, Result, bail, ensure};

/// Straight RGBA, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const MAX_SIDE: usize = 16384;
/// Room for the largest font sheet, and for a picture of four screens.
const MAX_PIXELS: usize = 1 << 25;

impl Image {
    fn check(width: usize, height: usize) -> Result<usize> {
        ensure!(
            (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height),
            "Leaf image of {width}x{height}"
        );
        let pixels = width * height;
        ensure!(pixels <= MAX_PIXELS, "Leaf image of {width}x{height}");
        Ok(pixels)
    }

    /// Takes a colour away.
    pub fn cut(&mut self, key: [u8; 3]) {
        for pixel in self.rgba.chunks_exact_mut(4) {
            if pixel[..3] == key {
                pixel.fill(0);
            }
        }
    }

    /// Changes every pixel that shows, by curves for red, green and blue.
    pub fn grade(&mut self, curves: &Curves) {
        for pixel in self.rgba.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            for (value, curve) in pixel.iter_mut().zip(&curves.0) {
                let new = u32::from(curve[usize::from(*value)]);
                *value = match alpha {
                    0 => *value,
                    255 => new as u8,
                    _ => ((new * alpha + u32::from(*value) * (255 - alpha)) >> 8) as u8,
                };
            }
        }
    }
}

/// Orders pixels that a file stores in its own direction.
fn orient(
    width: usize,
    height: usize,
    down: bool,
    right: bool,
    mut pixel: impl FnMut(usize) -> [u8; 4],
) -> Image {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = if down { y } else { height - 1 - y };
        for x in 0..width {
            let column = if right { x } else { width - 1 - x };
            rgba.extend(pixel(row * width + column));
        }
    }
    Image {
        width: width as u32,
        height: height as u32,
        rgba,
    }
}

/// Uncompressed and run-length `TGA`, with a palette, true colour or grey.
///
/// The character pictures leave the pixel size 0; their data says what it is.
pub fn tga(data: &[u8]) -> Result<Image> {
    let head = slice(data, 0, 18)?;
    let (kind, runs) = match head[2] {
        kind @ 1..=3 => (kind, false),
        kind @ 9..=11 => (kind - 8, true),
        kind => bail!("TGA of type {kind}"),
    };
    let half = |at| bytes::u16(head, at).map(usize::from);
    let (width, height) = (half(12)?, half(14)?);
    let pixels = Image::check(width, height)?;
    let palette_at = 18 + usize::from(head[0]);
    let (first, colors, color_bits) = (half(3)?, half(5)?, usize::from(head[7]));
    let color_size = color_bits.div_ceil(8);
    let palette = if head[1] == 0 {
        &[][..]
    } else {
        ensure!(
            matches!(color_size, 2..=4),
            "TGA palette of {color_bits} bits"
        );
        slice(data, palette_at, colors * color_size)?
    };
    let body = &data[palette_at + palette.len()..];
    let bits = match (head[16], kind) {
        (0, 1 | 3) => 8,
        (0, _) if !runs && body.len() >= pixels * 4 => 32,
        (0, _) if !runs => 24,
        (bits, _) => usize::from(bits),
    };
    let size = bits.div_ceil(8);
    let known = match kind {
        2 => matches!(bits, 15 | 16 | 24 | 32),
        _ => bits == 8,
    };
    ensure!(known, "TGA of type {kind} with {bits} bits");
    ensure!(
        kind != 1 || !palette.is_empty(),
        "TGA palette image without a palette"
    );

    let unpacked;
    let body = if runs {
        unpacked = unpack_runs(body, pixels, size)?;
        &unpacked
    } else {
        slice(body, 0, pixels * size)?
    };
    let color = |raw: &[u8]| match *raw {
        [b, g, r] => [r, g, b, 255],
        [b, g, r, a] => [r, g, b, a],
        [low, high] => {
            let value = u16::from_le_bytes([low, high]);
            let five = |shift: u16| {
                let part = (value >> shift & 31) as u8;
                part << 3 | part >> 2
            };
            [five(10), five(5), five(0), 255]
        }
        _ => [0; 4],
    };
    let image = orient(
        width,
        height,
        head[17] & 0x20 != 0,
        head[17] & 0x10 == 0,
        |at| {
            let raw = &body[at * size..][..size];
            match kind {
                1 => {
                    let index = usize::from(raw[0]).checked_sub(first);
                    let entry = index.and_then(|index| palette.get(index * color_size..));
                    let entry = entry.and_then(|entry| entry.get(..color_size));
                    entry.map_or([0; 4], color)
                }
                3 => [raw[0], raw[0], raw[0], 255],
                _ => color(raw),
            }
        },
    );
    Ok(image)
}

fn unpack_runs(body: &[u8], pixels: usize, size: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(pixels * size);
    let mut at = 0;
    while out.len() < pixels * size {
        let head = *body.get(at).context("TGA data is cut off")?;
        let count = usize::from(head & 0x7f) + 1;
        at += 1;
        if head & 0x80 != 0 {
            out.extend(slice(body, at, size)?.repeat(count));
            at += size;
        } else {
            out.extend(slice(body, at, count * size)?);
            at += count * size;
        }
    }
    out.truncate(pixels * size);
    Ok(out)
}

/// The brightness of a `BMP` as opaque grey.
pub fn mask(data: &[u8]) -> Result<Image> {
    let mut image = bmp(data)?;
    for pixel in image.rgba.chunks_exact_mut(4) {
        let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(u32::from);
        let grey = ((r * 299 + g * 587 + b * 114 + 500) / 1000) as u8;
        pixel[..3].fill(grey);
    }
    Ok(image)
}

/// A `BMP` with a palette or in true colour, opaque.
pub fn bmp(data: &[u8]) -> Result<Image> {
    ensure!(data.starts_with(b"BM"), "not a BMP");
    let word = |at| bytes::u32(data, at);
    let (start, head) = (word(10)? as usize, word(14)? as usize);
    ensure!(head >= 40, "BMP header of {head} bytes");
    let width = word(18)? as i32;
    let height = word(22)? as i32;
    let (down, height) = (height < 0, height.unsigned_abs() as usize);
    let width = usize::try_from(width)?;
    let pixels = Image::check(width, height)?;
    let bits = bytes::u16(data, 28)?;
    let packing = word(30)?;
    let values = match (bits, packing) {
        (8, 0 | 1) => {
            let colors = match word(46)? as usize {
                0 => 256,
                colors => colors.min(256),
            };
            let palette = slice(data, 14 + head, colors * 4)?;
            let palette: Vec<_> = palette
                .chunks_exact(4)
                .map(|color| [color[2], color[1], color[0]])
                .collect();
            let body = data.get(start..).context("BMP data is cut off")?;
            let indices = if packing == 1 {
                unpack_rle8(body, width, height)?
            } else {
                rows(body, width, height, 1)?
            };
            debug_assert_eq!(indices.len(), pixels);
            let value = |index: &u8| palette.get(usize::from(*index)).copied();
            let values = indices.iter().map(value);
            values.map(Option::unwrap_or_default).collect::<Vec<_>>()
        }
        (24 | 32, 0) => {
            let size = usize::from(bits / 8);
            let body = data.get(start..).context("BMP data is cut off")?;
            let raw = rows(body, width, height, size)?;
            raw.chunks_exact(size).map(|p| [p[2], p[1], p[0]]).collect()
        }
        _ => bail!("BMP of {bits} bits with packing {packing}"),
    };
    Ok(orient(width, height, down, true, |at| {
        let [r, g, b] = values[at];
        [r, g, b, 255]
    }))
}

/// Joins rows that are padded to four bytes.
fn rows(body: &[u8], width: usize, height: usize, size: usize) -> Result<Vec<u8>> {
    let stride = (width * size).next_multiple_of(4);
    let mut out = Vec::with_capacity(width * height * size);
    for y in 0..height {
        out.extend(slice(body, y * stride, width * size)?);
    }
    Ok(out)
}

fn unpack_rle8(body: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; width * height];
    let (mut x, mut y, mut at) = (0, 0, 0);
    let mut put = |x: usize, y: usize, value: u8| {
        if x < width && y < height {
            out[y * width + x] = value;
        }
    };
    while y < height {
        let pair = slice(body, at, 2)?;
        at += 2;
        match (pair[0], usize::from(pair[1])) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => break,
            (0, 2) => {
                let step = slice(body, at, 2)?;
                (x, y) = (x + usize::from(step[0]), y + usize::from(step[1]));
                at += 2;
            }
            (0, count) => {
                for value in slice(body, at, count)? {
                    put(x, y, *value);
                    x += 1;
                }
                at += count.next_multiple_of(2);
            }
            (count, value) => {
                for _ in 0..count {
                    put(x, y, value as u8);
                    x += 1;
                }
            }
        }
    }
    Ok(out)
}

/// What each value of red, green and blue becomes.
#[derive(Clone, PartialEq, Eq)]
pub struct Curves([[u8; 256]; 3]);

impl std::fmt::Debug for Curves {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Curves")
    }
}

impl Curves {
    /// An `AMP` file: one curve for all, three for the channels, or a common one that
    /// follows three for the channels (and a fifth that nothing uses).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let table =
            |index: usize| -> Result<[u8; 256]> { Ok(slice(data, index * 256, 256)?.try_into()?) };
        Ok(Self(match data.len() {
            256 => [table(0)?; 3],
            768 => [table(0)?, table(1)?, table(2)?],
            1024 | 1280 => {
                let all = table(0)?;
                let through = |curve: [u8; 256]| curve.map(|value| all[usize::from(value)]);
                [through(table(1)?), through(table(2)?), through(table(3)?)]
            }
            size => bail!("AMP file of {size} bytes"),
        }))
    }
}
