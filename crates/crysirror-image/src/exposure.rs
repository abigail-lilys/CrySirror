// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Long-exposure accumulation of RGBA frames (wamsoft/layerExLongExposure
//! 68f0df7fc6007a6cdd4b379e266cfdb4aa20a435 main.cpp): per-channel 32-bit
//! sums (wrapping as the native's DWORDs do), their range, and a frame
//! normalised from a chosen range.

/// Per-channel minimum and maximum in R, G, B, A order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub min: [u32; 4],
    pub max: [u32; 4],
}

impl Default for Range {
    /// The native's initial range, under which every channel renders 0xFF.
    fn default() -> Self {
        Self { min: [u32::MAX; 4], max: [0; 4] }
    }
}

pub struct Exposure {
    size: [u32; 2],
    sums: Vec<u32>,
}

impl Exposure {
    pub fn new(size: [u32; 2]) -> Self {
        Self { size, sums: vec![0; size[0] as usize * size[1] as usize * 4] }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Add one RGBA frame of the accumulator's size.
    pub fn snap(&mut self, rgba: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(rgba.len() == self.sums.len(), "exposure frame size");
        for (s, &v) in self.sums.iter_mut().zip(rgba) {
            *s = s.wrapping_add(u32::from(v));
        }
        Ok(())
    }

    pub fn range(&self) -> Range {
        let mut r = Range::default();
        for px in self.sums.chunks_exact(4) {
            for k in 0..4 {
                r.min[k] = r.min[k].min(px[k]);
                r.max[k] = r.max[k].max(px[k]);
            }
        }
        r
    }

    /// Each sum clamped to its channel's range and scaled to 0-255; a
    /// channel whose minimum is not below its maximum renders 0xFF.
    pub fn render(&self, range: Range) -> Vec<u8> {
        self.sums
            .chunks_exact(4)
            .flat_map(|px| {
                std::array::from_fn::<u8, 4, _>(|k| {
                    let (min, max) = (range.min[k], range.max[k]);
                    if min >= max {
                        return 0xff;
                    }
                    let n = px[k].clamp(min, max);
                    ((n - min).wrapping_mul(255) / (max - min)) as u8
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sums_frames_and_normalises_per_channel() {
        let mut e = Exposure::new([2, 1]);
        e.snap(&[0, 10, 20, 255, 100, 10, 40, 255]).unwrap();
        e.snap(&[0, 10, 20, 255, 100, 10, 40, 255]).unwrap();
        let r = e.range();
        assert_eq!(r.min, [0, 20, 40, 510]);
        assert_eq!(r.max, [200, 20, 80, 510]);
        assert_eq!(e.render(r), vec![0, 0xff, 0, 0xff, 255, 0xff, 255, 0xff]);
        assert_eq!(e.render(Range::default()), vec![0xff; 8]);
        assert!(e.snap(&[0; 4]).is_err());
    }
}
