// SPDX-License-Identifier: MPL-2.0
//! Raw Snappy block format (no framing): a varint uncompressed length, then
//! literal and back-reference elements. [`compress`] emits a valid stream
//! with greedy 4-byte matching; it is not byte-identical to other encoders.
use anyhow::{Result, bail, ensure};

/// Decompress one raw Snappy block, bounded by `limit` output bytes.
pub fn decompress(input: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut at = 0;
    let mut len: u64 = 0;
    for shift in (0..35).step_by(7) {
        let b = *input.get(at).ok_or_else(|| anyhow::anyhow!("truncated Snappy length"))?;
        at += 1;
        len |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            break;
        }
        ensure!(shift < 28, "Snappy length varint too long");
    }
    let len = usize::try_from(len)?;
    ensure!(len <= limit, "Snappy output {len} exceeds {limit}");
    let mut out = Vec::with_capacity(len);
    let take = |at: &mut usize, n: usize| -> Result<&[u8]> {
        let s = input.get(*at..*at + n).ok_or_else(|| anyhow::anyhow!("truncated Snappy element"))?;
        *at += n;
        Ok(s)
    };
    while at < input.len() {
        let tag = input[at];
        at += 1;
        match tag & 3 {
            0 => {
                let mut n = usize::from(tag >> 2);
                if n >= 60 {
                    let bytes = take(&mut at, n - 59)?;
                    n = bytes.iter().rev().fold(0usize, |v, b| v << 8 | usize::from(*b));
                }
                let lit = take(&mut at, n + 1)?;
                ensure!(out.len() + lit.len() <= len, "Snappy literal overruns output");
                out.extend_from_slice(lit);
            }
            kind => {
                let (n, offset) = match kind {
                    1 => (4 + usize::from((tag >> 2) & 7), usize::from(tag >> 5) << 8 | usize::from(take(&mut at, 1)?[0])),
                    2 => {
                        let b = take(&mut at, 2)?;
                        (usize::from(tag >> 2) + 1, usize::from(u16::from_le_bytes([b[0], b[1]])))
                    }
                    _ => {
                        let b = take(&mut at, 4)?;
                        (usize::from(tag >> 2) + 1, u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
                    }
                };
                ensure!(offset > 0 && offset <= out.len(), "Snappy copy offset {offset} outside the output");
                ensure!(out.len() + n <= len, "Snappy copy overruns output");
                let start = out.len() - offset;
                for i in 0..n {
                    let b = out[start + i];
                    out.push(b);
                }
            }
        }
    }
    if out.len() != len {
        bail!("Snappy stream produced {} of {len} bytes", out.len());
    }
    Ok(out)
}

fn literal(out: &mut Vec<u8>, bytes: &[u8]) {
    for chunk in bytes.chunks(1 << 16) {
        let n = chunk.len() - 1;
        if n < 60 {
            out.push((n as u8) << 2);
        } else if n < 256 {
            out.extend_from_slice(&[60 << 2, n as u8]);
        } else {
            out.extend_from_slice(&[61 << 2, n as u8, (n >> 8) as u8]);
        }
        out.extend_from_slice(chunk);
    }
}

/// Compress into one raw Snappy block.
pub fn compress(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() / 2 + 16);
    let mut n = input.len() as u64;
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        out.push(if n > 0 { b | 0x80 } else { b });
        if n == 0 {
            break;
        }
    }
    const BITS: u32 = 14;
    let mut table = vec![usize::MAX; 1 << BITS];
    let hash = |at: usize| (u32::from_le_bytes(input[at..at + 4].try_into().unwrap()).wrapping_mul(0x1e35_a7bd) >> (32 - BITS)) as usize;
    let (mut at, mut pending) = (0, 0);
    while at + 4 <= input.len() {
        let h = hash(at);
        let candidate = table[h];
        table[h] = at;
        if candidate != usize::MAX && at - candidate <= 0xffff && input[candidate..candidate + 4] == input[at..at + 4] {
            literal(&mut out, &input[pending..at]);
            let mut len = 4;
            while at + len < input.len() && input[candidate + len] == input[at + len] && len < 64 {
                len += 1;
            }
            let offset = (at - candidate) as u16;
            out.push(((len - 1) as u8) << 2 | 2);
            out.extend_from_slice(&offset.to_le_bytes());
            at += len;
            pending = at;
        } else {
            at += 1;
        }
    }
    if pending < input.len() {
        literal(&mut out, &input[pending..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_literals_and_copies() {
        let mut data = b"YSSD block payload ".repeat(400);
        data.extend((0..3000u32).map(|i| (i * 7 % 251) as u8));
        let packed = compress(&data);
        assert!(packed.len() < data.len());
        assert_eq!(decompress(&packed, data.len()).unwrap(), data);
        assert_eq!(decompress(&compress(b""), 0).unwrap(), b"");
    }

    #[test]
    fn decodes_reference_elements() {
        // len 9: literal "abc", copy offset 3 length 6 (2-byte offset form).
        let stream = [9, 2 << 2, b'a', b'b', b'c', (5 << 2) | 2, 3, 0];
        assert_eq!(decompress(&stream, 16).unwrap(), b"abcabcabc");
    }
}
