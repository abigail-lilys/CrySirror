// SPDX-License-Identifier: MPL-2.0
//! YU-RIS `.ymv` frame movies (`YSMV`, written by the SDK's YSYmv tool from
//! numbered images). Layout from the 0.555 loader (`0x458730`) and frame
//! decoder (`0x45891c`, alpha `0x458e80`):
//!
//! ```text
//! 0x00 "YSMV"  u32 version, then dwords:
//! 2 frame count n, 3 alpha flag (1: frames carry an alpha JPEG),
//! 4 width, 5 height, 6 frames per second, 7 reserved
//! 0x20 u32 offset[n]  u32 color_size[n]  u32 alpha_size[n]
//! ```
//!
//! Each frame is a baseline JPEG (colour) followed by a greyscale JPEG
//! (alpha) at `offset[i]`; both are obfuscated by XOR with
//! `(byte index & 15) + 16`, counted from the start of each part.
use crate::{ImageSurface, decode_standard, rgba_len};
use anyhow::{Context, Result, ensure};

pub struct Ymv {
    data: Vec<u8>,
    pub frames: u32,
    pub alpha: bool,
    pub size: [u32; 2],
    pub fps: u32,
    table: Vec<[u32; 3]>,
}

fn dword(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).context("truncated YMV")?.try_into()?))
}

impl Ymv {
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        ensure!(data.starts_with(b"YSMV"), "not a YMV movie");
        let frames = dword(&data, 8)?;
        let alpha = dword(&data, 12)? == 1;
        let size = [dword(&data, 16)?, dword(&data, 20)?];
        let fps = dword(&data, 24)?;
        ensure!((1..=100_000).contains(&frames), "YMV frame count {frames}");
        ensure!(size.iter().all(|v| (1..=8192).contains(v)), "YMV size {size:?}");
        let n = frames as usize;
        let mut table = Vec::with_capacity(n);
        for i in 0..n {
            let entry = [dword(&data, 0x20 + 4 * i)?, dword(&data, 0x20 + 4 * (n + i))?, dword(&data, 0x20 + 4 * (2 * n + i))?];
            let end = u64::from(entry[0]) + u64::from(entry[1]) + if alpha { u64::from(entry[2]) } else { 0 };
            ensure!(end <= data.len() as u64, "YMV frame {i} outside the file");
            table.push(entry);
        }
        Ok(Self { data, frames, alpha, size, fps, table })
    }

    fn part(&self, at: u32, len: u32) -> Vec<u8> {
        let at = at as usize;
        self.data[at..at + len as usize].iter().enumerate().map(|(i, b)| b ^ ((i as u8 & 15) + 16)).collect()
    }

    /// Frame `index` (clamped to the last frame, like `0x458874`) as
    /// straight RGBA; without alpha the frame is opaque.
    pub fn frame(&self, index: i64) -> Result<ImageSurface> {
        let i = index.clamp(0, i64::from(self.frames) - 1) as usize;
        let [offset, color, alpha] = self.table[i];
        let mut image = decode_standard(&self.part(offset, color)).with_context(|| format!("YMV frame {i} colour"))?;
        ensure!(rgba_len(image.width, image.height)? == image.rgba.len(), "YMV frame layout");
        for p in image.rgba.chunks_exact_mut(4) {
            p[3] = 255;
        }
        if self.alpha && alpha > 0 {
            let mask = decode_standard(&self.part(offset + color, alpha)).with_context(|| format!("YMV frame {i} alpha"))?;
            ensure!([mask.width, mask.height] == [image.width, image.height], "YMV alpha size");
            for (p, m) in image.rgba.chunks_exact_mut(4).zip(mask.rgba.chunks_exact(4)) {
                p[3] = m[0];
            }
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obfuscate(b: &[u8]) -> Vec<u8> {
        b.iter().enumerate().map(|(i, b)| b ^ ((i as u8 & 15) + 16)).collect()
    }

    #[test]
    fn frames_decode_with_alpha() {
        let color = crate::encode_png(&ImageSurface { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 255] }).unwrap();
        let alpha = crate::encode_png(&ImageSurface { width: 2, height: 1, rgba: vec![10, 10, 10, 255, 200, 200, 200, 255] }).unwrap();
        let mut b = b"YSMV".to_vec();
        for v in [1u32, 1, 1, 2, 1, 24, 0] {
            b.extend(v.to_le_bytes());
        }
        let offset = 0x20 + 12;
        for v in [offset as u32, color.len() as u32, alpha.len() as u32] {
            b.extend(v.to_le_bytes());
        }
        b.extend(obfuscate(&color));
        b.extend(obfuscate(&alpha));
        let m = Ymv::parse(b).unwrap();
        assert_eq!((m.frames, m.alpha, m.size, m.fps), (1, true, [2, 1], 24));
        let f = m.frame(5).unwrap();
        assert_eq!(f.rgba, [255, 0, 0, 10, 0, 0, 255, 200]);
    }
}
