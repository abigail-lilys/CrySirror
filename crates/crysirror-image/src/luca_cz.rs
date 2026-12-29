// SPDX-License-Identifier: MPL-2.0
//! LUCA System CZ images. Harmonia FHD Win64 RVAs 0x258F80 (header),
//! 0x2590F0 (planes and bands), 0x25A6D0 (inverse row filter).
use crate::{ImageSurface, rgba_len};
use anyhow::{Context, Result, ensure};
use crysirror_resource::luca_lzw::{self, Packing};

/// CZ type 3 (LB_EN) and type 4 (Harmonia FHD RVA 0x258C30). The visible
/// rectangle starts at texture pixel (0, 0) and excludes storage padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub origin: [i16; 2],
    pub visible: [u32; 2],
    pub canvas: [u32; 2],
}

/// Decode the stored canvas, including padding. A smaller logical rectangle
/// and its placement belong to the consuming sprite, not the pixel stream.
pub struct CzImage {
    size: [u32; 2],
    placement: Option<Placement>,
    pixels: Vec<u8>,
    palette: Option<Box<[u8; 1024]>>,
}

impl CzImage {
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Compact and font-specific headers need their own layout policy.
    pub fn placement(&self) -> Option<Placement> {
        self.placement
    }

    /// Large indexed fonts and credit rolls stay indexed. Expand only the
    /// rectangle needed by the client, under the standard surface budget.
    pub fn region(&self, [x, y]: [u32; 2], [width, height]: [u32; 2]) -> Result<ImageSurface> {
        let [w, h] = self.size;
        ensure!(
            x <= w && y <= h && width <= w - x && height <= h - y,
            "CZ region outside canvas"
        );
        let mut rgba = Vec::with_capacity(rgba_len(width, height)?);
        for row in y..y + height {
            let at = (row * w + x) as usize;
            let end = at + width as usize;
            if let Some(table) = &self.palette {
                for index in &self.pixels[at..end] {
                    let i = usize::from(*index) * 4;
                    rgba.extend_from_slice(&table[i..i + 4]);
                }
            } else {
                rgba.extend_from_slice(&self.pixels[4 * at..4 * end]);
            }
        }
        Ok(ImageSurface {
            width,
            height,
            rgba,
        })
    }

    /// Expand the stored index plane as an opaque grayscale rule. A mask
    /// sampler reads the byte directly, bypassing the sprite palette.
    pub fn index_mask(&self) -> Result<ImageSurface> {
        ensure!(self.palette.is_some(), "CZ mask needs an index plane");
        let [width, height] = self.size;
        let mut rgba = Vec::with_capacity(rgba_len(width, height)?);
        for &v in &self.pixels {
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        Ok(ImageSurface {
            width,
            height,
            rgba,
        })
    }

    pub fn into_surface(self) -> Result<ImageSurface> {
        let [width, height] = self.size;
        if self.palette.is_some() {
            self.region([0, 0], self.size)
        } else {
            Ok(ImageSurface {
                width,
                height,
                rgba: self.pixels,
            })
        }
    }

    pub fn decode(src: &[u8]) -> Result<Self> {
        ensure!(src.len() <= crate::MAX_DECODED_BYTES, "CZ input budget");
        ensure!(
            src.len() >= 14 && src.starts_with(b"CZ") && src[3] == 0,
            "invalid CZ header"
        );
        let header = u32::from_le_bytes(src[4..8].try_into()?) as usize;
        ensure!(
            matches!(header, 18 | 28 | 36 | 64) && header <= src.len(),
            "unsupported CZ header length"
        );
        let width = u32::from(u16::from_le_bytes(src[8..10].try_into()?));
        let height = u32::from(u16::from_le_bytes(src[10..12].try_into()?));
        ensure!(
            (1..=crate::MAX_IMAGE_DIMENSION).contains(&width)
                && (1..=crate::MAX_IMAGE_DIMENSION).contains(&height),
            "CZ dimensions"
        );
        let placement = if matches!(header, 28 | 36) && matches!(src[14..16], [3 | 4, 0]) {
            let word = |i: usize| u16::from_le_bytes([src[i], src[i + 1]]);
            let size = |i| [u32::from(word(i)), u32::from(word(i + 2))];
            Some(Placement {
                origin: [word(16) as i16, word(18) as i16],
                visible: size(20),
                canvas: size(24),
            })
        } else {
            None
        };
        let mut data = &src[header..];
        let palette = match src[12] {
            32 => None,
            8 | 248 => Some(data.split_off(..1024).context("truncated CZ palette")?),
            depth => anyhow::bail!("unsupported CZ pixel depth {depth}"),
        };
        let count = width as usize * height as usize;
        let target = if palette.is_some() {
            count
        } else {
            rgba_len(width, height)?
        };
        ensure!(target <= crate::MAX_DECODED_BYTES, "CZ index plane budget");
        let mut rgba = match src[2] {
            b'0' => {
                ensure!(data.len() == target, "CZ0 pixel length");
                data.to_vec()
            }
            b'1' | b'3' | b'4' => luca_lzw::decode(data, Packing::Words, target)?,
            b'2' => luca_lzw::decode(data, Packing::Tagged, target)?,
            _ => anyhow::bail!("unsupported CZ version"),
        };
        if palette.is_some() {
            ensure!(src[2] <= b'2', "indexed CZ row filter unsupported");
        }
        if src[2] == b'4' {
            let alpha = rgba[3 * count..].to_vec();
            for i in (0..count).rev() {
                rgba.copy_within(3 * i..3 * i + 3, 4 * i);
                rgba[4 * i + 3] = alpha[i];
            }
        }
        if matches!(src[2], b'3' | b'4') {
            let stride = 4 * width as usize;
            for band in rgba.chunks_mut(stride * (height as usize).div_ceil(3)) {
                for i in stride..band.len() {
                    band[i] = band[i].wrapping_add(band[i - stride]);
                }
            }
        }
        let palette = palette.map(|data| Box::new(data.try_into().unwrap()));
        Ok(Self {
            size: [width, height],
            placement,
            pixels: rgba,
            palette,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(version: u8, depth: u8, w: u16, h: u16) -> Vec<u8> {
        let mut src = vec![b'C', b'Z', version, 0, 28, 0, 0, 0];
        src.extend(w.to_le_bytes());
        src.extend(h.to_le_bytes());
        src.push(depth);
        src.resize(28, 0);
        src
    }
    #[test]
    fn visible_extent_and_signed_placement_do_not_include_padding() {
        let mut bytes = header(b'0', 32, 4, 1);
        bytes[14] = 4;
        for (i, n) in [-2i16, 5, 3, 1, 8, 6].into_iter().enumerate() {
            bytes[16 + i * 2..18 + i * 2].copy_from_slice(&n.to_le_bytes());
        }
        bytes.extend(0..16);
        let image = CzImage::decode(&bytes).unwrap();
        let p = image.placement().unwrap();
        assert_eq!(
            p,
            Placement {
                origin: [-2, 5],
                visible: [3, 1],
                canvas: [8, 6]
            }
        );
        bytes[14] = 3;
        assert_eq!(CzImage::decode(&bytes).unwrap().placement(), Some(p));
        assert!(image.index_mask().is_err());
        assert_eq!(image.region([0, 0], p.visible).unwrap().rgba, bytes[28..40]);
    }
    fn literals(src: &mut Vec<u8>, pixels: &[u8]) {
        let len = pixels.len() as u32;
        src.extend([1, len, len].into_iter().flat_map(u32::to_le_bytes));
        src.extend(pixels.iter().flat_map(|&b| [b, 0]));
    }
    #[test]
    fn indexed_alpha_and_partial_surface() {
        let mut src = header(b'1', 248, 2, 2);
        src.resize(28 + 1024, 0);
        src[32..36].copy_from_slice(&[2, 4, 8, 16]);
        literals(&mut src, &[0, 1, 1, 0]);
        let image = CzImage::decode(&src).unwrap();
        assert_eq!(
            image.region([1, 0], [1, 2]).unwrap().rgba,
            [2, 4, 8, 16, 0, 0, 0, 0]
        );
        assert_eq!(
            image.index_mask().unwrap().rgba,
            [0, 0, 0, 255, 1, 1, 1, 255, 1, 1, 1, 255, 0, 0, 0, 255]
        );
        assert!(image.region([u32::MAX, 0], [1, 1]).is_err());
        assert!(CzImage::decode(&src[..src.len() - 1]).is_err());
    }
    #[test]
    fn separated_alpha_and_wrapping_deltas_restart_at_band_edges() {
        let mut src = header(b'4', 32, 1, 5);
        literals(
            &mut src,
            &[
                250, 10, 20, 7, 1, 1, 5, 6, 7, 1, 1, 1, 8, 9, 10, 255, 2, 44, 1, 20,
            ],
        );
        let image = CzImage::decode(&src).unwrap().into_surface().unwrap();
        assert_eq!(
            image.rgba,
            [
                250, 10, 20, 255, 1, 11, 21, 1, 5, 6, 7, 44, 6, 7, 8, 45, 8, 9, 10, 20
            ]
        );
    }
    #[test]
    fn wrong_lengths_and_unsupported_versions_fail() {
        for data in [
            header(b'0', 32, 1, 1),
            header(b'3', 32, 0, 1),
            header(b'5', 32, 1, 1),
            header(b'1', 8, 65535, 65535),
        ] {
            assert!(CzImage::decode(&data).is_err());
        }
    }
}
