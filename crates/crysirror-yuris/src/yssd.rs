// SPDX-License-Identifier: MPL-2.0
//! YU-RIS save data container `save/*.sd` (magic `YSSD`).
//!
//! Layout (0.47x–0.555; the container revision is 0x138, 0x1E0, 0x1E1 or
//! 0x1E6 and does not follow the engine version — 0.495 and 0.555 both
//! write 0x1E0):
//!
//! ```text
//! "YSSD" u32 revision, u32 block count, u32 table capacity (0x400)
//! u32 offset[capacity]        absolute offset of data number i+1, 0 = none
//! block: u32 DNO, u8 type, u8 dimensions, u16 variable id,
//!        u32 stored length, u32 raw length, stored bytes
//! ```
//!
//! Block payloads are one compressed stream: zlib (SDK builds) or raw Snappy
//! (commercial builds that ship `YSSnp.dll`). A value payload is
//! `u32 type (1 int, 2 float, 3 string), u32 rank, u32 extent[rank],
//! u32 data length, data`: 8 bytes per number (i64/f64), and
//! `{u32 length, CP932 bytes}` per string. DNO 1024 written by
//! `SAVE[MEM=99999]` holds 500 memory slots as
//! `{u32 raw length, u32 stored length, zlib bytes}` records.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::io::{Read, Write};

pub const REVISION: u32 = 0x1E0;
const TABLE: usize = 0x400;
/// Raw bytes of one block or memory slot.
const BLOCK_LIMIT: usize = 64 << 20;
pub const MEMORY_PACK_DNO: u32 = 1024;
pub const MEMORY_PACK_SLOTS: u32 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Zlib,
    Snappy,
}
impl Codec {
    pub fn compress(self, raw: &[u8]) -> Result<Vec<u8>> {
        Ok(match self {
            Codec::Snappy => crysirror_resource::snappy::compress(raw),
            Codec::Zlib => {
                let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(1));
                e.write_all(raw)?;
                e.finish()?
            }
        })
    }
}

/// Inflate a stored block, choosing the codec by the zlib header.
pub fn decompress(stored: &[u8], raw_len: usize) -> Result<Vec<u8>> {
    ensure!(raw_len <= BLOCK_LIMIT, "YSSD block size {raw_len}");
    if stored.first() == Some(&0x78) {
        let mut out = Vec::with_capacity(raw_len);
        flate2::read::ZlibDecoder::new(stored).take(raw_len as u64 + 1).read_to_end(&mut out)?;
        ensure!(out.len() == raw_len, "YSSD zlib block length");
        return Ok(out);
    }
    let out = crysirror_resource::snappy::decompress(stored, raw_len)?;
    ensure!(out.len() == raw_len, "YSSD Snappy block length");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: u8,
    pub dims: u8,
    pub var: u16,
    /// Decompressed payload.
    pub raw: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Save {
    pub revision: u32,
    pub codec: Option<Codec>,
    pub blocks: BTreeMap<u32, Block>,
}

impl Save {
    pub fn parse(b: &[u8]) -> Result<Self> {
        ensure!(b.len() >= 16 + TABLE * 4 && b.starts_with(b"YSSD"), "not a YSSD save");
        let u32_at = |at: usize| -> Result<u32> { Ok(u32::from_le_bytes(b.get(at..at + 4).context("truncated YSSD")?.try_into()?)) };
        let revision = u32_at(4)?;
        let count = u32_at(8)? as usize;
        ensure!(u32_at(12)? as usize == TABLE, "YSSD offset table capacity");
        let mut out = Save { revision, ..Default::default() };
        for i in 0..TABLE {
            let at = u32_at(16 + i * 4)? as usize;
            if at == 0 {
                continue;
            }
            let dno = u32_at(at)?;
            ensure!(dno as usize == i + 1, "YSSD offset table names DNO {dno} at slot {}", i + 1);
            let kind = *b.get(at + 4).context("truncated YSSD block")?;
            let dims = b[at + 5];
            let var = u16::from_le_bytes([b[at + 6], *b.get(at + 7).context("truncated YSSD block")?]);
            let stored_len = u32_at(at + 8)? as usize;
            let raw_len = u32_at(at + 12)? as usize;
            let stored = b.get(at + 16..at + 16 + stored_len).context("truncated YSSD payload")?;
            if out.codec.is_none() && !stored.is_empty() {
                out.codec = Some(if stored[0] == 0x78 { Codec::Zlib } else { Codec::Snappy });
            }
            let raw = if kind == 2 {
                // Group blocks hold their per-variable blocks uncompressed.
                stored.to_vec()
            } else if dno == MEMORY_PACK_DNO && kind == 0 && dims == 1 {
                // The memory pack's records are compressed individually.
                ensure!(stored_len == stored.len(), "YSSD memory pack");
                stored.to_vec()
            } else {
                decompress(stored, raw_len)?
            };
            out.blocks.insert(dno, Block { kind, dims, var, raw });
        }
        ensure!(out.blocks.len() == count, "YSSD block count {count} differs from the table ({})", out.blocks.len());
        Ok(out)
    }

    pub fn build(&self, codec: Codec) -> Result<Vec<u8>> {
        let mut head = Vec::with_capacity(16 + TABLE * 4);
        head.extend_from_slice(b"YSSD");
        head.extend_from_slice(&self.revision.to_le_bytes());
        head.extend_from_slice(&(self.blocks.len() as u32).to_le_bytes());
        head.extend_from_slice(&(TABLE as u32).to_le_bytes());
        let mut table = vec![0u32; TABLE];
        let mut body = Vec::new();
        for (dno, block) in &self.blocks {
            ensure!((1..=TABLE as u32).contains(dno), "YSSD DNO {dno}");
            table[*dno as usize - 1] = (16 + TABLE * 4 + body.len()) as u32;
            let (stored, raw_len) = if block.kind == 2 {
                (block.raw.clone(), group_raw_len(&block.raw)?)
            } else if *dno == MEMORY_PACK_DNO && block.kind == 0 && block.dims == 1 {
                (block.raw.clone(), memory_pack_raw_len(&block.raw)?)
            } else {
                (codec.compress(&block.raw)?, block.raw.len() as u32)
            };
            body.extend_from_slice(&dno.to_le_bytes());
            body.extend_from_slice(&[block.kind, block.dims]);
            body.extend_from_slice(&block.var.to_le_bytes());
            body.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            body.extend_from_slice(&raw_len.to_le_bytes());
            body.extend_from_slice(&stored);
        }
        for at in table {
            head.extend_from_slice(&at.to_le_bytes());
        }
        head.extend_from_slice(&body);
        Ok(head)
    }
}

/// Total raw bytes of the memory slots in a DNO 1024 pack.
fn memory_pack_raw_len(stored: &[u8]) -> Result<u32> {
    Ok(unpack_memory(stored)?.values().map(|v| v.len() as u32).sum())
}

/// Memory slot containers from a DNO 1024 pack.
pub fn unpack_memory(stored: &[u8]) -> Result<BTreeMap<u32, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut at = 0;
    for slot in 0..MEMORY_PACK_SLOTS {
        let raw_len = u32::from_le_bytes(stored.get(at..at + 4).context("truncated YSSD memory pack")?.try_into()?) as usize;
        let comp_len = u32::from_le_bytes(stored.get(at + 4..at + 8).context("truncated YSSD memory pack")?.try_into()?) as usize;
        at += 8;
        let data = stored.get(at..at + comp_len).context("truncated YSSD memory slot")?;
        at += comp_len;
        if raw_len > 0 {
            out.insert(slot, decompress(data, raw_len)?);
        }
    }
    Ok(out)
}

/// The DNO 1024 pack of memory slots 0..500 (zlib, as the engine writes).
pub fn pack_memory(slots: &BTreeMap<u32, Vec<u8>>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for slot in 0..MEMORY_PACK_SLOTS {
        match slots.get(&slot) {
            Some(raw) => {
                let stored = Codec::Zlib.compress(raw)?;
                out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
                out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
                out.extend_from_slice(&stored);
            }
            None => out.extend_from_slice(&[0; 8]),
        }
    }
    Ok(out)
}

/// A variable value payload.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Ints(Vec<i64>),
    Floats(Vec<f64>),
    Strings(Vec<Vec<u8>>),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub dims: Vec<u32>,
    pub data: Data,
}
impl Value {
    pub fn encode(&self) -> Vec<u8> {
        let (kind, data) = match &self.data {
            Data::Ints(v) => (1u32, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()),
            Data::Floats(v) => (2, v.iter().flat_map(|x| x.to_le_bytes()).collect()),
            Data::Strings(v) => (3, v.iter().flat_map(|s| (s.len() as u32).to_le_bytes().into_iter().chain(s.iter().copied())).collect()),
        };
        let mut out = Vec::with_capacity(16 + self.dims.len() * 4 + data.len());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(self.dims.len() as u32).to_le_bytes());
        for d in &self.dims {
            out.extend_from_slice(&d.to_le_bytes());
        }
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        let u32_at = |at: usize| -> Result<u32> { Ok(u32::from_le_bytes(b.get(at..at + 4).context("truncated YSSD value")?.try_into()?)) };
        let kind = u32_at(0)?;
        let rank = u32_at(4)? as usize;
        ensure!(rank <= 8, "YSSD value rank {rank}");
        let dims: Vec<u32> = (0..rank).map(|i| u32_at(8 + i * 4)).collect::<Result<_>>()?;
        let len = u32_at(8 + rank * 4)? as usize;
        let data = b.get(12 + rank * 4..12 + rank * 4 + len).context("truncated YSSD value data")?;
        let count = dims.iter().try_fold(1usize, |n, d| n.checked_mul(*d as usize)).context("YSSD value extent")?;
        let data = match kind {
            1 | 2 => {
                ensure!(count.checked_mul(8) == Some(data.len()), "YSSD numeric value length");
                let words = data.chunks_exact(8).map(|c| c.try_into().unwrap());
                if kind == 1 { Data::Ints(words.map(i64::from_le_bytes).collect()) } else { Data::Floats(words.map(f64::from_le_bytes).collect()) }
            }
            3 => {
                ensure!(count <= data.len() / 4, "YSSD string count");
                let mut v = Vec::with_capacity(count);
                let mut at = 0;
                for _ in 0..count {
                    let n = u32::from_le_bytes(data.get(at..at + 4).context("truncated YSSD string")?.try_into()?) as usize;
                    v.push(data.get(at + 4..at + 4 + n).context("truncated YSSD string")?.to_vec());
                    at += 4 + n;
                }
                ensure!(at == data.len(), "YSSD string value length");
                Data::Strings(v)
            }
            k => bail!("YSSD value type {k}"),
        };
        Ok(Value { dims, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_round_trip_in_both_codecs() {
        let mut save = Save { revision: REVISION, ..Default::default() };
        let v = Value { dims: vec![2], data: Data::Strings(vec![b"ab".to_vec(), vec![0x82, 0xa0]]) };
        save.blocks.insert(3, Block { kind: 0, dims: 1, var: 1234, raw: v.encode() });
        save.blocks.insert(1, Block { kind: 0, dims: 0, var: 7, raw: Value { dims: vec![], data: Data::Ints(vec![-5]) }.encode() });
        let mut slots = BTreeMap::new();
        slots.insert(2, save.build(Codec::Zlib).unwrap());
        save.blocks.insert(MEMORY_PACK_DNO, Block { kind: 0, dims: 1, var: 0, raw: pack_memory(&slots).unwrap() });
        for codec in [Codec::Zlib, Codec::Snappy] {
            let bytes = save.build(codec).unwrap();
            let back = Save::parse(&bytes).unwrap();
            assert_eq!(back.blocks, save.blocks);
            assert_eq!(Value::decode(&back.blocks[&3].raw).unwrap(), v);
            assert_eq!(unpack_memory(&back.blocks[&MEMORY_PACK_DNO].raw).unwrap(), slots);
        }
    }
}

/// Bytes of the release program's layer record in an image block.
const LAYER_RECORD: usize = 1680;

/// Image block payload (`SAVE[ID]`): u32 record length (1680), u32 pixel
/// bytes, the engine's in-memory layer record (width at +136, height at
/// +140; other fields are process-local and written as zero), then
/// 32-bit pixels in memory order (B, G, R, A).
pub fn encode_layer(size: [u32; 2], rgba: &[u8]) -> Vec<u8> {
    let pixels = size[0] as usize * size[1] as usize * 4;
    let mut out = Vec::with_capacity(8 + LAYER_RECORD + pixels);
    out.extend_from_slice(&(LAYER_RECORD as u32).to_le_bytes());
    out.extend_from_slice(&(pixels as u32).to_le_bytes());
    let mut record = vec![0u8; LAYER_RECORD];
    record[136..140].copy_from_slice(&size[0].to_le_bytes());
    record[140..144].copy_from_slice(&size[1].to_le_bytes());
    out.extend_from_slice(&record);
    for p in rgba[..pixels].chunks_exact(4) {
        out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    out
}

/// Inverse of [`encode_layer`]: size and straight RGBA pixels.
pub fn decode_layer(raw: &[u8]) -> Result<([u32; 2], Vec<u8>)> {
    ensure!(raw.len() >= 8, "YSSD image block header");
    let record = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
    let pixels = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
    ensure!(record >= 144 && raw.len() >= 8 + record + pixels, "YSSD image block length");
    let at = |o: usize| u32::from_le_bytes(raw[8 + o..12 + o].try_into().unwrap());
    let size = [at(136), at(140)];
    ensure!(size[0] as usize * size[1] as usize * 4 == pixels && size[0] <= 16_384 && size[1] <= 16_384, "YSSD image block size");
    let mut rgba = Vec::with_capacity(pixels);
    for p in raw[8 + record..8 + record + pixels].chunks_exact(4) {
        rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    Ok((size, rgba))
}

#[cfg(test)]
mod layer_tests {
    #[test]
    fn layer_block_round_trips() {
        let rgba = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let raw = super::encode_layer([2, 1], &rgba);
        assert_eq!(raw.len(), 8 + 1680 + 8);
        assert_eq!(&raw[8 + 1680..8 + 1684], &[3, 2, 1, 4]);
        assert_eq!(super::decode_layer(&raw).unwrap(), ([2, 1], rgba.to_vec()));
    }
}

/// `SAVE[DNO G_INT…]` group payload (`0x44b78c`): one nested block per
/// variable — kind 0, dims 1, u16 variable id, u32 stored length, u32 raw
/// length, then its compressed value record. The outer block (kind 2)
/// stores these uncompressed; its raw length sums the value records.
pub fn pack_group(entries: &[(u16, Vec<u8>)], codec: Codec) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (var, value) in entries {
        let stored = codec.compress(value)?;
        out.extend_from_slice(&[0, 1]);
        out.extend_from_slice(&var.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(&stored);
    }
    Ok(out)
}

/// Inverse of [`pack_group`]: (variable id, value record) pairs.
pub fn unpack_group(raw: &[u8]) -> Result<Vec<(u16, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        ensure!(at + 12 <= raw.len(), "YSSD group record header");
        let var = u16::from_le_bytes([raw[at + 2], raw[at + 3]]);
        let stored = u32::from_le_bytes(raw[at + 4..at + 8].try_into().unwrap()) as usize;
        let raw_len = u32::from_le_bytes(raw[at + 8..at + 12].try_into().unwrap()) as usize;
        let body = raw.get(at + 12..at + 12 + stored).context("YSSD group record payload")?;
        out.push((var, decompress(body, raw_len)?));
        at += 12 + stored;
    }
    Ok(out)
}

fn group_raw_len(raw: &[u8]) -> Result<u32> {
    let mut sum = 0u32;
    let mut at = 0;
    while at < raw.len() {
        ensure!(at + 12 <= raw.len(), "YSSD group record header");
        let stored = u32::from_le_bytes(raw[at + 4..at + 8].try_into().unwrap()) as usize;
        sum += u32::from_le_bytes(raw[at + 8..at + 12].try_into().unwrap());
        at += 12 + stored;
    }
    Ok(sum)
}


#[path = "yssd_early.rs"]
pub(crate) mod early;
