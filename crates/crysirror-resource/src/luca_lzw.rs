// SPDX-License-Identifier: MPL-2.0
//! LUCA LZW block stream, used in CZ images, labels and story slots. The native
//! block table counts words or bytes depending on the packing mode
//! (Harmonia FHD Win64 RVAs 0x145450, 0x145770).
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy)]
pub enum Packing {
    Words,
    Tagged,
}

fn take_word(src: &mut &[u8]) -> Result<usize> {
    let b = src.split_off(..4).context("short LUCA LZW directory")?;
    Ok(u32::from_le_bytes(b.try_into()?) as usize)
}

/// Decode a standalone, word-packed LZW file with a declared output length.
pub fn file(src: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut bytes = src.strip_prefix(b"LZW\0").context("LUCA LZW signature")?;
    let expected = take_word(&mut bytes)?;
    ensure!(expected <= limit, "LUCA LZW output budget");
    decode(bytes, Packing::Words, expected)
}

/// Encode a standalone word stream, including the native block directory.
/// `limit` bounds encoded bytes, including the header. The caller owns the
/// source and supplies the worker's cancellation checkpoint.
pub fn encode_file(src: &[u8], limit: usize, check: &dyn Fn() -> Result<()>) -> Result<Vec<u8>> {
    // Win64 0x146700 allocates 65,534 nodes. Root and literals occupy
    // 0..=256. 0x145E20 restarts at the unconsumed byte on a full trie.
    const CODES: usize = 65534 - 257;
    check()?;
    ensure!(
        !src.is_empty() && src.len() <= u32::MAX as usize,
        "LUCA LZW input size"
    );
    let mut table = Vec::new();
    let mut data = Vec::new();
    let mut phrases = std::collections::HashMap::<(u16, u8), u16>::new();
    let mut pos = 0;
    while pos < src.len() {
        check()?;
        ensure!(table.len() < 256, "LUCA LZW block count");
        let overhead = 12 + 8 * (table.len() + 1);
        let start = pos;
        let offset = data.len();
        phrases.clear();
        let mut current = u16::from(src[pos]);
        pos += 1;
        loop {
            if pos % 4096 == 0 {
                check()?;
            }
            if let Some(&byte) = src.get(pos)
                && let Some(&longer) = phrases.get(&(current, byte))
            {
                current = longer;
                pos += 1;
                continue;
            }
            ensure!(
                data.len() + overhead + 2 <= limit,
                "LUCA LZW encoded budget"
            );
            data.extend_from_slice(&current.to_le_bytes());
            let words = (data.len() - offset) / 2;
            if pos == src.len() || words == CODES {
                table.push((words as u32, (pos - start) as u32));
                break;
            }
            let byte = src[pos];
            phrases.insert((current, byte), 256 + words as u16);
            current = u16::from(byte);
            pos += 1;
        }
    }
    check()?;
    let mut out = Vec::with_capacity(12 + 8 * table.len() + data.len());
    out.extend_from_slice(b"LZW\0");
    out.extend_from_slice(&(src.len() as u32).to_le_bytes());
    out.extend_from_slice(&(table.len() as u32).to_le_bytes());
    for (words, len) in table {
        out.extend_from_slice(&words.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
    }
    out.extend(data);
    Ok(out)
}

/// Decode a directory and its adjacent blocks into an exact, caller-bounded
/// output. Each block starts its own dictionary of output positions.
pub fn decode(mut src: &[u8], packing: Packing, expected: usize) -> Result<Vec<u8>> {
    let n = take_word(&mut src)?;
    ensure!((1..=256).contains(&n), "LUCA LZW block count");
    let mut table = src.split_off(..8 * n).context("short LUCA LZW table")?;
    let mut output = Vec::new();
    let mut starts = Vec::new();
    for _ in 0..n {
        let units = take_word(&mut table)?;
        let len = take_word(&mut table)?;
        ensure!(
            len > 0 && len <= expected - output.len(),
            "LUCA LZW block size"
        );
        let size = match packing {
            Packing::Words => units.checked_mul(2).context("LUCA LZW word count")?,
            Packing::Tagged => units,
        };
        let data = src.split_off(..size).context("short LUCA LZW block")?;
        let limit = output.len() + len;
        starts.clear();
        let mut pos = 0;
        let mut bits = 0u32;
        let mut have = 0;
        while pos < data.len() || have >= 16 {
            let code = match packing {
                Packing::Words => {
                    let v = u16::from_le_bytes([data[pos], data[pos + 1]]);
                    pos += 2;
                    usize::from(v)
                }
                Packing::Tagged => {
                    while have < 19 && pos < data.len() {
                        bits |= u32::from(data[pos]) << have;
                        pos += 1;
                        have += 8;
                    }
                    if have < 16 {
                        break;
                    }
                    let width = if bits & 1 == 0 { 16 } else { 19 };
                    ensure!(have >= width, "short LUCA LZW code");
                    let v = (bits & ((1 << width) - 1)) >> 1;
                    have -= width;
                    bits >>= width;
                    v as usize
                }
            };
            ensure!(
                output.len() < limit && starts.len() < 262144,
                "excess LUCA LZW codes"
            );
            starts.push(output.len());
            if code < 256 {
                output.push(code as u8);
                continue;
            }
            ensure!(
                code > 256 && code - 256 < starts.len(),
                "invalid LUCA LZW reference {code}"
            );
            let start = starts[code - 257];
            let end = starts[code - 256];
            // The phrase is the previous span plus the following byte.
            // That byte may be the just-written first byte of this phrase.
            let amount = end - start + 1;
            let remaining = limit - output.len();
            ensure!(
                amount <= remaining || (pos == data.len() && have < 16),
                "LUCA LZW block overrun"
            );
            let amount = amount.min(remaining);
            if start + amount <= output.len() {
                output.extend_from_within(start..start + amount);
            } else {
                output.extend_from_within(start..end);
                output.push(output[start]);
            }
        }
        ensure!(
            output.len() == limit && have < 8,
            "LUCA LZW block length mismatch"
        );
    }
    ensure!(
        src.is_empty() && output.len() == expected,
        "LUCA LZW stream length mismatch"
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(codes: &[u32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for &code in codes {
            let tag = u32::from(code >= 32768);
            acc |= (code * 2 + tag) << bits;
            bits += 16 + tag * 3;
            while bits >= 8 {
                bytes.push(acc as u8);
                acc >>= 8;
                bits -= 8;
            }
        }
        if bits != 0 {
            bytes.push(acc as u8);
        }
        bytes
    }

    fn block(units: usize, len: usize) -> Vec<u8> {
        [1, units as u32, len as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    #[test]
    fn native_word_encoder_handles_overlap_budget_and_dictionary_boundaries() -> Result<()> {
        let mut expected = b"LZW\0".to_vec();
        expected.extend(6u32.to_le_bytes());
        expected.extend(block(3, 6));
        expected.extend([65u16, 257, 258].into_iter().flat_map(u16::to_le_bytes));
        assert_eq!(encode_file(b"AAAAAA", 26, &|| Ok(()))?, expected);
        assert!(encode_file(b"AAAAAA", 25, &|| Ok(())).is_err());
        assert!(encode_file(b"", 128, &|| Ok(())).is_err());
        assert!(encode_file(b"A", 22, &|| anyhow::bail!("cancelled")).is_err());
        // Distinct adjacent pairs ensure exactly one byte per phrase
        // until the first reset, including codes 0 and 255.
        let mut plain = vec![];
        for x in 0..=255u8 {
            plain.push(x);
            for y in (u16::from(x) + 1)..=255 {
                plain.extend([x, y as u8]);
            }
        }
        plain.extend_from_slice(b"ABABABA");
        let encoded = encode_file(&plain, 2 * plain.len() + 28, &|| Ok(()))?;
        let mut dir = &encoded[8..];
        assert_eq!(take_word(&mut dir)?, 2);
        assert_eq!(take_word(&mut dir)?, 65277);
        assert_eq!(take_word(&mut dir)?, 65277);
        assert_eq!(file(&encoded, plain.len())?, plain);
        Ok(())
    }

    #[test]
    fn overlap_and_last_phrase_are_limited_to_the_block() {
        let mut src = block(3, 5);
        src.extend([65u16, 257, 258].into_iter().flat_map(u16::to_le_bytes));
        assert_eq!(decode(&src, Packing::Words, 5).unwrap(), b"AAAAA");
        assert!(decode(&src, Packing::Words, 4).is_err());
        src[14..16].copy_from_slice(&259u16.to_le_bytes());
        assert!(decode(&src, Packing::Words, 5).is_err());
    }

    #[test]
    fn tagged_codes_cross_byte_boundaries_and_reset_the_dictionary() {
        let mut codes = vec![1; 32512];
        codes.extend([32768, 2, 32769, 3]);
        let data = packed(&codes);
        let mut src = block(data.len(), 32519);
        src.extend(data);
        let decoded = decode(&src, Packing::Tagged, 32519).unwrap();
        assert_eq!(&decoded[32512..], &[1, 1, 2, 1, 1, 2, 3]);
        let bytes = [2u32, 1, 1, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .chain([65, 0, 1, 1])
            .collect::<Vec<_>>();
        assert!(decode(&bytes, Packing::Words, 3).is_err());
        assert!(decode(&src[..src.len() - 1], Packing::Tagged, 32519).is_err());
    }
}
