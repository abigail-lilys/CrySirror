// SPDX-License-Identifier: MPL-2.0
//! `WAF` sound of the PC releases: Microsoft ADPCM behind a shortened header.
//!
//! `u16` channels at 6, `u32` rate at 8, `u16` block size at 0x10, `u16` bits per
//! sample at 0x12, then at 0x14 the ADPCM format extension without its size field
//! (`u16` samples per block, `u16` coefficient count, seven `i16` pairs), `u32` data
//! size at 0x34 and data at 0x38.

use crate::bytes;
use anyhow::{Context, Result, ensure};

const ADAPT: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sound {
    pub channels: u16,
    pub rate: u32,
    /// Interleaved samples.
    pub samples: Vec<i16>,
}

impl Sound {
    /// A 16-bit PCM `WAV` file.
    pub fn wav(&self) -> Result<Vec<u8>> {
        let size = u32::try_from(self.samples.len() * 2)?;
        let align = self.channels * 2;
        let mut out = b"RIFF".to_vec();
        out.extend(
            size.checked_add(36)
                .context("sound is too long")?
                .to_le_bytes(),
        );
        out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
        out.extend(self.channels.to_le_bytes());
        out.extend(self.rate.to_le_bytes());
        out.extend((self.rate.saturating_mul(u32::from(align))).to_le_bytes());
        out.extend(align.to_le_bytes());
        out.extend(b"\x10\0data");
        out.extend(size.to_le_bytes());
        out.extend(self.samples.iter().flat_map(|sample| sample.to_le_bytes()));
        Ok(out)
    }
}

struct Channel {
    coefficients: [i32; 2],
    delta: i32,
    /// Newest first.
    history: [i32; 2],
}

impl Channel {
    fn next(&mut self, nibble: u8) -> i16 {
        let signed = if nibble & 8 != 0 {
            i32::from(nibble) - 16
        } else {
            i32::from(nibble)
        };
        let term = |i: usize| i64::from(self.history[i]) * i64::from(self.coefficients[i]);
        let step = i64::from(signed) * i64::from(self.delta);
        let sample = ((term(0) + term(1)) / 256 + step).clamp(-32768, 32767) as i32;
        self.history = [sample, self.history[0]];
        self.delta = (ADAPT[usize::from(nibble)].saturating_mul(self.delta) >> 8).max(16);
        sample as i16
    }
}

pub fn decode(data: &[u8]) -> Result<Sound> {
    ensure!(data.starts_with(b"WAF\0"), "not a WAF sound");
    let channels = bytes::u16(data, 6)?;
    let rate = bytes::u32(data, 8)?;
    let block_size = usize::from(bytes::u16(data, 0x10)?);
    let per_block = usize::from(bytes::u16(data, 0x14)?);
    let coefficient_count = bytes::u16(data, 0x16)?;
    ensure!(matches!(channels, 1 | 2) && rate > 0, "invalid WAF format");
    ensure!(
        coefficient_count == 7,
        "WAF has {coefficient_count} ADPCM coefficient pairs, expected 7"
    );
    let count = usize::from(channels);
    ensure!(
        block_size >= 7 * count && per_block == (block_size - 7 * count) * 2 / count + 2,
        "WAF block of {block_size} bytes cannot hold {per_block} samples"
    );
    let mut table = [[0i32; 2]; 7];
    for (i, pair) in table.iter_mut().enumerate() {
        for (j, value) in pair.iter_mut().enumerate() {
            *value = i32::from(bytes::u16(data, 0x18 + i * 4 + j * 2)? as i16);
        }
    }
    let body = bytes::slice(data, 0x38, bytes::u32(data, 0x34)? as usize)?;
    let mut samples = Vec::with_capacity(body.len() * 2);
    for block in body
        .chunks(block_size)
        .filter(|block| block.len() >= 7 * count)
    {
        let word = |at: usize| -> Result<i32> { Ok(i32::from(bytes::u16(block, at)? as i16)) };
        let mut state = Vec::with_capacity(count);
        for (i, predictor) in block[..count].iter().enumerate() {
            let coefficients = *table
                .get(usize::from(*predictor))
                .context("WAF predictor index out of range")?;
            let history = [word(count * 3 + i * 2)?, word(count * 5 + i * 2)?];
            state.push(Channel {
                coefficients,
                delta: word(count + i * 2)?,
                history,
            });
        }
        samples.extend(state.iter().map(|channel| channel.history[1] as i16));
        samples.extend(state.iter().map(|channel| channel.history[0] as i16));
        let nibbles = block[7 * count..]
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 15]);
        for (i, nibble) in nibbles.enumerate() {
            samples.push(state[i % count].next(nibble));
        }
    }
    Ok(Sound {
        channels,
        rate,
        samples,
    })
}
