// SPDX-License-Identifier: MPL-2.0
//! The LZSS of Leaf's archives: a ring of 4096 bytes written from `0xfee` on. It starts
//! full of zeros, or of spaces in the older archives.

use anyhow::{Context, Result, ensure};

const RING: usize = 0x1000;
const START: usize = 0xfee;
const SHORTEST: usize = 3;
const LONGEST: usize = 18;

/// Unpacks exactly `size` bytes with a ring that starts full of `fill`. Input after them
/// is ignored.
pub fn unpack(input: &[u8], size: usize, fill: u8) -> Result<Vec<u8>> {
    // Two bytes give at most 18, and every 16 of those need a byte of flags.
    ensure!(
        size <= input.len().saturating_mul(9),
        "Leaf LZSS cannot hold {size} bytes"
    );
    let mut out = Vec::with_capacity(size);
    let mut ring = [fill; RING];
    let mut at = START;
    let mut input = input.iter().copied();
    let mut next = || input.next().context("Leaf LZSS data is cut off");
    let mut flags = 0u32;
    let mut put = |out: &mut Vec<u8>, ring: &mut [u8; RING], byte: u8| {
        out.push(byte);
        ring[at] = byte;
        at = (at + 1) % RING;
    };
    while out.len() < size {
        if flags & 0x100 == 0 {
            flags = u32::from(next()?) | 0xff00;
        }
        if flags & 1 != 0 {
            put(&mut out, &mut ring, next()?);
        } else {
            let (low, high) = (usize::from(next()?), usize::from(next()?));
            let from = low | (high & 0xf0) << 4;
            for i in 0..(high & 0x0f) + SHORTEST {
                if out.len() == size {
                    break;
                }
                let byte = ring[(from + i) % RING];
                put(&mut out, &mut ring, byte);
            }
        }
        flags >>= 1;
    }
    Ok(out)
}

/// Packs data; for tests and tools.
pub fn pack(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let mut flags = 0;
        let mut group = Vec::new();
        for bit in 0..8 {
            let Some(byte) = data.get(at) else { break };
            let longest = (data.len() - at).min(LONGEST);
            // The newest 4078 bytes are surely in the ring.
            let found = (1..=at.min(START)).find_map(|back| {
                let same = (0..longest)
                    .take_while(|i| data[at + i] == data[at - back + i % back])
                    .count();
                (same >= SHORTEST).then_some((back, same))
            });
            if let Some((back, length)) = found {
                let from = (START + at - back) % RING;
                group.extend([
                    from as u8,
                    (from >> 4 & 0xf0) as u8 | (length - SHORTEST) as u8,
                ]);
                at += length;
            } else {
                flags |= 1 << bit;
                group.push(*byte);
                at += 1;
            }
        }
        out.push(flags);
        out.extend(group);
    }
    out
}
