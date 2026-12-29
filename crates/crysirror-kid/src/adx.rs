// SPDX-License-Identifier: MPL-2.0
//! CRI `ADX` sound of the console releases, standard encoding (type 3).
//!
//! Big-endian header: magic 0x8000, `u16` offset of the copyright text (sound starts
//! four bytes behind it), encoding, block size, bits per sample, channels, `u32` rate,
//! `u32` samples per channel, `u16` high-pass frequency, version, flags. A block is a
//! `u16` scale and then 4-bit residuals, high half first; channels alternate by block.
//! Loop points are not read, since their layout differs between versions.

use crate::{bytes, waf::Sound};
use anyhow::{Result, ensure};
use std::f64::consts::{SQRT_2, TAU};

fn u16(data: &[u8], at: usize) -> Result<u16> {
    Ok(bytes::u16(data, at)?.swap_bytes())
}

fn u32(data: &[u8], at: usize) -> Result<u32> {
    Ok(bytes::u32(data, at)?.swap_bytes())
}

pub fn decode(data: &[u8]) -> Result<Sound> {
    ensure!(u16(data, 0)? == 0x8000, "not an ADX sound");
    let start = usize::from(u16(data, 2)?) + 4;
    let head = bytes::slice(data, 0, 0x14)?;
    let (encoding, block, bits, channels) = (head[4], usize::from(head[5]), head[6], head[7]);
    let (rate, samples) = (u32(data, 8)?, u32(data, 0xc)? as usize);
    ensure!(
        encoding == 3 && bits == 4,
        "ADX encoding {encoding} with {bits} bits is not implemented"
    );
    ensure!(head[0x13] & 8 == 0, "encrypted ADX is not implemented");
    ensure!(
        matches!(channels, 1 | 2) && rate > 0 && block > 2,
        "invalid ADX format"
    );
    let count = usize::from(channels);
    let per_block = (block - 2) * 2;
    let blocks = samples.div_ceil(per_block);
    let length = blocks.saturating_mul(block * count);
    let body = bytes::slice(data, start, length)?;

    // Second-order predictor of the high-pass filter, in 1/4096.
    let a = SQRT_2 - (TAU * f64::from(u16(data, 0x10)?) / f64::from(rate)).cos();
    let b = SQRT_2 - 1.0;
    let c = (a - ((a + b) * (a - b)).max(0.0).sqrt()) / b;
    let coefficients = [
        (c * 8192.0).floor() as i64,
        (c * c * -4096.0).floor() as i64,
    ];

    let mut out = vec![0i16; blocks * per_block * count];
    let mut history = [[0i64; 2]; 2];
    for (i, raw) in body.chunks_exact(block).enumerate() {
        let (group, channel) = (i / count, i % count);
        let scale = i64::from(u16(raw, 0)?) + 1;
        let past = &mut history[channel];
        let nibbles = raw[2..].iter().flat_map(|byte| [byte >> 4, byte & 15]);
        for (j, nibble) in nibbles.enumerate() {
            let residual = i64::from((nibble << 4) as i8 >> 4) * scale;
            let predicted = (coefficients[0] * past[0] + coefficients[1] * past[1]) >> 12;
            let sample = (residual + predicted).clamp(-32768, 32767);
            *past = [sample, past[0]];
            out[(group * per_block + j) * count + channel] = sample as i16;
        }
    }
    out.truncate(samples * count);
    Ok(Sound {
        channels: channels.into(),
        rate,
        samples: out,
    })
}
