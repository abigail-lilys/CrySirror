// SPDX-License-Identifier: MPL-2.0
//! Sequential YSSD. The 0.220 writer (0x4291a0/0x4299d8) inserts or
//! replaces one DNO per SAVE. The reader (0x4264d4) requires the same
//! revision. The block kind is a full word and there is no offset table.
use super::{BLOCK_LIMIT, Block, Save};
use anyhow::{Context, Result, bail, ensure};

const RECORD: usize = 0x104d8;
const LIMIT: usize = 256 << 20;

fn word(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(at..at + 4).context("truncated early YSSD field")?.try_into()?,
    ))
}
fn length(kind: u32, raw: &[u8]) -> Result<usize> {
    let size = match kind {
        0 => {
            let rank = word(raw, 4)? as usize;
            ensure!(rank <= 8, "early YSSD rank");
            let head = 12 + rank * 4;
            head.checked_add(word(raw, head - 4)? as usize)
        }
        1 => {
            ensure!(word(raw, 0)? as usize == RECORD, "early YSSD layer record");
            (8 + RECORD).checked_add(word(raw, 4)? as usize)
        }
        _ => bail!("early YSSD block kind {kind}"),
    }
    .context("early YSSD length")?;
    ensure!(size <= BLOCK_LIMIT && size <= raw.len(), "early YSSD block size");
    Ok(size)
}

pub(crate) fn parse(b: &[u8], version: u32) -> Result<Save> {
    ensure!(
        b.len() <= LIMIT && b.len() >= 16 && b[..4].eq_ignore_ascii_case(b"YSSD"),
        "early YSSD header"
    );
    ensure!(
        word(b, 4)? == version && word(b, 12)? == 0,
        "early YSSD revision or reserved field"
    );
    let count = word(b, 8)? as usize;
    ensure!(count <= 65536, "early YSSD block count");
    let mut save = Save {
        revision: version,
        ..Default::default()
    };
    let mut rest = &b[16..];
    for _ in 0..count {
        let dno = word(rest, 0)?;
        let kind = word(rest, 4)?;
        rest = &rest[8..];
        let size = length(kind, rest)?;
        let block = Block {
            kind: kind as u8,
            dims: if kind == 0 { word(rest, 4)? as u8 } else { 1 },
            var: 0,
            raw: rest[..size].to_vec(),
        };
        ensure!(
            save.blocks.insert(dno, block).is_none(),
            "duplicate early YSSD DNO {dno}"
        );
        rest = &rest[size..];
    }
    ensure!(rest.is_empty(), "trailing early YSSD data");
    Ok(save)
}

pub(crate) fn build(save: &Save) -> Result<Vec<u8>> {
    ensure!(save.blocks.len() <= 65536, "early YSSD block count");
    let mut b = b"YSSD".to_vec();
    for n in [save.revision, save.blocks.len() as u32, 0] {
        b.extend(n.to_le_bytes());
    }
    for (&dno, block) in &save.blocks {
        let kind = u32::from(block.kind);
        ensure!(
            block.raw.len() == length(kind, &block.raw)? && b.len() + 8 + block.raw.len() <= LIMIT,
            "early YSSD size"
        );
        b.extend(dno.to_le_bytes());
        b.extend(kind.to_le_bytes());
        b.extend_from_slice(&block.raw);
    }
    Ok(b)
}

fn geometry([w, h]: [u32; 2]) -> Result<(usize, usize)> {
    ensure!(
        (1..=16384).contains(&w) && (1..=16384).contains(&h),
        "early YSSD image dimensions"
    );
    let stride = (w as usize * 3 + 3) & !3;
    let bytes = stride * h as usize;
    ensure!(8 + RECORD + bytes <= BLOCK_LIMIT, "early YSSD image budget");
    Ok((stride, bytes))
}

// 0x41c4a0 builds increasing scanline offsets for a DWORD-aligned 24-bit
// layer. Populate dimensions only. Never reconstitute process pointers.
pub(crate) fn encode_layer(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>> {
    let (stride, bytes) = geometry(size)?;
    let [w, h] = size;
    ensure!(rgba.len() == w as usize * h as usize * 4, "early YSSD image pixels");
    let mut b = vec![0; 8 + RECORD + bytes];
    b[..4].copy_from_slice(&(RECORD as u32).to_le_bytes());
    b[4..8].copy_from_slice(&(bytes as u32).to_le_bytes());
    b[120..124].copy_from_slice(&w.to_le_bytes());
    b[124..128].copy_from_slice(&h.to_le_bytes());
    for (src, row) in rgba
        .chunks_exact(w as usize * 4)
        .zip(b[8 + RECORD..].chunks_exact_mut(stride))
    {
        for (p, t) in src.chunks_exact(4).zip(row.chunks_exact_mut(3)) {
            t.copy_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    Ok(b)
}

pub(crate) fn decode_layer(raw: &[u8]) -> Result<([u32; 2], Vec<u8>)> {
    let size = [word(raw, 120)?, word(raw, 124)?];
    let (stride, bytes) = geometry(size)?;
    ensure!(
        length(1, raw)? == raw.len() && raw.len() == 8 + RECORD + bytes,
        "early YSSD image length"
    );
    let mut rgba = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
    for row in raw[8 + RECORD..].chunks_exact(stride) {
        for p in row[..size[0] as usize * 3].chunks_exact(3) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Ok((size, rgba))
}

#[test]
fn sequential_value_and_padded_layer_survive_replacement() {
    let mut b = b"YSSD".to_vec();
    for n in [220u32, 1, 0, 1250, 0, 1, 0, 8, 42, 0] {
        b.extend(n.to_le_bytes());
    }
    let mut s = parse(&b, 220).unwrap();
    assert_eq!(build(&s).unwrap(), b);
    assert_eq!(
        super::Value::decode(&s.blocks[&1250].raw).unwrap().data,
        super::Data::Ints(vec![42])
    );
    let px = [1, 2, 3, 255, 4, 5, 6, 255];
    let raw = encode_layer([1, 2], &px).unwrap();
    assert_eq!(&raw[8 + RECORD..], &[3, 2, 1, 0, 6, 5, 4, 0]);
    s.blocks.insert(
        1,
        Block {
            kind: 1,
            dims: 1,
            var: 0,
            raw,
        },
    );
    let full = build(&s).unwrap();
    let restored = parse(&full, 220).unwrap();
    assert_eq!(restored.blocks[&1250], s.blocks[&1250]);
    assert_eq!(decode_layer(&restored.blocks[&1].raw).unwrap(), ([1, 2], px.to_vec()));
    assert!(parse(&full[..full.len() - 1], 220).is_err());
    assert!(parse(&full, 225).is_err());
}
