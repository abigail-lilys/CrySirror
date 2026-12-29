// SPDX-License-Identifier: MPL-2.0
use crate::managed::{Fields, Value as Field};

/// The cooked blobs contain a DXBC container per shader stage. Match the
/// actual vertex and pixel instructions, independent of UnityFS packaging,
/// shader object ids, DXBC reflection/debug chunks and LZ4 compression.
pub(crate) fn matches_pair(fields: &Fields, vs: (usize, u32), ps: (usize, u32)) -> bool {
    matches_programs(fields, &[vs, ps])
}

/// Match every cooked variant including repeated identical stages.
pub(crate) fn matches_programs(fields: &Fields, programs: &[(usize, u32)]) -> bool {
    fn element(fields: &Fields, key: &str, index: usize) -> Option<usize> {
        match fields.array(key)?.get(index)? {
            Field::Int(n) => (*n).try_into().ok(),
            // Later players store an array of compressed segments per platform.
            // Only match a complete single-segment program, never a prefix.
            Field::Array(segments) => match segments.as_slice() {
                [Field::Int(n)] => (*n).try_into().ok(),
                _ => None,
            },
            _ => None,
        }
    }
    fn word(bytes: &[u8], offset: usize) -> Option<usize> {
        Some(
            u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?)
                as usize,
        )
    }
    fn identify(fields: &Fields, programs: &[(usize, u32)]) -> Option<bool> {
        let index = fields
            .array("platforms")?
            .iter()
            .position(|p| matches!(p, Field::Int(4)))?;
        let offset = element(fields, "offsets", index)?;
        let compressed = element(fields, "compressedLengths", index)?;
        let length = element(fields, "decompressedLengths", index)?;
        if length > 64 * 1024 {
            return None;
        }
        let Field::Bytes(blob) = fields.get("compressedBlob")? else {
            return None;
        };
        let bytes =
            lz4_flex::block::decompress(blob.get(offset..offset.checked_add(compressed)?)?, length)
                .ok()?;
        let mut remaining = programs.to_vec();
        for (pos, _) in bytes
            .windows(4)
            .enumerate()
            .filter(|(_, magic)| *magic == b"DXBC")
        {
            let start = &bytes[pos..];
            let program = start.get(..word(start, 24)?)?;
            let count = word(program, 28)?;
            program.get(32..32usize.checked_add(count.checked_mul(4)?)?)?;
            for index in 0..count {
                let chunk = program.get(word(program, 32 + 4 * index)?..)?;
                if chunk.get(..4)? != b"SHDR" {
                    continue;
                }
                let instructions = chunk.get(8..8usize.checked_add(word(chunk, 4)?)?)?;
                let signature = (instructions.len(), crc32fast::hash(instructions));
                let Some(slot) = remaining.iter().position(|sig| *sig == signature) else {
                    return Some(false);
                };
                remaining.swap_remove(slot);
            }
        }
        Some(remaining.is_empty())
    }
    identify(fields, programs).unwrap_or(false)
}

#[test]
fn shader_segments_require_the_entire_platform_program() {
    let code = [0x40, 0, 0, 0, 2, 0, 0, 0];
    let mut program = vec![0; 52];
    program[..4].copy_from_slice(b"DXBC");
    program[24..28].copy_from_slice(&52u32.to_le_bytes());
    program[28..32].copy_from_slice(&1u32.to_le_bytes());
    program[32..36].copy_from_slice(&36u32.to_le_bytes());
    program[36..40].copy_from_slice(b"SHDR");
    program[40..44].copy_from_slice(&8u32.to_le_bytes());
    program[44..].copy_from_slice(&code);
    let blob = lz4_flex::block::compress(&program);
    let segments = |n| Field::Array(vec![Field::Array(vec![Field::Int(n)])]);
    let mut fields = Fields(vec![
        ("platforms".into(), Field::Array(vec![Field::Int(4)])),
        ("offsets".into(), segments(0)),
        ("compressedLengths".into(), segments(blob.len() as i64)),
        ("decompressedLengths".into(), segments(52)),
        ("compressedBlob".into(), Field::Bytes(blob)),
    ]);
    let sig = (8, crc32fast::hash(&code));
    assert!(matches_programs(&fields, &[sig]));
    assert!(!matches_programs(&fields, &[(8, sig.1 ^ 1)]));
    fields.0[1].1 = Field::Array(vec![Field::Array(vec![Field::Int(0), Field::Int(1)])]);
    assert!(!matches_programs(&fields, &[sig]));
}
