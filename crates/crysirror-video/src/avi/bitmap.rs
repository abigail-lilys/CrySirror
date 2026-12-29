// SPDX-License-Identifier: MPL-2.0
//! Video-for-Windows DIB packets and Microsoft RLE and Video 1 delta frames.
//! BITMAPINFOHEADER, AVIPALCHANGE and the RLE escape codes follow
//! https://learn.microsoft.com/windows/win32/gdi/bitmap-compression
//! and https://learn.microsoft.com/windows/win32/directshow/avi-riff-file-reference
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    Dib,
    Rle,
    Video1,
}
type Pixel = [u8; 4];

pub(super) struct Bitmap {
    width: usize,
    height: usize,
    top_down: bool,
    bits: usize,
    palette: Vec<Pixel>,
    masks: [u32; 3],
    // Delta skips preserve indices from the previous picture, including across
    // palette changes. No reference storage is needed by full DIB pictures.
    reference: Vec<u8>,
    encoding: Encoding,
}

impl Bitmap {
    pub fn new(format: &[u8], [w, h]: [u32; 2], encoding: Encoding) -> Result<Self> {
        crysirror_image::rgba_len(w, h)?;
        ensure!(format.len() >= 40, "short AVI bitmap format");
        let word = |i: usize| u32::from_le_bytes(format[i..i + 4].try_into().unwrap());
        let header = word(0) as usize;
        ensure!(
            (40..=format.len()).contains(&header) && format[12..14] == [1, 0],
            "AVI bitmap header or planes"
        );
        let top_down = (word(8) as i32) < 0;
        let bits = u16::from_le_bytes(format[14..16].try_into()?) as usize;
        let mut masks = [0x7c00, 0x03e0, 0x001f];
        if encoding == Encoding::Video1 {
            ensure!(
                !top_down && matches!(bits, 8 | 16) && w % 4 == 0 && h % 4 == 0,
                "AVI Video 1 bitmap format"
            );
        } else if encoding == Encoding::Rle {
            ensure!(!top_down && matches!(bits, 4 | 8), "AVI RLE bitmap format");
        } else if word(16) == 3 {
            ensure!(
                matches!(bits, 16 | 32) && format.len() >= 52,
                "AVI bitfields format"
            );
            masks = [word(40), word(44), word(48)];
            let mut used = 0;
            for mask in masks {
                ensure!(
                    mask != 0 && (mask & used) == 0 && (bits == 32 || mask <= 0xffff),
                    "AVI invalid channel masks"
                );
                let n = mask >> mask.trailing_zeros();
                ensure!(n & n.wrapping_add(1) == 0, "AVI discontinuous channel mask");
                used |= mask;
            }
        } else {
            ensure!(
                matches!(bits, 1 | 4 | 8 | 16 | 24 | 32),
                "unsupported AVI DIB depth {bits}"
            );
            if bits == 32 {
                masks = [0xff0000, 0xff00, 0xff];
            }
        }
        let mut palette = Vec::new();
        if bits <= 8 {
            let n = match word(32) {
                0 => 1usize << bits,
                n => n as usize,
            };
            ensure!(n <= 1usize << bits, "AVI colour count");
            let table = format
                .get(header..header + 4 * n)
                .context("truncated AVI palette")?;
            palette.extend(table.chunks_exact(4).map(|p| [p[2], p[1], p[0], 255]));
        }
        Ok(Self {
            width: w as usize,
            height: h as usize,
            top_down,
            bits,
            palette,
            masks,
            reference: Vec::new(),
            encoding,
        })
    }
    pub fn palette_change(&mut self, data: &[u8]) -> Result<()> {
        ensure!(data.len() >= 4, "short AVI palette change");
        let start = data[0] as usize;
        let count = if data[1] == 0 { 256 } else { data[1] as usize };
        ensure!(
            data.len() == 4 + 4 * count && start + count <= self.palette.len(),
            "invalid AVI palette change"
        );
        for (dest, src) in self.palette[start..start + count]
            .iter_mut()
            .zip(data[4..].chunks_exact(4))
        {
            *dest = [src[0], src[1], src[2], 255];
        }
        Ok(())
    }
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let (w, h) = (self.width, self.height);
        let pitch = (w * self.bits).div_ceil(32) * 4;
        let bytes = if self.encoding == Encoding::Video1 {
            self.reference.resize(pitch * h, 0);
            self.video1(bytes)?;
            self.reference.as_slice()
        } else if self.encoding == Encoding::Rle {
            self.reference.resize(w * h, 0);
            self.rle(bytes)?;
            self.reference.as_slice()
        } else {
            ensure!(bytes.len() == pitch * h, "unexpected AVI DIB packet size");
            bytes
        };
        let mut output = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let row = if self.top_down { y } else { h - 1 - y };
            if self.encoding == Encoding::Rle {
                for &index in &bytes[row * w..(row + 1) * w] {
                    output.extend_from_slice(
                        self.palette
                            .get(index as usize)
                            .context("AVI RLE colour index")?,
                    );
                }
                continue;
            }
            let data = &bytes[row * pitch..(row + 1) * pitch];
            for x in 0..w {
                let pixel = match self.bits {
                    1 | 4 | 8 => {
                        let bit = x * self.bits;
                        let idx = (data[bit / 8] >> (8 - self.bits - bit % 8))
                            & (255u8 >> (8 - self.bits));
                        *self
                            .palette
                            .get(idx as usize)
                            .context("AVI DIB colour index")?
                    }
                    24 => [data[x * 3 + 2], data[x * 3 + 1], data[x * 3], 255],
                    32 if self.masks == [0xff0000, 0xff00, 0xff] => {
                        [data[x * 4 + 2], data[x * 4 + 1], data[x * 4], 255]
                    }
                    _ => {
                        let value = if self.bits == 16 {
                            u16::from_le_bytes(data[x * 2..x * 2 + 2].try_into()?) as u32
                        } else {
                            u32::from_le_bytes(data[x * 4..x * 4 + 4].try_into()?)
                        };
                        let [r, g, b] = self.masks.map(|mask| {
                            let shift = mask.trailing_zeros();
                            let max = u64::from(mask >> shift);
                            let n = u64::from((value & mask) >> shift);
                            ((n * 255 + max / 2) / max) as u8
                        });
                        [r, g, b, 255]
                    }
                };
                output.extend_from_slice(&pixel);
            }
        }
        Ok(output)
    }
    // Block format reference: Mike Melanson, https://multimedia.cx/video1.txt
    // Keep bottom-up palette indices / RGB555 words so skips and palette
    // changes use the same row conversion as complete bitmap frames.
    fn video1(&mut self, mut data: &[u8]) -> Result<()> {
        let across = self.width / 4;
        let blocks = across * (self.height / 4);
        let stride = self.bits / 8;
        let mut block = 0;
        while block < blocks {
            let (&[lo, hi], tail) = data
                .split_first_chunk::<2>()
                .context("short Video 1 opcode")?;
            data = tail;
            let flags = u16::from_le_bytes([lo, hi]);
            if (0x84..=0x87).contains(&hi) {
                let skip = (flags & 1023) as usize;
                ensure!(skip > 0 && skip <= blocks - block, "Video 1 block skip");
                block += skip;
                continue;
            }
            let mut colors = [0u16; 8];
            let eight = if stride == 1 {
                hi >= 0x90
            } else {
                hi < 0x80 && data.get(1).is_some_and(|b| *b & 0x80 != 0)
            };
            if hi < 0x80 || eight {
                let count = if eight { 8 } else { 2 };
                let n = count * stride;
                ensure!(data.len() >= n, "short Video 1 colour table");
                for (dst, src) in colors.iter_mut().zip(data[..n].chunks_exact(stride)) {
                    *dst = if stride == 1 {
                        u16::from(src[0])
                    } else {
                        u16::from_le_bytes([src[0], src[1]])
                    };
                }
                data = &data[n..];
            } else {
                colors.fill(flags);
            }
            let origin = (block / across) * 4 * self.width + (block % across) * 4;
            for i in 0..16 {
                let (x, y) = (i % 4, i / 4);
                let pair = if eight { (y / 2) * 4 + (x / 2) * 2 } else { 0 };
                let index = pair + usize::from((flags >> i) & 1 == 0);
                let dest = (origin + y * self.width + x) * stride;
                self.reference[dest..dest + stride]
                    .copy_from_slice(&colors[index].to_le_bytes()[..stride]);
            }
            block += 1;
        }
        ensure!(data.is_empty() || data == [0, 0], "trailing Video 1 data");
        Ok(())
    }
    fn rle(&mut self, mut data: &[u8]) -> Result<()> {
        let (mut x, mut y) = (0usize, 0usize);
        let (w, h) = (self.width, self.height);
        loop {
            let (&[count, code], rest) = data
                .split_first_chunk::<2>()
                .context("truncated AVI RLE opcode")?;
            data = rest;
            match (count, code) {
                (0, 0) => {
                    ensure!(y < h, "AVI RLE excess scanline");
                    y += 1;
                    x = 0;
                }
                (0, 1) => return Ok(()),
                (0, 2) => {
                    let (&[dx, dy], rest) = data
                        .split_first_chunk::<2>()
                        .context("truncated AVI RLE delta")?;
                    data = rest;
                    x += usize::from(dx);
                    y += usize::from(dy);
                    ensure!(x <= w && y < h, "AVI RLE delta outside frame");
                }
                _ => {
                    let absolute = count == 0;
                    let n = usize::from(if absolute { code } else { count });
                    ensure!(y < h && x + n <= w, "AVI RLE run outside frame");
                    let padded = (n * self.bits).div_ceil(16) * 2;
                    if absolute {
                        ensure!(data.len() >= padded, "truncated AVI RLE literals");
                    }
                    for i in 0..n {
                        let value = if absolute {
                            data[i * self.bits / 8]
                        } else {
                            code
                        };
                        self.reference[y * w + x + i] = if self.bits == 8 {
                            value
                        } else if i % 2 == 0 {
                            value >> 4
                        } else {
                            value & 15
                        };
                    }
                    if absolute {
                        data = &data[padded..];
                    }
                    x += n;
                }
            }
        }
    }
}
