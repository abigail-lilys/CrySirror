// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Separable area-average reduction, the `stAreaAvg` / `stFastAreaAvg`
//! StretchBlt types of Kirikiri Z (wamsoft/krkrz
//! d54e9bb1137398dac189b75db122dc0e3b2c300e `common/visual/gl/
//! ResampleImage.cpp` `ResampleAreaAvg` and `ResampleImageInternal.h`
//! `TVPCalculateAxisAreaAvg` / `TVPNormalizeAxisAreaAvg`; Kirikiri Z
//! licence, docs/third-party/krkrz.txt): each destination sample covers
//! `source / destination` source samples with fractional end weights; rows
//! are reduced first into a work line, then columns, each channel of the
//! straight RGBA summed in `f32` and truncated to a byte.
use crate::ImageSurface;
use anyhow::{Result, ensure};

/// Per destination sample: first source sample and its weights.
fn axis(src: usize, dst: usize) -> Vec<(usize, Vec<f32>)> {
    let (s, d) = (src as i64, dst as i64);
    let mut out: Vec<(usize, Vec<f32>)> = vec![(0, Vec::new())];
    let (mut delta, mut target) = (0i64, s);
    for x in 0..src {
        if delta + d <= target {
            out.last_mut().unwrap().1.push(1.);
        } else {
            let over = delta + d - target;
            out.last_mut().unwrap().1.push((d - over) as f32 / d as f32);
            out.push((x, vec![over as f32 / d as f32]));
            target += s;
        }
        delta += d;
    }
    out.truncate(dst);
    for (_, w) in &mut out {
        let sum: f32 = w.iter().sum();
        let rcp = if sum < f32::EPSILON { 0. } else { 1. / sum };
        for v in w.iter_mut() {
            *v *= rcp;
        }
    }
    out
}
fn byte(v: f32) -> u8 {
    if v > 255. { 255 } else if v < 0. { 0 } else { v as u8 }
}

/// Reduces `source` to `width` x `height`; enlarging is an error, like the
/// original's early return.
pub fn reduce(source: &ImageSurface, width: u32, height: u32) -> Result<ImageSurface> {
    source.validate()?;
    ensure!(width > 0 && height > 0, "area average to an empty size");
    ensure!(width <= source.width && height <= source.height, "area average cannot enlarge");
    let (sw, dw) = (source.width as usize, width as usize);
    let (xs, ys) = (axis(sw, dw), axis(source.height as usize, height as usize));
    let mut out = Vec::with_capacity(dw * height as usize * 4);
    let mut work = vec![0u8; sw * 4];
    for (top, wy) in &ys {
        for x in 0..sw {
            let mut acc = [0f32; 4];
            for (k, w) in wy.iter().enumerate() {
                let p = &source.rgba[((top + k) * sw + x) * 4..][..4];
                for c in 0..4 {
                    acc[c] += f32::from(p[c]) * w;
                }
            }
            for c in 0..4 {
                work[x * 4 + c] = byte(acc[c]);
            }
        }
        for (left, wx) in &xs {
            let mut acc = [0f32; 4];
            for (k, w) in wx.iter().enumerate() {
                let p = &work[(left + k) * 4..][..4];
                for c in 0..4 {
                    acc[c] += f32::from(p[c]) * w;
                }
            }
            out.extend(acc.map(byte));
        }
    }
    Ok(ImageSurface { width, height, rgba: out })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn halves_average_and_fractional_ends_split() {
        let mut px = Vec::new();
        for _ in 0..4 {
            for x in 0..4 {
                px.extend_from_slice(if x < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let src = ImageSurface { width: 4, height: 4, rgba: px };
        assert_eq!(reduce(&src, 1, 1).unwrap().rgba, [127, 0, 127, 255]);
        assert_eq!(reduce(&src, 2, 2).unwrap().rgba[..8], [255, 0, 0, 255, 0, 0, 255, 255]);
        // 3 -> 2: weights (1, 0.5) and (0.5, 1), normalized by 1.5.
        let w = axis(3, 2);
        assert_eq!(w[0].0, 0);
        assert_eq!(w[1].0, 1);
        assert!((w[0].1[1] - 1. / 3.).abs() < 1e-6 && (w[1].1[0] - 1. / 3.).abs() < 1e-6);
        assert!(reduce(&src, 5, 1).is_err());
    }
}
