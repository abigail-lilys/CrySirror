// SPDX-License-Identifier: MPL-2.0
//! TFT v1 writer following wamsoft/tftSave 124c0c0862e1a0936532b701acd4851c74182a31.
use anyhow::{Result, ensure};

/// Streaming glyph payloads keep the uncompressed working set to one glyph.
pub struct Writer {
    data: Vec<u8>,
    index: Vec<(u16, u32, [u16; 2], [i16; 5])>,
    decoded: usize,
}
impl Default for Writer {
    fn default() -> Self {
        let mut data = b"TVP pre-rendered font\x1a\x01\x02".to_vec();
        data.resize(36, 0);
        Self {
            data,
            index: Vec::new(),
            decoded: 0,
        }
    }
}
impl Writer {
    /// Ascending BMP scalar, bitmap size, native X/Y origin, X/Y advance,
    /// logical advance, and row-major 0..=64 coverage.
    pub fn push(
        &mut self,
        code: u16,
        size: [u16; 2],
        metrics: [i16; 5],
        coverage: &[u8],
    ) -> Result<()> {
        ensure!(
            char::from_u32(code.into()).is_some() && self.index.last().is_none_or(|g| g.0 < code),
            "TFT scalar order"
        );
        ensure!(
            coverage.len() == usize::from(size[0]) * usize::from(size[1])
                && coverage.len() <= 4 * 1024 * 1024
                && self.decoded + coverage.len() <= super::MAX_PRECOMPUTED_COVERAGE,
            "TFT coverage limit"
        );
        ensure!(coverage.iter().all(|&v| v <= 64), "TFT alpha outside 0..64");
        let pos = self.data.len();
        for run in coverage.chunk_by(|a, b| a == b) {
            self.data.push(run[0]);
            let mut n = run.len() - 1;
            if n == 1 {
                self.data.push(run[0]);
            } else {
                while n > 0 {
                    let chunk = n.min(190);
                    self.data.push(64 + chunk as u8);
                    n -= chunk;
                }
            }
        }
        if self.data.len() > 32 * 1024 * 1024 {
            self.data.truncate(pos);
            anyhow::bail!("TFT byte limit");
        }
        self.index.push((code, pos as u32, size, metrics));
        self.decoded += coverage.len();
        Ok(())
    }
    /// Import a glyph from the alpha channel of a straight RGBA cell.
    /// The origin is the top-left bearing relative to the pen's baseline,
    /// positive down. Advance is independent of the cell's ink width.
    pub fn push_alpha_cell(
        &mut self,
        character: char,
        cell: &crysirror_image::ImageSurface,
        bearing: [i16; 2],
        advance: i16,
    ) -> Result<()> {
        cell.validate()?;
        ensure!(
            cell.rgba.len() <= 4 * 4 * 1024 * 1024,
            "TFT cell pixel limit"
        );
        let y = bearing[1]
            .checked_neg()
            .ok_or_else(|| anyhow::anyhow!("TFT cell bearing overflow"))?;
        let coverage = cell
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| ((u16::from(pixel[3]) * 64 + 127) / 255) as u8)
            .collect::<Vec<_>>();
        self.push(
            u16::try_from(character as u32)?,
            [u16::try_from(cell.width)?, u16::try_from(cell.height)?],
            [bearing[0], y, advance, 0, advance],
            &coverage,
        )
    }

    /// Emit character and glyph indexes after the compressed data.
    pub fn finish(mut self) -> Result<Vec<u8>> {
        ensure!(!self.index.is_empty(), "empty TFT");
        let buf = &mut self.data;
        buf[24..28].copy_from_slice(&(self.index.len() as u32).to_le_bytes());
        fn align(buf: &mut Vec<u8>, at: usize) {
            buf.resize(buf.len() + 4 - buf.len() % 4, 0);
            let start = buf.len() as u32;
            buf[at..at + 4].copy_from_slice(&start.to_le_bytes());
        }
        align(buf, 28);
        for g in &self.index {
            buf.extend(g.0.to_le_bytes());
        }
        align(buf, 32);
        ensure!(
            buf.len() + self.index.len() * 20 <= 32 * 1024 * 1024,
            "TFT byte limit"
        );
        for (_, pos, size, metrics) in self.index {
            buf.extend(pos.to_le_bytes());
            for n in size {
                buf.extend(n.to_le_bytes());
            }
            for n in metrics {
                buf.extend(n.to_le_bytes());
            }
            buf.extend([0, 0]);
        }
        Ok(self.data)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_cell_keeps_bearings_advance_and_quantized_coverage() -> Result<()> {
        let mut cell = crysirror_image::ImageSurface {
            width: 3,
            height: 1,
            rgba: vec![255, 255, 255, 0, 0, 0, 0, 128, 12, 13, 14, 255],
        };
        let mut writer = Writer::default();
        assert!(
            writer
                .push_alpha_cell('字', &cell, [0, i16::MIN], 1)
                .is_err()
        );
        writer.push_alpha_cell('字', &cell, [-1, -4], 5)?;
        cell.rgba.pop();
        assert!(writer.push_alpha_cell('音', &cell, [0, 0], 1).is_err());
        let font =
            crate::precomputed_font::PrecomputedFont::from_tft(&writer.finish()?, 6, &|| Ok(()))?;
        let glyph = font.glyph(1)?;
        assert_eq!(glyph.bearing, [-1, -4]);
        assert_eq!(glyph.advance, [5, 0]);
        assert_eq!(font.coverage(1)?, [0, 32, 64]);
        Ok(())
    }
    #[test]
    fn tft_long_runs_and_empty_glyphs() -> Result<()> {
        let mut w = Writer::default();
        w.push(32, [0, 0], [0, 0, 5, 0, 5], &[])?;
        assert!(w.push(32, [1, 1], [0; 5], &[64]).is_err());
        assert!(w.push(65, [1, 1], [0; 5], &[65]).is_err());
        let mut alpha = vec![64; 382];
        alpha.extend([0, 0]);
        w.push(65, [16, 24], [-1, 17, 16, 0, 15], &alpha)?;
        let font =
            crate::precomputed_font::PrecomputedFont::from_tft(&w.finish()?, 16, &|| Ok(()))?;
        assert_eq!(font.glyph(2)?.bearing, [-1, -17]);
        assert_eq!(font.coverage(2)?, alpha);
        assert!(font.coverage(1)?.is_empty());
        Ok(())
    }
}
